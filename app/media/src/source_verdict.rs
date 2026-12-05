//! Installation-local, owner-only remembered verdicts for project source files.
//!
//! Each project gets ONE compact, bounded, MAC-authenticated index file under
//! `private_work::work_root()` (`source-verdicts/<project_key>.idx`) rather than
//! one file per source (avoiding 500 antivirus scans on Windows project open).
//! Nothing is ever written inside the project folder or edit log, so a received
//! project cannot bring a "verified" verdict with it. A damaged, oversized,
//! linked, or foreign-installation index is treated as empty.

use cut_core::store::{read_bounded_cache_detailed, BoundedCacheRead};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const SUBDIR: &str = "source-verdicts";
const KEY_FILE: &str = "verdict.key";
const KEY_BYTES: usize = 32;
const INDEX_MAGIC: &[u8] = b"shellx-cut-source-verdicts-v2\n";
const HMAC_DOMAIN: &[u8] = b"shellx-cut-source-verdicts-v2\0";
const MAX_INDEX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 16_384;
const SAME_TICK_SAFETY_WINDOW_NANOS: i128 = 3_000_000_000;
const FUTURE_CLOCK_SKEW_WINDOW_NANOS: i128 = 10 * 60 * 1_000_000_000;

/// What the engine concluded after checking a source file against its recorded hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalVerdictKind {
    Unchanged,
    Changed,
}

/// Fast-path filesystem observation: byte length, modification timestamp in nanoseconds,
/// and on Unix the inode number and status-change timestamp (`ctime_nanos`) from the same `stat`.
///
/// Windows note: `std::fs::metadata` (`GetFileAttributesExW`) does not expose NTFS `FileId` or
/// `ChangeTime`; reading them requires opening a file handle (`CreateFileW(FILE_READ_ATTRIBUTES)` +
/// `GetFileInformationByHandleEx`), which adds an extra open + antivirus filter hook per file,
/// so Windows uses `(len, mtime_nanos)` with `ino: None, ctime_nanos: None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileStat {
    pub len: u64,
    pub mtime_nanos: i128,
    pub ino: Option<u64>,
    pub ctime_nanos: Option<i128>,
}

/// A remembered source verdict paired with the file metadata it was observed at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalSourceVerdict {
    pub stat: FileStat,
    pub verdict: LocalVerdictKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EntryValue {
    verdict: LocalSourceVerdict,
    seq: u64,
}

/// In-memory view of one project's local source-verdict index.
#[derive(Debug, Clone, Default)]
pub struct LocalVerdictIndex {
    entries: HashMap<String, EntryValue>,
    next_seq: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredEntry {
    key: String,
    len: u64,
    mtime_secs: i64,
    mtime_subsec_nanos: u32,
    ino: Option<u64>,
    ctime_secs: Option<i64>,
    ctime_subsec_nanos: Option<u32>,
    verdict: LocalVerdictKind,
    seq: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredIndexPayload {
    entries: Vec<StoredEntry>,
}

impl LocalVerdictIndex {
    /// Look up the remembered verdict for `(canonical_path, recorded_hash)`.
    pub fn get(&self, canonical_path: &Path, recorded_hash: &str) -> Option<LocalSourceVerdict> {
        let key = entry_key(canonical_path, recorded_hash);
        self.entries.get(&key).map(|entry| entry.verdict)
    }

    /// Record or update a verdict for `(canonical_path, recorded_hash)`, keeping
    /// the index bounded at `MAX_ENTRIES`.
    pub fn record(
        &mut self,
        canonical_path: &Path,
        recorded_hash: &str,
        verdict: LocalSourceVerdict,
    ) {
        let key = entry_key(canonical_path, recorded_hash);
        self.next_seq = self.next_seq.saturating_add(1);
        let seq = self.next_seq;
        self.entries.insert(key, EntryValue { verdict, seq });
        self.evict_if_needed();
    }

    /// Drop any remembered entry for `(canonical_path, recorded_hash)`.
    pub fn remove(&mut self, canonical_path: &Path, recorded_hash: &str) -> bool {
        let key = entry_key(canonical_path, recorded_hash);
        self.entries.remove(&key).is_some()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn evict_if_needed(&mut self) {
        while self.entries.len() > MAX_ENTRIES {
            let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.seq)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.entries.remove(&oldest_key);
        }
    }

    fn to_payload(&self) -> StoredIndexPayload {
        let mut entries: Vec<StoredEntry> = self
            .entries
            .iter()
            .map(|(key, value)| {
                let (mtime_secs, mtime_subsec_nanos) =
                    nanos_to_parts(value.verdict.stat.mtime_nanos);
                let (ctime_secs, ctime_subsec_nanos) = match value.verdict.stat.ctime_nanos {
                    Some(ctime) => {
                        let (secs, subsec) = nanos_to_parts(ctime);
                        (Some(secs), Some(subsec))
                    }
                    None => (None, None),
                };
                StoredEntry {
                    key: key.clone(),
                    len: value.verdict.stat.len,
                    mtime_secs,
                    mtime_subsec_nanos,
                    ino: value.verdict.stat.ino,
                    ctime_secs,
                    ctime_subsec_nanos,
                    verdict: value.verdict.verdict,
                    seq: value.seq,
                }
            })
            .collect();
        entries.sort_by_key(|entry| entry.seq);
        StoredIndexPayload { entries }
    }

    fn from_payload(payload: StoredIndexPayload) -> Option<Self> {
        let mut entries = HashMap::with_capacity(payload.entries.len().min(MAX_ENTRIES));
        let mut next_seq = 0u64;
        for item in payload.entries {
            if !is_hex_sha256(&item.key) || item.mtime_subsec_nanos >= 1_000_000_000 {
                return None;
            }
            let ctime_nanos = match (item.ino, item.ctime_secs, item.ctime_subsec_nanos) {
                (Some(_), Some(secs), Some(subsec)) if subsec < 1_000_000_000 => {
                    Some(parts_to_nanos(secs, subsec))
                }
                (None, None, None) => None,
                _ => return None,
            };
            let mtime_nanos = parts_to_nanos(item.mtime_secs, item.mtime_subsec_nanos);
            next_seq = next_seq.max(item.seq);
            entries.insert(
                item.key,
                EntryValue {
                    verdict: LocalSourceVerdict {
                        stat: FileStat {
                            len: item.len,
                            mtime_nanos,
                            ino: item.ino,
                            ctime_nanos,
                        },
                        verdict: item.verdict,
                    },
                    seq: item.seq,
                },
            );
        }
        let mut index = Self { entries, next_seq };
        index.evict_if_needed();
        Some(index)
    }
}

/// Capture `(byte_len, mtime_nanos)` (plus Unix `ino` and `ctime_nanos`) for a
/// regular file without opening it. Returns `None` for missing paths, directories,
/// pipes, devices, or sockets.
pub fn capture_regular_file_stat(path: &Path) -> Option<FileStat> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let modified = meta.modified().ok()?;
    #[cfg(unix)]
    let (ino, ctime_nanos) = {
        use std::os::unix::fs::MetadataExt;
        let ctime_nanos = i128::from(meta.ctime())
            .saturating_mul(1_000_000_000)
            .saturating_add(i128::from(meta.ctime_nsec()));
        (Some(meta.ino()), Some(ctime_nanos))
    };
    #[cfg(not(unix))]
    let (ino, ctime_nanos) = (None, None);
    Some(FileStat {
        len: meta.len(),
        mtime_nanos: system_time_to_nanos(modified),
        ino,
        ctime_nanos,
    })
}

/// Returns `true` when `timestamp_nanos` is safe to remember against `now_nanos`:
/// - Past/present: must be at least 3 seconds before `now`, covering coarse
///   filesystem timestamp ticks (e.g. 2s on FAT/exFAT) and same-tick edits.
/// - Small future (up to 10 minutes ahead): NOT remembered. A system clock set
///   back slightly or a NAS whose clock runs ahead can cross or match that tick
///   on a subsequent edit within the skew window.
/// - Far future (> 10 minutes ahead, e.g. camera clock set to 2035): remembered,
///   because wall time will not catch up during editing and an ordinary edit sets
///   today's timestamp, changing the stat immediately.
fn is_timestamp_rememberable_at_nanos(timestamp_nanos: i128, now_nanos: i128) -> bool {
    timestamp_nanos <= now_nanos.saturating_sub(SAME_TICK_SAFETY_WINDOW_NANOS)
        || timestamp_nanos > now_nanos.saturating_add(FUTURE_CLOCK_SKEW_WINDOW_NANOS)
}

/// Returns `true` when `stat` is safe to remember relative to `now`:
/// - On Unix (`ctime_nanos = Some`): checks `ctime_nanos` (the kernel sets `ctime`
///   and copying or `utimensat`/`touch` cannot set it back), ignoring `mtime_nanos`.
///   - Changes still missed on Unix: only an in-place same-length overwrite where a
///     privileged clock jump or offline/FUSE/remote filesystem keeps identical
///     `(len, mtime, ino, ctime)`.
/// - On Windows (`ctime_nanos = None`): checks `mtime_nanos` with the same 3s past
///   and 10m future skew windows.
///   - Changes still missed on Windows: a same-length edit that restores/preserves
///     `mtime` (e.g. `SetFileTime`) or happens while the system clock matches the
///     recorded `mtime`.
pub fn is_stat_rememberable_at(stat: FileStat, now: std::time::SystemTime) -> bool {
    let now_nanos = system_time_to_nanos(now);
    let timestamp_nanos = stat.ctime_nanos.unwrap_or(stat.mtime_nanos);
    is_timestamp_rememberable_at_nanos(timestamp_nanos, now_nanos)
}

/// Directly apply the Windows (`mtime_nanos`-only, no `ctime`) rememberability rule
/// relative to `now` (callable on every system for cross-platform unit tests).
pub fn is_windows_stat_rememberable_at(stat: FileStat, now: std::time::SystemTime) -> bool {
    let now_nanos = system_time_to_nanos(now);
    is_timestamp_rememberable_at_nanos(stat.mtime_nanos, now_nanos)
}

/// Returns `true` when `stat` is safe to remember relative to the current wall clock.
pub fn is_stat_rememberable(stat: FileStat) -> bool {
    is_stat_rememberable_at(stat, std::time::SystemTime::now())
}

/// Load the project's local source-verdict index from `private_work::work_root()`.
/// Any missing, damaged, linked, oversized, or foreign-installation file yields empty.
pub fn load_project_index(project_dir: &Path) -> LocalVerdictIndex {
    let Some(root) = crate::private_work::work_root() else {
        return LocalVerdictIndex::default();
    };
    load_project_index_in(&root, project_dir)
}

/// Save the project's local source-verdict index atomically into `private_work::work_root()`.
pub fn save_project_index(project_dir: &Path, index: &LocalVerdictIndex) -> bool {
    let Some(root) = crate::private_work::work_root() else {
        return false;
    };
    save_project_index_in(&root, project_dir, index)
}

/// Load a project's index from an explicit work root (used directly by tests).
pub fn load_project_index_in(work_root: &Path, project_dir: &Path) -> LocalVerdictIndex {
    let Some(dir) = existing_private_dir(work_root) else {
        return LocalVerdictIndex::default();
    };
    let Some(project_key) = project_index_key(project_dir) else {
        return LocalVerdictIndex::default();
    };
    let Some(key) = read_existing_key(&dir.join(KEY_FILE)) else {
        return LocalVerdictIndex::default();
    };
    let idx_path = dir.join(format!("{project_key}.idx"));
    let Ok(BoundedCacheRead::Bytes(bytes)) =
        read_bounded_cache_detailed(&idx_path, MAX_INDEX_BYTES)
    else {
        return LocalVerdictIndex::default();
    };
    parse_authenticated_index(&bytes, &key, &project_key).unwrap_or_default()
}

/// Atomically persist a project's index into an explicit work root.
pub fn save_project_index_in(
    work_root: &Path,
    project_dir: &Path,
    index: &LocalVerdictIndex,
) -> bool {
    let Some(dir) = ensure_private_dir(work_root) else {
        return false;
    };
    let Some(project_key) = project_index_key(project_dir) else {
        return false;
    };
    let Some(key) = load_or_create_key(&dir) else {
        return false;
    };
    let Some(bytes) = encode_authenticated_index(index, &key, &project_key) else {
        return false;
    };
    let idx_path = dir.join(format!("{project_key}.idx"));
    write_private_atomic(&dir, &idx_path, ".verdict-idx-", &bytes).is_ok()
}

fn system_time_to_nanos(time: std::time::SystemTime) -> i128 {
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => i128::try_from(d.as_nanos()).unwrap_or(i128::MAX),
        Err(err) => -(i128::try_from(err.duration().as_nanos()).unwrap_or(i128::MAX)),
    }
}

fn nanos_to_parts(nanos: i128) -> (i64, u32) {
    let secs = nanos.div_euclid(1_000_000_000);
    let subsec = nanos.rem_euclid(1_000_000_000) as u32;
    let clamped_secs = i64::try_from(secs).unwrap_or(if secs < 0 { i64::MIN } else { i64::MAX });
    (clamped_secs, subsec)
}

fn parts_to_nanos(secs: i64, subsec_nanos: u32) -> i128 {
    (i128::from(secs)) * 1_000_000_000 + i128::from(subsec_nanos)
}

fn entry_key(canonical_path: &Path, recorded_hash: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"entry\0");
    let path_bytes = canonical_path.as_os_str().as_encoded_bytes();
    h.update((path_bytes.len() as u64).to_le_bytes());
    h.update(path_bytes);
    h.update((recorded_hash.len() as u64).to_le_bytes());
    h.update(recorded_hash.as_bytes());
    hex_lower(&h.finalize())
}

fn project_index_key(project_dir: &Path) -> Option<String> {
    let canonical = std::fs::canonicalize(project_dir).ok()?;
    let mut h = Sha256::new();
    h.update(b"project\0");
    h.update(canonical.as_os_str().as_encoded_bytes());
    Some(hex_lower(&h.finalize()))
}

fn is_hex_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn decode_hex_32(hex: &[u8]) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, pair) in hex.as_chunks::<2>().0.iter().enumerate() {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

fn hmac_sha256(key: &[u8; KEY_BYTES], project_key: &str, payload: &[u8]) -> [u8; 32] {
    let mut inner_pad = [0x36u8; 64];
    let mut outer_pad = [0x5cu8; 64];
    for (index, byte) in key.iter().enumerate() {
        inner_pad[index] ^= byte;
        outer_pad[index] ^= byte;
    }
    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(HMAC_DOMAIN);
    inner.update(project_key.as_bytes());
    inner.update(b"\0");
    inner.update(payload);
    let digest = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(digest);
    outer.finalize().into()
}

fn ct_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn encode_authenticated_index(
    index: &LocalVerdictIndex,
    key: &[u8; KEY_BYTES],
    project_key: &str,
) -> Option<Vec<u8>> {
    let mut trimmed = index.clone();
    let payload_bytes = loop {
        let bytes = serde_json::to_vec(&trimmed.to_payload()).ok()?;
        let total = INDEX_MAGIC.len() + 65 + bytes.len();
        if total as u64 <= MAX_INDEX_BYTES {
            break bytes;
        }
        let oldest = trimmed
            .entries
            .iter()
            .min_by_key(|(_, entry)| entry.seq)
            .map(|(k, _)| k.clone())?;
        trimmed.entries.remove(&oldest);
    };
    let tag = hmac_sha256(key, project_key, &payload_bytes);
    let tag_hex = hex_lower(&tag);
    let mut out = Vec::with_capacity(INDEX_MAGIC.len() + 65 + payload_bytes.len());
    out.extend_from_slice(INDEX_MAGIC);
    out.extend_from_slice(tag_hex.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(&payload_bytes);
    Some(out)
}

fn parse_authenticated_index(
    bytes: &[u8],
    key: &[u8; KEY_BYTES],
    project_key: &str,
) -> Option<LocalVerdictIndex> {
    let rest = bytes.strip_prefix(INDEX_MAGIC)?;
    if rest.len() < 65 || rest[64] != b'\n' {
        return None;
    }
    let tag = decode_hex_32(&rest[..64])?;
    let payload_bytes = &rest[65..];
    let expected = hmac_sha256(key, project_key, payload_bytes);
    if !ct_eq_32(&tag, &expected) {
        return None;
    }
    let payload: StoredIndexPayload = serde_json::from_slice(payload_bytes).ok()?;
    LocalVerdictIndex::from_payload(payload)
}

fn existing_private_dir(work_root: &Path) -> Option<PathBuf> {
    let dir = work_root.join(SUBDIR);
    let meta = std::fs::symlink_metadata(&dir).ok()?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let euid = unsafe { libc::geteuid() };
        if meta.uid() != euid || (meta.permissions().mode() & 0o077) != 0 {
            return None;
        }
    }
    Some(dir)
}

fn ensure_private_dir(work_root: &Path) -> Option<PathBuf> {
    let dir = work_root.join(SUBDIR);
    std::fs::create_dir_all(&dir).ok()?;
    let meta = std::fs::symlink_metadata(&dir).ok()?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let euid = unsafe { libc::geteuid() };
        if meta.uid() != euid {
            return None;
        }
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).ok()?;
        let checked = std::fs::symlink_metadata(&dir).ok()?;
        if (checked.permissions().mode() & 0o777) != 0o700 {
            return None;
        }
    }
    Some(dir)
}

enum KeyStatus {
    Valid([u8; KEY_BYTES]),
    Missing,
    WrongLength,
    Refused,
}

#[cfg(unix)]
fn is_owner_and_mode_ok(uid: u32, mode: u32, expected_uid: u32) -> bool {
    uid == expected_uid && (mode & 0o077) == 0
}

fn inspect_existing_key(path: &Path) -> KeyStatus {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return KeyStatus::Missing,
        Err(_) => return KeyStatus::Refused,
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return KeyStatus::Refused;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let euid = unsafe { libc::geteuid() };
        if !is_owner_and_mode_ok(meta.uid(), meta.permissions().mode(), euid) {
            return KeyStatus::Refused;
        }
    }
    match read_bounded_cache_detailed(path, KEY_BYTES as u64) {
        Ok(BoundedCacheRead::Bytes(bytes)) if bytes.len() == KEY_BYTES => {
            let mut key = [0u8; KEY_BYTES];
            key.copy_from_slice(&bytes);
            KeyStatus::Valid(key)
        }
        Ok(BoundedCacheRead::Bytes(_)) | Ok(BoundedCacheRead::Oversized) => KeyStatus::WrongLength,
        Ok(BoundedCacheRead::Unavailable) | Err(_) => KeyStatus::Refused,
    }
}

fn read_existing_key(path: &Path) -> Option<[u8; KEY_BYTES]> {
    match inspect_existing_key(path) {
        KeyStatus::Valid(key) => Some(key),
        KeyStatus::Missing | KeyStatus::WrongLength | KeyStatus::Refused => None,
    }
}

fn move_aside_damaged_key(dir: &Path, key_path: &Path) -> Option<()> {
    for i in 0..64u32 {
        let backup = dir.join(format!("{KEY_FILE}.damaged-{i}"));
        if std::fs::symlink_metadata(&backup)
            .is_err_and(|err| err.kind() == io::ErrorKind::NotFound)
        {
            std::fs::rename(key_path, &backup).ok()?;
            return Some(());
        }
    }
    None
}

fn load_or_create_key(dir: &Path) -> Option<[u8; KEY_BYTES]> {
    let key_path = dir.join(KEY_FILE);
    match inspect_existing_key(&key_path) {
        KeyStatus::Valid(key) => return Some(key),
        KeyStatus::Refused => return None,
        KeyStatus::WrongLength => {
            move_aside_damaged_key(dir, &key_path)?;
        }
        KeyStatus::Missing => {}
    }
    let key = generate_key_bytes()?;
    let mut temp = tempfile::Builder::new()
        .prefix(".verdict-key-")
        .tempfile_in(dir)
        .ok()?;
    set_owner_only_file_permissions(temp.as_file()).ok()?;
    temp.write_all(&key).ok()?;
    temp.flush().ok()?;
    temp.as_file().sync_all().ok()?;
    match temp.persist_noclobber(&key_path) {
        Ok(_) => Some(key),
        Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => {
            read_existing_key(&key_path)
        }
        Err(_) => None,
    }
}

#[cfg(test)]
thread_local! {
    static FORCE_KEY_RNG_ERROR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn generate_key_bytes() -> Option<[u8; KEY_BYTES]> {
    #[cfg(test)]
    if FORCE_KEY_RNG_ERROR.with(std::cell::Cell::get) {
        return None;
    }
    let mut key = [0u8; KEY_BYTES];
    getrandom::fill(&mut key).ok()?;
    Some(key)
}

fn write_private_atomic(dir: &Path, target: &Path, prefix: &str, bytes: &[u8]) -> io::Result<()> {
    let mut temp = tempfile::Builder::new().prefix(prefix).tempfile_in(dir)?;
    set_owner_only_file_permissions(temp.as_file())?;
    temp.write_all(bytes)?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    temp.persist(target).map_err(|err| err.error)?;
    Ok(())
}

#[cfg(unix)]
fn set_owner_only_file_permissions(file: &std::fs::File) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn set_owner_only_file_permissions(_file: &std::fs::File) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
#[path = "source_verdict_tests.rs"]
mod tests;
