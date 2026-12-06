//! Which derived files under a project folder a render may reuse (items 139
//! and 155).
//!
//! Renders keep derived files in the project and reuse an existing one instead
//! of making it again: segment windows, mask and power-window alphas, matte
//! alphas, stabilization data, baked titles. Their names are hashes of data
//! that is in `project.json`, so a project received from someone else can carry
//! a file at exactly such a name with any content, and the render would have
//! used it: the output would show something the edit does not say.
//!
//! A derived file is reused only when THIS user's engine made it: after the
//! engine writes one, the file's content hash is recorded outside the project,
//! in the engine's app-data work root (`cache-trust/`, owner-only), under a name
//! derived from the file's full path. A file without a matching record (planted,
//! copied from another machine, or changed since) is made again; the normal
//! write replaces it. A project copied from another machine therefore makes its
//! derived files once more on its first render here: slower, nothing fails.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

fn index_dir() -> Option<PathBuf> {
    let dir = crate::private_work::work_root()?.join("cache-trust");
    std::fs::create_dir_all(&dir).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).ok()?;
    }
    Some(dir)
}

/// The record's file name: a hash of the window's canonical path, so the same
/// key in two projects (or two copies of one) never shares a record.
fn record_path(segment: &Path) -> Option<PathBuf> {
    let canonical = std::fs::canonicalize(segment).ok()?;
    let mut h = Sha256::new();
    h.update(canonical.to_string_lossy().as_bytes());
    Some(
        crate::private_work::work_root()?
            .join("cache-trust")
            .join(format!("{:x}", h.finalize())),
    )
}

// Counts file hashes on this test thread: a test asserts that a candidate
// without an engine record is never read.
#[cfg(test)]
thread_local! {
    static HASH_READS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// SHA-256 of the file's bytes, read without following a link at the name
/// (the caller has already refused links via `plain_internal_file_exists`).
fn content_hash(path: &Path, max_bytes: u64) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > max_bytes {
        return None;
    }
    #[cfg(test)]
    HASH_READS.with(|n| n.set(n.get() + 1));
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut bounded = (&mut file).take(max_bytes);
    loop {
        let n = bounded.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    if file.read(&mut [0; 1]).ok()? != 0 {
        return None;
    }
    Some(format!("{:x}", h.finalize()))
}

/// Record a window this engine has just encoded. Best effort: without a
/// record the window is simply encoded again next time.
pub fn remember(segment: &Path) {
    remember_record(segment, None);
}

/// True when `bytes`, which the caller has read once from `path` through its
/// own ordinary-file checks, are exactly the content this engine recorded for
/// `path`. The caller then uses those bytes and never reads the file again, so
/// a file replaced after this check cannot reach its consumer.
pub fn trusted_bytes(path: &Path, bytes: &[u8]) -> bool {
    let Some(record) = record_path(path) else {
        return false;
    };
    let hash = format!("{:x}", Sha256::digest(bytes));
    std::fs::read_to_string(record).is_ok_and(|recorded| recorded_hash(&recorded) == hash)
}

/// The content hash of a record: its first line (a bound record carries what
/// the file was made for on a second line).
fn recorded_hash(record_text: &str) -> &str {
    record_text.lines().next().unwrap_or("").trim()
}

/// Record a file this engine has just written whose SHA-256 (lower-case hex)
/// the caller already computed from its bytes, so a large file is not read
/// twice. Best effort, like [`remember`].
pub fn remember_hash(path: &Path, sha256_hex: &str) {
    if let Some(record) = record_path(path) {
        let _ = write_record_preserving_pause(&record, sha256_hex);
    }
}

/// The facts record of a file: kept apart from its origin record, beside it in
/// the private index, keyed by the same canonical path.
fn facts_record_path(file: &Path) -> Option<PathBuf> {
    let canonical = std::fs::canonicalize(file).ok()?;
    let mut h = Sha256::new();
    h.update(b"facts\n");
    h.update(canonical.to_string_lossy().as_bytes());
    Some(
        crate::private_work::work_root()?
            .join("cache-trust")
            .join(format!("{:x}", h.finalize())),
    )
}

/// Keep `facts` (one line of text the caller can read back) for the file whose
/// SHA-256 is `sha256_hex`, outside the project, like its origin record. `None`
/// removes an earlier record. Best effort: without it the caller verifies again.
pub fn remember_facts(file: &Path, sha256_hex: &str, facts: Option<&str>) {
    let Some(record) = facts_record_path(file) else {
        return;
    };
    match facts {
        Some(facts) if !facts.contains('\n') && index_dir().is_some() => {
            let _ = std::fs::write(record, format!("{sha256_hex}\n{facts}"));
        }
        _ => {
            let _ = std::fs::remove_file(record);
        }
    }
}

/// The facts [`remember_facts`] kept, only while they belong to a file whose
/// current SHA-256 is `sha256_hex` and this engine recorded that hash.
pub fn trusted_facts(file: &Path, sha256_hex: &str) -> Option<String> {
    if !trusted_hash(file, sha256_hex) {
        return None;
    }
    let text = std::fs::read_to_string(facts_record_path(file)?).ok()?;
    let (hash, facts) = text.split_once('\n')?;
    (hash == sha256_hex).then(|| facts.to_string())
}

/// True when this engine recorded exactly `sha256_hex` for the file at `path`.
/// The caller must have computed the hash from the file's current bytes; the
/// record (outside the project) is what proves this engine wrote them.
pub fn trusted_hash(path: &Path, sha256_hex: &str) -> bool {
    record_path(path)
        .and_then(|record| std::fs::read_to_string(record).ok())
        .is_some_and(|recorded| !sha256_hex.is_empty() && recorded_hash(&recorded) == sha256_hex)
}

/// True when the cached window is one this engine wrote and is unchanged.
pub fn trusted(segment: &Path) -> bool {
    trusted_up_to(segment, MAX_HASHED_BYTES)
}

/// The most this module reads to check one derived file (64 GiB): a file
/// larger than anything the engine writes is encoded again, never hashed.
const MAX_HASHED_BYTES: u64 = 64 << 30;

fn trusted_up_to(segment: &Path, max_bytes: u64) -> bool {
    matches_record(segment, max_bytes, None).unwrap_or(false)
}

/// [`remember`] bound to what the file was made FOR (an asset id and its
/// source hash, a title's settings): a file this engine made for something
/// else, reached by another name or a link, does not count.
pub fn remember_bound(file: &Path, binding: &str) {
    remember_record(file, Some(binding));
}

/// Record a freshly published file using the digest of its private staged
/// bytes. Never hash a pre-existing destination to mint producer origin.
/// False means publication succeeded but its origin could not be retained.
pub fn remember_bound_hash(file: &Path, binding: &str, hash: &str) -> bool {
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    record_path(file).is_some_and(|record| {
        write_record_preserving_pause(&record, &format!("{hash}\n{}", binding_digest(binding)))
    })
}

const PAUSED_SOURCE_MARKER: &str = "paused-source/1";

/// Record that a freshly published source came from a paused capture. The
/// marker makes the proof requirement survive later manifest or source edits;
/// it does not by itself approve the current file or capture facts.
pub fn remember_paused_source_hash(
    file: &Path,
    binding: &str,
    hash: &str,
    staged_metadata: Option<&std::fs::Metadata>,
) -> bool {
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let Some(record) = record_path(file) else {
        return false;
    };
    let mut body = format!(
        "{hash}\n{}\n{PAUSED_SOURCE_MARKER}",
        binding_digest(binding)
    );
    if let Some(stat) = staged_metadata.and_then(stat_key) {
        body.push('\n');
        body.push_str(&stat);
    }
    index_dir().is_some() && std::fs::write(record, body).is_ok()
}

/// Metadata-only producer proof for the recording status display.
pub fn paused_source_stat_matches(file: &Path, binding: &str) -> bool {
    let (Some(record), Some(stat)) = (paused_source_record_path(file), source_stat(file)) else {
        return false;
    };
    let cut_core::store::BoundedCacheRead::Bytes(bytes) =
        cut_core::store::read_bounded_cache(&record, 256)
    else {
        return false;
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return false;
    };
    let mut lines = text.lines();
    lines
        .next()
        .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        && lines.next() == Some(binding_digest(binding).as_str())
        && lines.next() == Some(PAUSED_SOURCE_MARKER)
        && lines.next() == Some(stat.as_str())
        && lines.next().is_none()
}

/// Read the external requirement marker without accepting the source bytes or
/// current manifest. The caller must separately verify their binding.
pub fn paused_source_origin_recorded(file: &Path) -> bool {
    paused_source_record_path(file)
        .and_then(|record| std::fs::read_to_string(record).ok())
        .is_some_and(|text| has_paused_source_marker(&text))
}

/// Use the fixed output name even if its file vanished or became a link. The
/// producer's regular file has this same canonical path when it records origin.
fn paused_source_record_path(file: &Path) -> Option<PathBuf> {
    let canonical = std::fs::canonicalize(file.parent()?)
        .ok()?
        .join(file.file_name()?);
    let mut hash = Sha256::new();
    hash.update(canonical.to_string_lossy().as_bytes());
    // A requirement query must not create or chmod the private index.
    Some(
        crate::private_work::work_root()?
            .join("cache-trust")
            .join(format!("{:x}", hash.finalize())),
    )
}

fn has_paused_source_marker(text: &str) -> bool {
    text.lines().nth(2) == Some(PAUSED_SOURCE_MARKER)
}

fn write_record_preserving_pause(record: &Path, text: &str) -> bool {
    if index_dir().is_none() {
        return false;
    }
    let require_pause = match std::fs::read_to_string(record) {
        Ok(previous) => has_paused_source_marker(&previous),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => return false,
    };
    let body = if require_pause {
        // Unbound records still reserve line two. The marker is always line three.
        format!(
            "{text}{}\n{PAUSED_SOURCE_MARKER}",
            if text.contains('\n') { "" } else { "\n" }
        )
    } else {
        text.to_string()
    };
    std::fs::write(record, body).is_ok()
}

/// Discard only this output's engine-origin record after failed publication.
/// The derived file itself is left for the caller's ownership/recovery protocol.
pub fn forget(file: &Path) {
    if let Some(record) = record_path(file) {
        let _ = std::fs::remove_file(record);
    }
}

/// True when this engine made the file for exactly `binding` and it is unchanged.
pub fn trusted_bound(file: &Path, binding: &str) -> bool {
    matches_record(file, MAX_HASHED_BYTES, Some(binding)).unwrap_or(false)
}

fn binding_digest(binding: &str) -> String {
    format!("{:x}", Sha256::digest(binding.as_bytes()))
}

fn remember_record(file: &Path, binding: Option<&str>) {
    if let (Some(record), Some(hash)) = (record_path(file), content_hash(file, u64::MAX)) {
        let text = match binding {
            Some(binding) => format!("{hash}\n{}", binding_digest(binding)),
            None => hash,
        };
        let _ = write_record_preserving_pause(&record, &text);
    }
}

/// Record that this engine read `binding` (an asset's probe) from the source
/// file at `source` as it is now: its size and modification time, not its
/// content (a source can be gigabytes; hashing it at every open would freeze a
/// large project). Keyed apart from derived-file records.
pub fn remember_source(source: &Path, binding: &str) {
    if let (Some(record), Some(stat)) = (source_record_path(source), source_stat(source)) {
        let _ = std::fs::write(record, format!("{stat}\n{}", binding_digest(binding)));
    }
}

/// True when this engine recorded `binding` for this source file and the file
/// has the same size and modification time since.
pub fn source_unchanged_for(source: &Path, binding: &str) -> bool {
    let (Some(record), Some(stat)) = (source_record_path(source), source_stat(source)) else {
        return false;
    };
    std::fs::read_to_string(record)
        .is_ok_and(|text| text == format!("{stat}\n{}", binding_digest(binding)))
}

fn source_record_path(source: &Path) -> Option<PathBuf> {
    let canonical = std::fs::canonicalize(source).ok()?;
    let mut h = Sha256::new();
    h.update(b"source\n");
    h.update(canonical.to_string_lossy().as_bytes());
    Some(index_dir()?.join(format!("{:x}", h.finalize())))
}

fn source_stat(source: &Path) -> Option<String> {
    stat_key(&std::fs::metadata(source).ok()?)
}

fn stat_key(meta: &std::fs::Metadata) -> Option<String> {
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some(format!("stat:{}:{modified}", meta.len()))
}

/// Check the private record and any required binding before reading file bytes.
fn matches_record(file: &Path, max_bytes: u64, binding: Option<&str>) -> Option<bool> {
    let text = std::fs::read_to_string(record_path(file)?).ok()?;
    if binding.is_some_and(|binding| {
        text.lines().nth(1).map(str::trim) != Some(binding_digest(binding).as_str())
    }) {
        return Some(false);
    }
    Some(recorded_hash(&text) == content_hash(file, max_bytes)?)
}

#[cfg(test)]
#[path = "cache_trust_tests.rs"]
mod tests;
