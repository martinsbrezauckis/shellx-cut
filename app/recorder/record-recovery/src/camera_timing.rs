//! Producer-bound first-frame timing for a camera run surviving interruption.
//!
//! This is an immutable one-entry journal. Its external origin record is made
//! from the bytes written by the native producer after its first accepted
//! frame. Recovery may read it, but can never mint origin from a discovered
//! camera file or a same-folder JSON claim.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{camera_run_index, is_plain_dir, is_plain_regular_file};

pub const CAMERA_TIMING_SCHEMA: &str = "shellx-cut/camera-run-timing/1";
const MAX_PIN_BYTES: u64 = 4096;

/// A Windows camera-only probe holds its run out of recovery until activation.
pub fn camera_resume_marker(media_path: &Path) -> PathBuf {
    media_path.with_extension("mp4.pending-resume")
}

pub fn camera_resume_pending(media_path: &Path) -> bool {
    !matches!(
        fs::symlink_metadata(camera_resume_marker(media_path)),
        Err(error) if error.kind() == io::ErrorKind::NotFound
    )
}

pub fn clear_camera_resume_marker(media_path: &Path) -> io::Result<()> {
    fs::remove_file(camera_resume_marker(media_path))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CameraTimingPin {
    pub schema: String,
    pub capture_id: String,
    pub run_leaf: String,
    /// First frame accepted by the native writer, on the shared compact clock.
    pub first_compact_ns: u64,
    /// Expected first MP4 presentation PTS after the writer's run rebase.
    /// Recovery verifies the first decoded picture before using this value.
    pub first_media_pts_ns: u64,
    /// Original device sample PTS, retained to audit the rebase.
    pub first_native_pts_ns: u64,
    pub media_identity: CameraFileIdentity,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct CameraFileIdentity {
    pub volume: u64,
    pub file: u64,
}

impl CameraTimingPin {
    /// Publish once, after the exact run's first sample was accepted. A failed
    /// sync or external-origin write leaves recovery timing-unverified.
    pub fn publish_first(
        capture_dir: &Path,
        capture_id: &str,
        run_leaf: &str,
        media_path: &Path,
        first_compact_ns: u64,
        first_media_pts_ns: u64,
        first_native_pts_ns: u64,
    ) -> io::Result<Self> {
        validate_route(capture_dir, capture_id, run_leaf, media_path)?;
        let media_identity = file_identity(media_path)?;
        let pin = Self {
            schema: CAMERA_TIMING_SCHEMA.into(),
            capture_id: capture_id.into(),
            run_leaf: run_leaf.into(),
            first_compact_ns,
            first_media_pts_ns,
            first_native_pts_ns,
            media_identity,
        };
        let path = pin.journal_path(capture_dir);
        let mut bytes = serde_json::to_vec(&pin).map_err(invalid_data)?;
        bytes.push(b'\n');
        if bytes.len() as u64 > MAX_PIN_BYTES {
            return Err(invalid("camera timing pin exceeds its size limit"));
        }
        let mut file = create_new_nofollow(&path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        sync_directory(capture_dir)?;
        // The independent record is bound to this run and capture root. Its
        // hash comes from producer bytes, never from a discovered destination.
        let hash = format!("{:x}", Sha256::digest(&bytes));
        if !cut_media::cache_trust::remember_bound_hash(
            &path,
            &binding(capture_dir, capture_id, run_leaf)?,
            &hash,
        ) {
            return Err(invalid("camera timing origin could not be retained"));
        }
        Ok(pin)
    }

    /// Return no timing for absent, planted, altered, copied, or differently
    /// bound pins. The caller must separately decode and verify retained media.
    pub fn read_trusted(
        capture_dir: &Path,
        capture_id: &str,
        run_leaf: &str,
        media_path: &Path,
    ) -> io::Result<Option<Self>> {
        validate_route(capture_dir, capture_id, run_leaf, media_path)?;
        let path = journal_path(capture_dir, run_leaf)?;
        if !is_plain_regular_file(&path).map_err(other)? {
            return Ok(None);
        }
        let meta = fs::metadata(&path)?;
        if meta.len() > MAX_PIN_BYTES {
            return Ok(None);
        }
        let Some(binding) = binding(capture_dir, capture_id, run_leaf).ok() else {
            return Ok(None);
        };
        if !cut_media::cache_trust::trusted_bound(&path, &binding) {
            return Ok(None);
        }
        let bytes = fs::read(&path)?;
        let bytes_hash = format!("{:x}", Sha256::digest(&bytes));
        if !cut_media::cache_trust::trusted_bound(&path, &binding)
            || !cut_media::cache_trust::trusted_hash(&path, &bytes_hash)
        {
            return Ok(None);
        }
        let Ok(pin) = serde_json::from_slice::<Self>(&bytes) else {
            return Ok(None);
        };
        if pin.schema != CAMERA_TIMING_SCHEMA
            || pin.capture_id != capture_id
            || pin.run_leaf != run_leaf
            || file_identity(media_path).ok() != Some(pin.media_identity)
        {
            return Ok(None);
        }
        let mut canonical = serde_json::to_vec(&pin).map_err(invalid_data)?;
        canonical.push(b'\n');
        Ok((bytes == canonical).then_some(pin))
    }

    /// Remove the timing for a discarded native run.
    pub fn discard(capture_dir: &Path, run_leaf: &str) -> io::Result<()> {
        match fs::remove_file(journal_path(capture_dir, run_leaf)?) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    pub fn journal_path(&self, capture_dir: &Path) -> PathBuf {
        journal_path(capture_dir, &self.run_leaf).expect("validated camera run leaf")
    }
}

fn validate_route(
    capture_dir: &Path,
    capture_id: &str,
    run_leaf: &str,
    media_path: &Path,
) -> io::Result<()> {
    if !crate::manifest::valid_capture_id(capture_id)
        || capture_dir
            .file_name()
            .is_none_or(|name| name != std::ffi::OsStr::new(capture_id))
        || camera_run_index(run_leaf).is_none()
        || !is_plain_dir(capture_dir).map_err(other)?
        || !is_plain_regular_file(media_path).map_err(other)?
    {
        return Err(invalid("camera timing route is not a local selected run"));
    }
    let staging = capture_dir.join(".camera-staging").join(run_leaf);
    let published = capture_dir.join("camera").join(run_leaf);
    if media_path != staging && media_path != published {
        return Err(invalid("camera timing media path is not the selected run"));
    }
    let parent = media_path
        .parent()
        .ok_or_else(|| invalid("camera run has no parent"))?;
    if !is_plain_dir(parent).map_err(other)? {
        return Err(invalid("camera run parent is not a plain directory"));
    }
    Ok(())
}

fn journal_path(capture_dir: &Path, run_leaf: &str) -> io::Result<PathBuf> {
    let (_, index) =
        camera_run_index(run_leaf).ok_or_else(|| invalid("invalid camera run leaf"))?;
    Ok(capture_dir.join(format!("camera-timing-run-{index:06}.journal.jsonl")))
}

fn binding(capture_dir: &Path, capture_id: &str, run_leaf: &str) -> io::Result<String> {
    let canonical = fs::canonicalize(capture_dir)?;
    let path_hash = format!(
        "{:x}",
        Sha256::digest(canonical.as_os_str().as_encoded_bytes())
    );
    Ok(format!(
        "{CAMERA_TIMING_SCHEMA}\0{path_hash}\0{capture_id}\0{run_leaf}"
    ))
}

fn create_new_nofollow(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options.open(path)
}

#[cfg(unix)]
fn file_identity(path: &Path) -> io::Result<CameraFileIdentity> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(invalid("camera run is not a regular file"));
    }
    Ok(CameraFileIdentity {
        volume: meta.dev(),
        file: meta.ino(),
    })
}

#[cfg(windows)]
fn file_identity(path: &Path) -> io::Result<CameraFileIdentity> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
    };
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(CameraFileIdentity {
        volume: u64::from(info.dwVolumeSerialNumber),
        file: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    })
}

#[cfg(not(any(unix, windows)))]
fn file_identity(_path: &Path) -> io::Result<CameraFileIdentity> {
    Err(invalid("camera timing has no file identity route"))
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(not(unix))]
fn sync_directory(_path: &Path) -> io::Result<()> {
    Ok(())
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn invalid_data(error: serde_json::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

fn other(error: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::other(error)
}
