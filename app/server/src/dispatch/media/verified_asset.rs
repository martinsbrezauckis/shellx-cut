//! Two-tier source verification (`verified_asset_info` / `verified_asset_record`).
//!
//! Tier 1: canonicalize, enforce `state_home_contains` and regular-file checks,
//! and compare `(byte_len, mtime_nanos)` against the in-memory table and the
//! local owner-only index (`0` bytes hashed on hit).
//! Tier 2 (on stat miss): acquire the per-file in-flight guard and verify once
//! with `stat-before + cut_core::hash_file + stat-after`; if `before != after`
//! refuse without remembering anything, otherwise store the verdict in memory
//! and in the local index.

use super::source_verdicts::{MemoryVerdict, SourceVerdicts, VerdictKey, VerdictKind};
use super::{no_project, run_blocking};
use crate::state::AppState;
use cut_core::{error_codes, CutError, ErrorMarker};
use cut_media::source_verdict::{
    is_stat_rememberable, FileStat, LocalSourceVerdict, LocalVerdictKind,
};
use std::path::{Path, PathBuf};

/// Cached/observed verdict summary for non-blocking status views (`project.health`, `media.check`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SourceVerdictStatus {
    pub(crate) kind: VerdictKind,
    pub(crate) canonical_path: Option<PathBuf>,
    pub(crate) cause: Option<String>,
    pub(crate) suggested_action: Option<String>,
}

/// Remember an imported or relinked source as `Unchanged` when its file stat
/// stayed stable across hashing and the canonical file is outside Cut's private state home.
pub(super) fn remember_if_stable(
    state: &AppState,
    project_dir: &Path,
    asset_id: &str,
    canonical_src: &Path,
    hash: &str,
    stat_before: Option<FileStat>,
    stat_after: Option<FileStat>,
) {
    if let (Some(before), Some(after)) = (stat_before, stat_after) {
        if before == after
            && is_stat_rememberable(before)
            && matches!(
                crate::userdata::state_home_contains(canonical_src),
                Ok(false)
            )
        {
            let recorded_path = canonical_src.display().to_string();
            state.source_verdicts.remember_unchanged(
                project_dir,
                asset_id,
                &recorded_path,
                canonical_src,
                hash,
                before,
            );
        }
    }
}

/// Import/relink hooks must not canonicalize or screen the state home on a runtime thread.
pub(super) async fn remember_if_stable_async(
    state: &AppState,
    project_dir: &Path,
    asset_id: &str,
    canonical_src: &Path,
    hash: &str,
    stat_before: Option<FileStat>,
    stat_after: Option<FileStat>,
) {
    let state = state.clone();
    let project_dir = project_dir.to_path_buf();
    let asset_id = asset_id.to_owned();
    let canonical_src = canonical_src.to_path_buf();
    let hash = hash.to_owned();
    let _ = tokio::task::spawn_blocking(move || {
        let project_dir = state.source_verdicts.project_dir_for_blocking(&project_dir);
        remember_if_stable(
            &state,
            &project_dir,
            &asset_id,
            &canonical_src,
            &hash,
            stat_before,
            stat_after,
        );
    })
    .await;
}

/// Admit a project-named source before a verb probes, decodes, analyzes, serves, or renders it.
#[allow(dead_code)] // Wired into all media/render/analysis callers in Piece 2.
pub(crate) async fn verified_asset_info(
    state: &AppState,
    asset_id: &str,
) -> Result<(PathBuf, String), CutError> {
    let (recorded_path, recorded_hash, project_dir) = {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        let asset = store.project.assets.get(asset_id).ok_or_else(|| {
            CutError::new(
                error_codes::NOT_FOUND,
                format!("no asset '{asset_id}'"),
                "the requested asset id is absent from the open project",
            )
            .with_suggested_action("call project.state and use an existing asset id")
        })?;
        (asset.path.clone(), asset.hash.clone(), store.dir.clone())
    };
    if let Some(path) = crate::dispatch::edit_tools::trusted_title_source(
        state,
        &project_dir,
        &recorded_path,
        &recorded_hash,
    )
    .await
    {
        return Ok((path, recorded_hash));
    }
    let verdicts = state.source_verdicts.clone();
    let asset_id = asset_id.to_owned();
    run_blocking("project media check", move || {
        verify_source_sync(
            &verdicts,
            &project_dir,
            Some(&asset_id),
            &recorded_path,
            &recorded_hash,
            true,
        )
    })
    .await
}

/// Verify an asset from a pinned project snapshot without reading `AppState::project`,
/// sharing the installation-local stat index and hash-read deduplication.
#[allow(dead_code)] // Wired into all media/render/analysis callers in Piece 2.
pub(crate) async fn verified_asset_record(
    state: &AppState,
    project_dir: &Path,
    recorded_path: &str,
    recorded_hash: &str,
) -> Result<(PathBuf, String), CutError> {
    if let Some(path) = crate::dispatch::edit_tools::trusted_title_source(
        state,
        project_dir,
        recorded_path,
        recorded_hash,
    )
    .await
    {
        return Ok((path, recorded_hash.to_owned()));
    }
    let verdicts = state.source_verdicts.clone();
    let project_dir = project_dir.to_path_buf();
    let recorded_path = recorded_path.to_owned();
    let recorded_hash = recorded_hash.to_owned();
    run_blocking("project media check", move || {
        verify_source_sync(
            &verdicts,
            &project_dir,
            None,
            &recorded_path,
            &recorded_hash,
            true,
        )
    })
    .await
}

/// Inspect the current source status using Tier 1 `stat` + remembered verdicts only (`0` hashes).
/// Intended for read-only health/listing surfaces (`project.health`, `media.bin_list`).
#[allow(dead_code)]
pub(crate) async fn inspect_asset_verdict_cached(
    state: &AppState,
    asset_id: &str,
) -> Result<SourceVerdictStatus, CutError> {
    let (recorded_path, recorded_hash, project_dir) = {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        let asset = store.project.assets.get(asset_id).ok_or_else(|| {
            CutError::new(
                error_codes::NOT_FOUND,
                format!("no asset '{asset_id}'"),
                "the requested asset id is absent from the open project",
            )
            .with_suggested_action("call project.state and use an existing asset id")
        })?;
        (asset.path.clone(), asset.hash.clone(), store.dir.clone())
    };
    inspect_asset_record_cached(
        state,
        &project_dir,
        asset_id,
        &recorded_path,
        &recorded_hash,
    )
    .await
}

/// Inspect a pinned project record without trusting a later active-project switch.
pub(crate) async fn inspect_asset_record_cached(
    state: &AppState,
    project_dir: &Path,
    asset_id: &str,
    recorded_path: &str,
    recorded_hash: &str,
) -> Result<SourceVerdictStatus, CutError> {
    if let Some(path) = crate::dispatch::edit_tools::trusted_title_source(
        state,
        project_dir,
        recorded_path,
        recorded_hash,
    )
    .await
    {
        return Ok(SourceVerdictStatus {
            kind: VerdictKind::Unchanged,
            canonical_path: Some(path),
            cause: None,
            suggested_action: None,
        });
    }
    let verdicts = state.source_verdicts.clone();
    let project_dir = project_dir.to_path_buf();
    let asset_id = asset_id.to_owned();
    let recorded_path = recorded_path.to_owned();
    let recorded_hash = recorded_hash.to_owned();
    run_blocking("project media status", move || {
        Ok(inspect_source_cached_sync(
            &verdicts,
            &project_dir,
            &asset_id,
            &recorded_path,
            &recorded_hash,
        ))
    })
    .await
}

pub(crate) fn verify_source_sync(
    verdicts: &SourceVerdicts,
    project_dir: &Path,
    asset_id: Option<&str>,
    recorded_path: &str,
    recorded_hash: &str,
    persist_now: bool,
) -> Result<(PathBuf, String), CutError> {
    // These entry points run on blocking workers; resolve project aliases once.
    verdicts.wait_for_deferred_blocking();
    let canonical_project = verdicts.project_dir_for_blocking(project_dir);
    let project_dir = canonical_project.as_path();
    let file_name = display_file_name(recorded_path);
    if !cut_core::store::is_usable_asset_hash(recorded_hash) {
        if let Some(id) = asset_id {
            verdicts.record_entry(
                project_dir,
                Some(make_key(id, recorded_path, recorded_hash)),
                recorded_hash,
                MemoryVerdict {
                    kind: VerdictKind::UnverifiedRecord,
                    stat: None,
                    canonical_path: None,
                },
                None,
                false,
            );
        }
        return Err(unverified_record_error(recorded_path));
    }

    let source = resolve_source_path(project_dir, recorded_path);
    let (canonical, blob_digest) = canonicalize_and_screen(
        verdicts,
        project_dir,
        asset_id,
        recorded_path,
        recorded_hash,
        file_name,
        &source,
    )?;

    let current_stat = regular_file_stat_or_classify(
        verdicts,
        project_dir,
        asset_id,
        recorded_path,
        recorded_hash,
        file_name,
        &canonical,
    )?;

    // Tier 1: one stat check against in-memory or local index (`0` bytes hashed).
    if let Some(result) = tier1_lookup(
        verdicts,
        project_dir,
        asset_id,
        recorded_path,
        recorded_hash,
        file_name,
        &canonical,
        current_stat,
    ) {
        return result;
    }

    // Tier 2: serialize concurrent checks for the same `(canonical, recorded_hash)`.
    let _inflight = verdicts.acquire_inflight(&canonical, recorded_hash);
    let before = regular_file_stat_or_classify(
        verdicts,
        project_dir,
        asset_id,
        recorded_path,
        recorded_hash,
        file_name,
        &canonical,
    )?;
    if let Some(result) = tier1_lookup(
        verdicts,
        project_dir,
        asset_id,
        recorded_path,
        recorded_hash,
        file_name,
        &canonical,
        before,
    ) {
        return result;
    }

    verdicts.record_hash_read();
    // Large imports carry a sampled key. A managed copy must also match
    // its complete Library digest, including bytes outside the sample.
    let content_matches = cut_core::hash_file(&canonical).and_then(|hash| {
        let matches_blob = match blob_digest {
            Some(digest) if hash.starts_with("sha256s:") && hash == recorded_hash => {
                crate::project_copy_source::full_file_digest(&canonical)? == digest
            }
            _ => true,
        };
        Ok(hash == recorded_hash && matches_blob)
    });
    #[cfg(test)]
    run_after_hash_hook(&canonical);
    let after = verdicts.capture_regular_file_stat(&canonical);
    if after != Some(before) {
        // File changed during the check: refuse and remember NOTHING.
        return Err(changed_during_check_error(file_name, recorded_path));
    }
    let unchanged = match content_matches {
        Ok(matches) => matches,
        Err(_) => {
            if std::fs::symlink_metadata(&canonical)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                record_missing(
                    verdicts,
                    project_dir,
                    asset_id,
                    recorded_path,
                    recorded_hash,
                );
                return Err(missing_error(file_name, recorded_path));
            }
            return Err(unreadable_error(file_name, recorded_path));
        }
    };

    let kind = if unchanged {
        VerdictKind::Unchanged
    } else {
        VerdictKind::Changed
    };
    let local_kind = if unchanged {
        LocalVerdictKind::Unchanged
    } else {
        LocalVerdictKind::Changed
    };
    if is_stat_rememberable(before) {
        let key = asset_id.map(|id| make_key(id, recorded_path, recorded_hash));
        verdicts.record_entry(
            project_dir,
            key,
            recorded_hash,
            MemoryVerdict {
                kind,
                stat: Some(before),
                canonical_path: Some(canonical.clone()),
            },
            Some((
                canonical.clone(),
                LocalSourceVerdict {
                    stat: before,
                    verdict: local_kind,
                },
            )),
            persist_now,
        );
    }

    if unchanged {
        Ok((canonical, recorded_hash.to_owned()))
    } else {
        Err(changed_error(file_name, recorded_path))
    }
}

/// Perform only Tier 1 checks (`0` hashes); returns `None` when not yet cached or stat drifted.
pub(crate) fn tier1_check_only(
    verdicts: &SourceVerdicts,
    project_dir: &Path,
    asset_id: Option<&str>,
    recorded_path: &str,
    recorded_hash: &str,
) -> Option<Result<(PathBuf, String), CutError>> {
    verdicts.wait_for_deferred_blocking();
    let canonical_project = verdicts.project_dir_for_blocking(project_dir);
    let project_dir = canonical_project.as_path();
    let file_name = display_file_name(recorded_path);
    if !cut_core::store::is_usable_asset_hash(recorded_hash) {
        if let Some(id) = asset_id {
            verdicts.record_entry(
                project_dir,
                Some(make_key(id, recorded_path, recorded_hash)),
                recorded_hash,
                MemoryVerdict {
                    kind: VerdictKind::UnverifiedRecord,
                    stat: None,
                    canonical_path: None,
                },
                None,
                false,
            );
        }
        return Some(Err(unverified_record_error(recorded_path)));
    }
    let source = resolve_source_path(project_dir, recorded_path);
    let (canonical, _) = match canonicalize_and_screen(
        verdicts,
        project_dir,
        asset_id,
        recorded_path,
        recorded_hash,
        file_name,
        &source,
    ) {
        Ok(canonical) => canonical,
        Err(error) => return Some(Err(error)),
    };
    let current_stat = match regular_file_stat_or_classify(
        verdicts,
        project_dir,
        asset_id,
        recorded_path,
        recorded_hash,
        file_name,
        &canonical,
    ) {
        Ok(stat) => stat,
        Err(error) => return Some(Err(error)),
    };
    tier1_lookup(
        verdicts,
        project_dir,
        asset_id,
        recorded_path,
        recorded_hash,
        file_name,
        &canonical,
        current_stat,
    )
}

#[allow(dead_code)]
fn inspect_source_cached_sync(
    verdicts: &SourceVerdicts,
    project_dir: &Path,
    asset_id: &str,
    recorded_path: &str,
    recorded_hash: &str,
) -> SourceVerdictStatus {
    verdicts.wait_for_deferred_blocking();
    let canonical_project = verdicts.project_dir_for_blocking(project_dir);
    let project_dir = canonical_project.as_path();
    let file_name = display_file_name(recorded_path);
    if !cut_core::store::is_usable_asset_hash(recorded_hash) {
        let err = unverified_record_error(recorded_path);
        return SourceVerdictStatus {
            kind: VerdictKind::UnverifiedRecord,
            canonical_path: None,
            cause: Some(err.cause),
            suggested_action: err.suggested_action,
        };
    }
    let source = resolve_source_path(project_dir, recorded_path);
    let (canonical, _) = match canonicalize_and_screen(
        verdicts,
        project_dir,
        Some(asset_id),
        recorded_path,
        recorded_hash,
        file_name,
        &source,
    ) {
        Ok(c) => c,
        Err(err) => {
            let kind = if std::fs::metadata(&source)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                VerdictKind::Missing
            } else {
                VerdictKind::UnverifiedRecord
            };
            return SourceVerdictStatus {
                kind,
                canonical_path: None,
                cause: Some(err.cause),
                suggested_action: err.suggested_action,
            };
        }
    };
    let current_stat = match regular_file_stat_or_classify(
        verdicts,
        project_dir,
        Some(asset_id),
        recorded_path,
        recorded_hash,
        file_name,
        &canonical,
    ) {
        Ok(stat) => stat,
        Err(err) => {
            let kind = if std::fs::metadata(&canonical)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                VerdictKind::Missing
            } else {
                VerdictKind::UnverifiedRecord
            };
            return SourceVerdictStatus {
                kind,
                canonical_path: None,
                cause: Some(err.cause),
                suggested_action: err.suggested_action,
            };
        }
    };
    match tier1_lookup(
        verdicts,
        project_dir,
        Some(asset_id),
        recorded_path,
        recorded_hash,
        file_name,
        &canonical,
        current_stat,
    ) {
        Some(Ok((path, _))) => SourceVerdictStatus {
            kind: VerdictKind::Unchanged,
            canonical_path: Some(path),
            cause: None,
            suggested_action: None,
        },
        Some(Err(err)) => SourceVerdictStatus {
            kind: VerdictKind::Changed,
            canonical_path: Some(canonical),
            cause: Some(err.cause),
            suggested_action: err.suggested_action,
        },
        None => SourceVerdictStatus {
            kind: VerdictKind::NotChecked,
            canonical_path: Some(canonical),
            cause: Some(format!(
                "{recorded_path} has not been checked on this computer yet"
            )),
            suggested_action: None,
        },
    }
}

fn tier1_lookup(
    verdicts: &SourceVerdicts,
    project_dir: &Path,
    asset_id: Option<&str>,
    recorded_path: &str,
    recorded_hash: &str,
    file_name: &str,
    canonical: &Path,
    current_stat: FileStat,
) -> Option<Result<(PathBuf, String), CutError>> {
    if !is_stat_rememberable(current_stat) {
        return None;
    }
    if let Some(id) = asset_id {
        let key = make_key(id, recorded_path, recorded_hash);
        if let Some(entry) = verdicts.get_entry(project_dir, &key) {
            if entry.stat == Some(current_stat)
                && entry.canonical_path.as_deref() == Some(canonical)
            {
                return match entry.kind {
                    VerdictKind::Unchanged => {
                        Some(Ok((canonical.to_path_buf(), recorded_hash.to_owned())))
                    }
                    VerdictKind::Changed => Some(Err(changed_error(file_name, recorded_path))),
                    VerdictKind::Missing
                    | VerdictKind::UnverifiedRecord
                    | VerdictKind::NotChecked => None,
                };
            }
        }
    }
    let local = verdicts.lookup_local(project_dir, canonical, recorded_hash)?;
    if local.stat != current_stat {
        return None;
    }
    let kind = match local.verdict {
        LocalVerdictKind::Unchanged => VerdictKind::Unchanged,
        LocalVerdictKind::Changed => VerdictKind::Changed,
    };
    if let Some(id) = asset_id {
        verdicts.record_entry(
            project_dir,
            Some(make_key(id, recorded_path, recorded_hash)),
            recorded_hash,
            MemoryVerdict {
                kind,
                stat: Some(current_stat),
                canonical_path: Some(canonical.to_path_buf()),
            },
            None,
            false,
        );
    }
    match kind {
        VerdictKind::Unchanged => Some(Ok((canonical.to_path_buf(), recorded_hash.to_owned()))),
        VerdictKind::Changed => Some(Err(changed_error(file_name, recorded_path))),
        VerdictKind::Missing | VerdictKind::UnverifiedRecord | VerdictKind::NotChecked => None,
    }
}

fn canonicalize_and_screen(
    verdicts: &SourceVerdicts,
    project_dir: &Path,
    asset_id: Option<&str>,
    recorded_path: &str,
    recorded_hash: &str,
    file_name: &str,
    source: &Path,
) -> Result<(PathBuf, Option<String>), CutError> {
    let canonical = match source.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            record_missing(
                verdicts,
                project_dir,
                asset_id,
                recorded_path,
                recorded_hash,
            );
            return Err(missing_error(file_name, recorded_path));
        }
        Err(_) => return Err(unreadable_error(file_name, recorded_path)),
    };
    // An imported copy records its canonical absolute path. If its file
    // or parent was replaced by a link out of the store, do not treat the
    // target as ordinary external media.
    if source != canonical && crate::library::is_project_blob_path(source) {
        return Err(state_home_error(recorded_path));
    }
    match crate::userdata::state_home_contains(&canonical) {
        Ok(false) => Ok((canonical, None)),
        Ok(true) if Path::new(recorded_path) == canonical => {
            let digest = crate::library::project_blob_digest(&canonical, recorded_hash)
                .ok_or_else(|| state_home_error(recorded_path))?;
            Ok((canonical, Some(digest)))
        }
        Ok(true) => Err(state_home_error(recorded_path)),
        Err(_) => Err(unreadable_error(file_name, recorded_path)),
    }
}

fn regular_file_stat_or_classify(
    verdicts: &SourceVerdicts,
    project_dir: &Path,
    asset_id: Option<&str>,
    recorded_path: &str,
    recorded_hash: &str,
    file_name: &str,
    canonical: &Path,
) -> Result<FileStat, CutError> {
    match std::fs::metadata(canonical) {
        Ok(meta) if meta.is_file() => verdicts
            .capture_regular_file_stat(canonical)
            .ok_or_else(|| unreadable_error(file_name, recorded_path)),
        Ok(_) => Err(unreadable_error(file_name, recorded_path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            record_missing(
                verdicts,
                project_dir,
                asset_id,
                recorded_path,
                recorded_hash,
            );
            Err(missing_error(file_name, recorded_path))
        }
        Err(_) => Err(unreadable_error(file_name, recorded_path)),
    }
}

fn record_missing(
    verdicts: &SourceVerdicts,
    project_dir: &Path,
    asset_id: Option<&str>,
    recorded_path: &str,
    recorded_hash: &str,
) {
    if let Some(id) = asset_id {
        verdicts.record_entry(
            project_dir,
            Some(make_key(id, recorded_path, recorded_hash)),
            recorded_hash,
            MemoryVerdict {
                kind: VerdictKind::Missing,
                stat: None,
                canonical_path: None,
            },
            None,
            false,
        );
    }
}

fn make_key(asset_id: &str, recorded_path: &str, recorded_hash: &str) -> VerdictKey {
    VerdictKey {
        asset_id: asset_id.to_owned(),
        recorded_path: recorded_path.to_owned(),
        recorded_hash: recorded_hash.to_owned(),
    }
}

fn resolve_source_path(project_dir: &Path, recorded_path: &str) -> PathBuf {
    let path = Path::new(recorded_path);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        project_dir.join(path)
    }
}

fn display_file_name(recorded_path: &str) -> &str {
    Path::new(recorded_path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(recorded_path)
}

fn unverified_record_error(recorded_path: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "This media has no import record that can be checked",
        format!(
            "{recorded_path} has no import record that can be checked, so it cannot be used here"
        ),
    )
    .with_marker(ErrorMarker::PathInText(recorded_path.into()))
    .with_suggested_action(
        "Relink this file with media.relink {asset, path} or add it to the project again, then try again.",
    )
}

fn missing_error(file_name: &str, recorded_path: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        format!("{file_name} is missing and could not be checked"),
        format!("{recorded_path} is missing on disk, so it cannot be checked or used"),
    )
    .with_marker(ErrorMarker::PathInText(recorded_path.into()))
    .with_suggested_action(
        "Restore access to this file or relink it with media.relink {asset, path}, then try again.",
    )
}

fn changed_error(file_name: &str, recorded_path: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "This media file changed since it was added to this project",
        format!("{file_name} ({recorded_path}) changed on disk since it was added to this project"),
    )
    .with_marker(ErrorMarker::PathInText(recorded_path.into()))
    .with_suggested_action(
        "Relink this file with media.relink {asset, path} or choose Use the new file in Assets, then try again.",
    )
}

fn changed_during_check_error(file_name: &str, recorded_path: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        format!("{file_name} changed while it was being checked"),
        format!("{recorded_path} changed on disk while Cut was checking it"),
    )
    .with_marker(ErrorMarker::PathInText(recorded_path.into()))
    .with_suggested_action(
        "Wait for the file to finish changing, then try again or relink it with media.relink {asset, path}.",
    )
}

fn state_home_error(recorded_path: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "Cut's private data cannot be used as project media",
        format!("{recorded_path} is in Cut's private data folder"),
    )
    .with_marker(ErrorMarker::PathInText(recorded_path.into()))
    .with_suggested_action(
        "Choose the original media outside Cut's data folder, then add it to the project again.",
    )
}

fn unreadable_error(file_name: &str, recorded_path: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        format!("{file_name} could not be checked"),
        format!("{recorded_path} is not a regular readable file and could not be checked"),
    )
    .with_marker(ErrorMarker::PathInText(recorded_path.into()))
    .with_suggested_action(
        "Restore access to a regular media file or relink it with media.relink {asset, path}, then try again.",
    )
}

#[cfg(test)]
type AfterHashHook = (PathBuf, Box<dyn FnOnce(&Path) + Send>);

#[cfg(test)]
fn after_hash_hooks() -> &'static std::sync::Mutex<Vec<AfterHashHook>> {
    static HOOKS: std::sync::OnceLock<std::sync::Mutex<Vec<AfterHashHook>>> =
        std::sync::OnceLock::new();
    HOOKS.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

#[cfg(test)]
pub(super) fn install_after_hash_hook(canonical: PathBuf, hook: Box<dyn FnOnce(&Path) + Send>) {
    after_hash_hooks()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((canonical, hook));
}

#[cfg(test)]
fn run_after_hash_hook(canonical: &Path) {
    let hook = {
        let mut guard = after_hash_hooks()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .iter()
            .position(|(path, _)| path == canonical)
            .map(|idx| guard.remove(idx).1)
    };
    if let Some(hook) = hook {
        hook(canonical);
    }
}

#[cfg(test)]
#[path = "verified_asset_tests.rs"]
mod tests;
