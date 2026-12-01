//! Disposable, journal-verified materialized replay snapshots.
//!
//! Snapshots are never journal truth. Each records the exact chained identity
//! hash of its log prefix and a checksum of its materialized project; a failed
//! read or validation simply falls back to replaying `ops.jsonl`.
use super::*;
use crate::ops::JournalView;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::cell::Cell;
const SNAPSHOT_SCHEMA: &str = "shellx-cut/history-snapshot/1";
pub(super) const SNAPSHOT_INTERVAL: usize = 4_096;
const MAX_SNAPSHOTS: usize = 8;
// Retention normally leaves eight entries. Imported caches can contain many
// more; ignore the disposable cache rather than spending unbounded work on it.
const MAX_SNAPSHOT_SCAN_ENTRIES: usize = 256;
const MAX_SNAPSHOT_REPLAY_BYTES: u64 = 512 * 1024 * 1024;
const SNAPSHOT_DIR: &str = ".history-snapshots";
#[derive(Debug, Serialize, Deserialize)]
struct Snapshot {
    schema: String,
    prefix_len: usize,
    prefix_hash: String,
    project_hash: String,
    project: Project,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ReplayStats {
    pub(super) snapshot_prefix: usize,
    pub(super) replayed_ops: usize,
    pub(super) rejected_snapshot: bool,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct TestReplayMetrics {
    pub(super) rebuilds: usize,
    pub(super) replayed_ops: usize,
}

#[cfg(test)]
std::thread_local! {
    // The lib test harness runs independent projects concurrently. These are
    // instrumentation for the caller's replay only, not process-wide counters.
    static TEST_REBUILDS: Cell<usize> = const { Cell::new(0) };
    static TEST_REPLAYED_OPS: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
pub(super) fn reset_test_replay_metrics() {
    TEST_REBUILDS.with(|metric| metric.set(0));
    TEST_REPLAYED_OPS.with(|metric| metric.set(0));
}

#[cfg(test)]
pub(super) fn test_replay_metrics() -> TestReplayMetrics {
    TestReplayMetrics {
        rebuilds: TEST_REBUILDS.with(Cell::get),
        replayed_ops: TEST_REPLAYED_OPS.with(Cell::get),
    }
}

/// Rebuild one journal prefix from the nearest verified snapshot plus its
/// suffix. The caller supplies the whole log so legacy restore records retain
/// access to their original prefix during suffix replay.
pub(super) fn rebuild(
    dir: &Path,
    journal: &JournalView,
    prefix_len: usize,
) -> Result<(Project, ReplayStats), CutError> {
    let ops = journal.records();
    if prefix_len > ops.len() {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            "The requested project history is unavailable",
            format!(
                "the request needs {prefix_len} history entries but the project has {}",
                ops.len()
            ),
        )
        .with_suggested_action(
            "Reopen the project and try again; if the problem persists, report this message.",
        ));
    }
    let (snapshot, rejected_snapshot) = nearest_verified_snapshot(dir, prefix_len, journal)?;
    let (mut project, snapshot_prefix) = match snapshot {
        Some(snapshot) => (snapshot.project, snapshot.prefix_len),
        None => (Project::new("", ProjectSettings::default()), 0),
    };
    for index in snapshot_prefix..prefix_len {
        super::open_refusal::replay_step(&mut project, ops, index)?;
        project.sync_active_sequence();
    }
    validate_replayed_asset_ids(&project)?;
    let stats = ReplayStats {
        snapshot_prefix,
        replayed_ops: prefix_len - snapshot_prefix,
        rejected_snapshot,
    };
    #[cfg(test)]
    {
        TEST_REBUILDS.with(|metric| metric.set(metric.get().wrapping_add(1)));
        TEST_REPLAYED_OPS.with(|metric| metric.set(metric.get().wrapping_add(stats.replayed_ops)));
    }
    Ok((project, stats))
}

/// Write a snapshot only at a fixed journal interval. Failure is deliberately
/// ignored by callers: the append is already durable and full replay is safe.
// Keep the modulo form for the workspace's Rust 1.74 compatibility; the
// clippy-preferred integer helper arrived after that baseline.
#[allow(clippy::manual_is_multiple_of)]
pub(super) fn write_if_due(dir: &Path, log: &OpLog, project: &Project) {
    let Ok(journal) = log.replay_view() else {
        return;
    };
    let journal_len = journal.records().len();
    if journal_len == 0 || journal_len % SNAPSHOT_INTERVAL != 0 {
        return;
    }
    let _ = write(dir, &journal, project);
}

/// Refresh the current-prefix snapshot. Used after a rejected cache so the
/// next open can use a verified materialization immediately.
pub(super) fn write(dir: &Path, journal: &JournalView, project: &Project) -> Result<(), CutError> {
    let prefix_len = journal.records().len();
    if prefix_len == 0 {
        return Ok(());
    }
    let prefix_hash = journal
        .prefix_hash(prefix_len)
        .expect("journal view always contains its full prefix identity");
    let snapshot = Snapshot {
        schema: SNAPSHOT_SCHEMA.into(),
        prefix_len,
        prefix_hash,
        project_hash: project_hash(project)?,
        project: project.clone(),
    };
    let root = checked_snapshot_dir(dir, true)?.expect("created snapshot directory");
    let path = snapshot_path(&root, snapshot.prefix_len);
    // A cache that exceeds the read limit is retained for inspection. Do not
    // replace it while refreshing a rejected snapshot at the same prefix.
    if std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() > MAX_REPLAY_CACHE_BYTES) {
        return Ok(());
    }
    atomic_write(&path, &serde_json::to_vec_pretty(&snapshot)?)?;
    prune_old_snapshots(&root);
    Ok(())
}

fn nearest_verified_snapshot(
    dir: &Path,
    prefix_len: usize,
    journal: &JournalView,
) -> Result<(Option<Snapshot>, bool), CutError> {
    let mut rejected = false;
    let mut nearest: Option<Snapshot> = None;
    let root = match checked_snapshot_dir(dir, false) {
        Ok(Some(root)) => root,
        Ok(None) => return Ok((None, false)),
        Err(_) => return Ok((None, true)),
    };
    let Some(paths) = snapshot_paths(&root) else {
        return Ok((None, true));
    };
    let mut total_bytes = 0u64;
    for path in paths {
        let bytes = match read_bounded_replay_cache(&path) {
            BoundedCacheRead::Bytes(bytes) => bytes,
            BoundedCacheRead::Oversized => {
                rejected = true;
                continue;
            }
            BoundedCacheRead::Unavailable => {
                rejected = true;
                let _ = std::fs::remove_file(&path);
                continue;
            }
        };
        total_bytes = total_bytes.saturating_add(bytes.len() as u64);
        if total_bytes > MAX_SNAPSHOT_REPLAY_BYTES {
            // Partial snapshot selection could choose a non-nearest prefix.
            // Replaying the journal is always correct and leaves cache bytes intact.
            return Ok((None, true));
        }
        let Ok(snapshot) = serde_json::from_slice::<Snapshot>(&bytes) else {
            rejected = true;
            let _ = std::fs::remove_file(&path);
            continue;
        };
        let Ok(actual_project_hash) = project_hash(&snapshot.project) else {
            rejected = true;
            let _ = std::fs::remove_file(&path);
            continue;
        };
        if snapshot.schema != SNAPSHOT_SCHEMA
            || snapshot.prefix_len == 0
            || snapshot.project_hash != actual_project_hash
            || crate::edit::validate_project_timeline(&snapshot.project).is_err()
        {
            rejected = true;
            let _ = std::fs::remove_file(&path);
            continue;
        }
        // A newer snapshot cannot serve this older undo target, but is not
        // corrupt: keep it for a later, longer-prefix replay.
        if snapshot.prefix_len > prefix_len {
            continue;
        }
        if snapshot.prefix_hash
            != journal
                .prefix_hash(snapshot.prefix_len)
                .expect("verified prefix length is within the journal view")
        {
            rejected = true;
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let is_nearer = match nearest.as_ref() {
            Some(current) => current.prefix_len < snapshot.prefix_len,
            None => true,
        };
        if snapshot.prefix_len <= prefix_len && is_nearer {
            nearest = Some(snapshot);
        }
    }
    Ok((nearest, rejected))
}

fn project_hash(project: &Project) -> Result<String, CutError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(project)?)
    ))
}

fn snapshot_dir(dir: &Path) -> PathBuf {
    dir.join(SNAPSHOT_DIR)
}

fn checked_snapshot_dir(dir: &Path, create: bool) -> Result<Option<PathBuf>, CutError> {
    let project = dir.canonicalize()?;
    let root = snapshot_dir(&project);
    if create {
        match std::fs::create_dir(&root) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    let metadata = match std::fs::symlink_metadata(&root) {
        Ok(metadata) => metadata,
        Err(error) if !create && error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    // Only a name-surrogate reparse point (symbolic link, junction) names
    // another entry; cloud placeholders and other reparse points do not.
    let reparse = crate::reparse::names_another_entry(&metadata);
    if !metadata.file_type().is_dir()
        || metadata.file_type().is_symlink()
        || reparse
        || root.canonicalize()? != root
    {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            "The project history folder cannot be used",
            format!("{} is a link or is not a regular folder", root.display()),
        )
        .with_suggested_action(
            "Restore a regular local folder at the reported path, then reopen the project.",
        ));
    }
    Ok(Some(root))
}

fn snapshot_path(root: &Path, prefix_len: usize) -> PathBuf {
    root.join(format!("snapshot-{prefix_len:012}.json"))
}

fn snapshot_paths(root: &Path) -> Option<Vec<PathBuf>> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Some(Vec::new());
    };
    let mut paths = Vec::new();
    for (index, entry) in entries.enumerate() {
        if index >= MAX_SNAPSHOT_SCAN_ENTRIES {
            return None;
        }
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with("snapshot-")
            && name.ends_with(".json")
            && entry.file_type().ok().is_some_and(|kind| kind.is_file())
        {
            paths.push(entry.path());
        }
    }
    paths.sort();
    Some(paths)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), CutError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = parent.join(format!(".snapshot-{}.{}.tmp", std::process::id(), nonce));
    let result = (|| -> Result<(), CutError> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)?;
        if let Ok(parent) = std::fs::File::open(parent) {
            let _ = parent.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn prune_old_snapshots(root: &Path) {
    let Some(paths) = snapshot_paths(root) else {
        return;
    };
    let paths: Vec<_> = paths
        .into_iter()
        .filter(|path| {
            std::fs::metadata(path).is_ok_and(|metadata| metadata.len() <= MAX_REPLAY_CACHE_BYTES)
        })
        .collect();
    for path in paths.into_iter().rev().skip(MAX_SNAPSHOTS) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests;
