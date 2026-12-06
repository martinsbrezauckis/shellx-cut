//! Safe, process-free inspection of unsealed camera MP4 files beside a take.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::manifest::is_plain_regular_file;
use crate::single_name::has_single_name;

pub use crate::camera_runs::{
    camera_run_index, camera_run_leaf, MAX_CAMERA_RUNS, MAX_CAMERA_RUN_BYTES,
    MAX_CAMERA_TOTAL_BYTES,
};

#[path = "camera_inventory.rs"]
mod camera_inventory;
pub use camera_inventory::list_unsealed_camera_files;

pub const CAMERA_RECOVERY_CACHE_FILE: &str = "camera-recovery.json";
pub const CAMERA_RECOVERY_CACHE_SCHEMA: &str = "shellx-cut/camera-recovery/1";
/// Camera files listed per take (only names that pass the `.mp4` filter count).
const MAX_CAMERA_ENTRIES: usize = MAX_CAMERA_RUNS;
/// Directory entries read at all, whatever their names, so the walk itself is bounded.
const MAX_CAMERA_DIR_READS: usize = 256;
const MAX_PROJECT_JSON_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CACHE_BYTES: u64 = 64 * 1024;
const MAX_MOOV_BYTES: u64 = 16 * 1024 * 1024;
/// Top-level boxes read from one file. A fragmented file has two per fragment
/// (`moof`, `mdat`), so 65,536 boxes reach 32,767 fragments; a file of millions
/// of tiny boxes is refused after a bounded amount of seek and read work.
pub(crate) const MAX_TOP_LEVEL_BOXES: usize = 65_536;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum UnsealedCameraKind {
    #[serde(rename = "camera (not finalized)")]
    NotFinalized,
    #[serde(rename = "unreadable")]
    Unreadable,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UnsealedCameraFile {
    pub name: String,
    pub kind: UnsealedCameraKind,
    pub readable: bool,
    #[serde(skip_serializing, default)]
    pub usable_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CameraRecoveryCache {
    pub schema: String,
    pub files: Vec<CameraRecoveryCacheEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CameraRecoveryCacheEntry {
    pub name: String,
    pub bytes: u64,
    pub readable: bool,
    pub usable_bytes: u64,
}

/// True when a camera leaf name has no path separators, drive prefix, or control chars.
pub fn is_safe_camera_leaf(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}

/// Public label for a camera file: strip `.camera-staging/` and replace any
/// non-leaf name with a neutral 1-based label such as `"camera file 2"`.
pub fn public_camera_file_name(raw_name: &str, index: usize) -> String {
    let leaf = raw_name
        .strip_prefix(".camera-staging/")
        .unwrap_or(raw_name);
    if is_safe_camera_leaf(leaf) {
        leaf.to_string()
    } else {
        format!("camera file {}", index + 1)
    }
}

fn is_plain_leaf_name(name: &str) -> bool {
    is_safe_camera_leaf(name)
}

fn inspect_entry(
    camera_dir: &Path,
    name: String,
    cache: Option<&CameraRecoveryCache>,
) -> UnsealedCameraFile {
    let leaf = name.strip_prefix(".camera-staging/").unwrap_or(&name);
    if !is_plain_leaf_name(leaf) {
        return unreadable(name);
    }
    let path = camera_dir.join(leaf);
    if !is_plain_regular_file(&path).unwrap_or(false) {
        return unreadable(name);
    }
    let Ok(file) = File::open(&path) else {
        return unreadable(name);
    };
    if !has_single_name(&file).unwrap_or(false) {
        return unreadable(name);
    }
    let Ok(meta) = file.metadata() else {
        return unreadable(name);
    };
    let bytes = meta.len();
    if let Some(cached) =
        cache.and_then(|c| c.files.iter().find(|e| e.name == name && e.bytes == bytes))
    {
        return if cached.readable && cached.usable_bytes > 0 && cached.usable_bytes <= bytes {
            UnsealedCameraFile {
                name,
                kind: UnsealedCameraKind::NotFinalized,
                readable: true,
                usable_bytes: cached.usable_bytes,
            }
        } else {
            unreadable(name)
        };
    }
    match inspect_mp4_file(file, bytes) {
        Some(usable_bytes) if usable_bytes > 0 && usable_bytes <= bytes => UnsealedCameraFile {
            name,
            kind: UnsealedCameraKind::NotFinalized,
            readable: true,
            usable_bytes,
        },
        _ => unreadable(name),
    }
}

fn unreadable(name: String) -> UnsealedCameraFile {
    UnsealedCameraFile {
        name,
        kind: UnsealedCameraKind::Unreadable,
        readable: false,
        usable_bytes: 0,
    }
}

pub(super) fn sealed_camera_name(capture_dir: &Path) -> Option<String> {
    let project_path = capture_dir.join("project.json");
    if !is_plain_regular_file(&project_path).unwrap_or(false) {
        return None;
    }
    let meta = fs::symlink_metadata(&project_path).ok()?;
    if meta.len() > MAX_PROJECT_JSON_BYTES {
        return None;
    }
    let bytes = fs::read(&project_path).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let video = value
        .get("camera_artifact")
        .and_then(|art| art.get("video"))
        .and_then(|v| v.as_str())?;
    let name = video.strip_prefix("camera/")?;
    is_plain_leaf_name(name).then(|| name.to_string())
}

pub(super) fn read_recovery_cache(capture_dir: &Path) -> Option<CameraRecoveryCache> {
    let path = capture_dir.join(CAMERA_RECOVERY_CACHE_FILE);
    if !is_plain_regular_file(&path).unwrap_or(false) {
        return None;
    }
    let meta = fs::symlink_metadata(&path).ok()?;
    if meta.len() > MAX_CACHE_BYTES {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    let cache: CameraRecoveryCache = serde_json::from_slice(&bytes).ok()?;
    (cache.schema == CAMERA_RECOVERY_CACHE_SCHEMA).then_some(cache)
}

#[derive(Clone, Copy)]
struct Mp4Box {
    kind: [u8; 4],
    body: u64,
    end: u64,
    explicit_size: bool,
}

fn read_box(file: &mut File, at: u64, parent_end: u64) -> io::Result<Mp4Box> {
    let remaining = parent_end
        .checked_sub(at)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "box past parent"))?;
    if remaining < 8 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "truncated box",
        ));
    }
    file.seek(SeekFrom::Start(at))?;
    let mut header = [0u8; 8];
    file.read_exact(&mut header)?;
    let short_size = u32::from_be_bytes(header[..4].try_into().unwrap());
    let mut kind = [0u8; 4];
    kind.copy_from_slice(&header[4..]);
    let (size, header_size, explicit_size) = if short_size == 1 {
        if remaining < 16 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated ext",
            ));
        }
        let mut ext = [0u8; 8];
        file.read_exact(&mut ext)?;
        (u64::from_be_bytes(ext), 16u64, true)
    } else if short_size == 0 {
        (remaining, 8u64, false)
    } else {
        (u64::from(short_size), 8u64, true)
    };
    if size < header_size || size > remaining {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad box bounds"));
    }
    Ok(Mp4Box {
        kind,
        body: at + header_size,
        end: at + size,
        explicit_size,
    })
}

/// Pure-Rust MP4 box and fragment scan. Returns `Some(usable_bytes)` when the
/// container has a valid video `moov` and either at least one complete
/// `(moof, mdat)` fragment pair (returning the end of the last whole fragment)
/// or a complete non-fragmented container with `stts` samples.
pub(crate) fn inspect_mp4_file(mut file: File, file_len: u64) -> Option<u64> {
    if file_len < 16 {
        return None;
    }
    let actual_len = file.metadata().ok()?.len();
    let len = file_len.min(actual_len);
    let mut at = 0_u64;
    let mut video_samples = 0_u64;
    let mut has_video_moov = false;
    let mut saw_moof = false;
    let mut pending_moof = false;
    let mut complete_fragments = 0_u64;
    let mut last_fragment_end = 0_u64;
    let mut saw_complete_mdat = false;
    let mut truncated_tail = false;

    let mut boxes = 0_usize;

    while at < len {
        if boxes == MAX_TOP_LEVEL_BOXES {
            return None;
        }
        boxes += 1;
        let Ok(box_) = read_box(&mut file, at, len) else {
            truncated_tail = true;
            break;
        };
        match &box_.kind {
            b"moov" => {
                let samples = moov_video_samples(&mut file, box_)?;
                has_video_moov = true;
                video_samples = samples;
            }
            b"moof" => {
                saw_moof = true;
                pending_moof = box_.explicit_size && box_.end - box_.body >= 8;
            }
            b"mdat" => {
                if pending_moof {
                    if box_.explicit_size {
                        complete_fragments += 1;
                        last_fragment_end = box_.end;
                    }
                    pending_moof = false;
                } else {
                    saw_complete_mdat = true;
                }
            }
            _ => {}
        }
        at = box_.end;
    }
    if !has_video_moov {
        return None;
    }
    if complete_fragments > 0 {
        return Some(last_fragment_end);
    }
    if !saw_moof && !truncated_tail && saw_complete_mdat && video_samples > 0 {
        return Some(len);
    }
    None
}

fn moov_video_samples(file: &mut File, moov: Mp4Box) -> Option<u64> {
    if moov.end - moov.body > MAX_MOOV_BYTES {
        return None;
    }
    let mut at = moov.body;
    while at < moov.end {
        let child = read_box(file, at, moov.end).ok()?;
        if &child.kind == b"trak" {
            if let Some(samples) = trak_video_samples(file, child) {
                return Some(samples);
            }
        }
        at = child.end;
    }
    None
}

fn trak_video_samples(file: &mut File, trak: Mp4Box) -> Option<u64> {
    let mdia = find_child(file, trak, b"mdia")?;
    let hdlr = find_child(file, mdia, b"hdlr")?;
    if hdlr.end - hdlr.body < 12 {
        return None;
    }
    file.seek(SeekFrom::Start(hdlr.body)).ok()?;
    let mut hdlr_prefix = [0u8; 12];
    file.read_exact(&mut hdlr_prefix).ok()?;
    if &hdlr_prefix[8..12] != b"vide" {
        return None;
    }
    let mdhd = find_child(file, mdia, b"mdhd")?;
    if mdhd.end - mdhd.body < 24 {
        return None;
    }
    let minf = find_child(file, mdia, b"minf")?;
    let stbl = find_child(file, minf, b"stbl")?;
    let stts = find_child(file, stbl, b"stts")?;
    if stts.end - stts.body < 8 {
        return None;
    }
    file.seek(SeekFrom::Start(stts.body + 4)).ok()?;
    let mut count_buf = [0u8; 4];
    file.read_exact(&mut count_buf).ok()?;
    let entry_count = u64::from(u32::from_be_bytes(count_buf));
    if entry_count.checked_mul(8) != Some(stts.end - stts.body - 8) {
        return None;
    }
    let mut samples = 0_u64;
    let mut entry = [0u8; 8];
    for _ in 0..entry_count {
        file.read_exact(&mut entry).ok()?;
        samples =
            samples.checked_add(u64::from(u32::from_be_bytes(entry[..4].try_into().ok()?)))?;
    }
    Some(samples)
}

fn find_child(file: &mut File, parent: Mp4Box, target: &[u8; 4]) -> Option<Mp4Box> {
    let mut at = parent.body;
    while at < parent.end {
        let child = read_box(file, at, parent.end).ok()?;
        if &child.kind == target {
            return Some(child);
        }
        at = child.end;
    }
    None
}
