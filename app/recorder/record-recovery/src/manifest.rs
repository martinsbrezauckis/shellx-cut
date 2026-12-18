//! Append-only checkpoint manifest. A publication record follows an atomic rename,
//! so a journal entry always names an immutable, completely finalized segment.

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::contract::{
    valid_receipt, CaptureManifest, CaptureStart, ManifestError, RecoveryReceipt, SCHEMA,
};
use crate::journal::Entry;
use crate::manifest_append::append_bytes_checked;
#[cfg(test)]
pub(crate) use crate::manifest_append::AppendFault;

pub const MANIFEST_FILE: &str = "capture.manifest.jsonl";

pub(crate) fn valid_capture_id(capture_id: &str) -> bool {
    !capture_id.is_empty()
        && capture_id.len() <= 128
        && capture_id != "."
        && capture_id != ".."
        && !capture_id.contains(['/', '\\', ':'])
}

/// Fixed journal-only identifier for an open segment. It is not an active
/// filesystem path: native encoders use a private random stage and recovery
/// deliberately ignores this logical name.
pub(crate) fn staging_name(sequence: u64) -> String {
    format!(".checkpoint-{sequence:06}.open.mp4")
}

pub(crate) fn checkpoint_name(sequence: u64) -> String {
    format!("checkpoints/segment-{sequence:06}.mp4")
}

pub(crate) fn checkpoint_path(root: &Path, sequence: u64) -> PathBuf {
    root.join(checkpoint_name(sequence))
}

/// Return false for a missing file, a link/reparse point, or a non-regular file.
/// Callers derive the path from the trusted capture root and sequence; they must
/// not probe, hash, stitch, or move the file until this succeeds.
pub(crate) fn is_local_checkpoint_file(root: &Path, sequence: u64) -> Result<bool, ManifestError> {
    Ok(is_plain_dir(&root.join("checkpoints"))?
        && is_plain_regular_file(&checkpoint_path(root, sequence))?)
}

pub fn is_plain_regular_file(path: &Path) -> Result<bool, ManifestError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(io(path, source)),
    };
    Ok(metadata.file_type().is_file()
        && !metadata.file_type().is_symlink()
        && !is_reparse(&metadata))
}

/// A directory that does not name another entry. On Windows only a reparse
/// point whose tag is a name surrogate (symbolic link, junction/mount point)
/// redirects a folder; the standard library reads that tag for
/// `symlink_metadata` (failing when it cannot) and reports exactly those as
/// symlinks. Other reparse points on a folder, such as a cloud-files
/// placeholder kept by a sync client, are the folder itself.
pub fn is_plain_dir(path: &Path) -> Result<bool, ManifestError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(io(path, source)),
    };
    Ok(metadata.file_type().is_dir() && !metadata.file_type().is_symlink())
}

/// Only a name-surrogate reparse point (symbolic link, junction) names another
/// entry, and the standard library reports exactly those as symlinks; cloud
/// placeholders and other reparse points are the file or folder itself.
fn is_reparse(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}
/// Exclusive writer for one capture. The server creates it before a backend starts;
/// a backend re-opens it to append only its own completed checkpoint records.
pub struct ManifestOwner {
    pub(crate) root: PathBuf,
    pub(crate) file: File,
    pub(crate) manifest: CaptureManifest,
    pub(crate) staging: Option<crate::staging::PrivateStagingGuard>,
    pub(crate) write_blocked: bool,
    #[cfg(test)]
    pub(crate) next_append_fault: Option<AppendFault>,
}

impl ManifestOwner {
    pub fn begin(root: &Path, start: CaptureStart) -> Result<Self, ManifestError> {
        Self::begin_with_fault(
            root,
            start,
            #[cfg(test)]
            None,
        )
    }

    pub(crate) fn begin_with_fault(
        root: &Path,
        start: CaptureStart,
        #[cfg(test)] first_fault: Option<AppendFault>,
    ) -> Result<Self, ManifestError> {
        if start.schema != SCHEMA
            || !valid_capture_id(&start.capture_id)
            || start.checkpoint_interval_ms == 0
            || !start.valid_output_cadence()
        {
            return Err(ManifestError::Invalid(
                "capture id, interval and output cadence must be valid".into(),
            ));
        }
        create_plain_dir(root)?;
        create_plain_dir(&root.join("checkpoints"))?;
        let path = root.join(MANIFEST_FILE);
        if fs::symlink_metadata(&path).is_ok() {
            return Err(ManifestError::Invalid(format!(
                "refusing to replace existing {}",
                path.display()
            )));
        }
        let mut options = OpenOptions::new();
        options.create_new(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(
                windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
            );
        }
        let file = options.open(&path).map_err(|source| io(&path, source))?;
        let mut owner = Self {
            root: root.to_path_buf(),
            file,
            manifest: CaptureManifest {
                start: start.clone(),
                checkpoints: Vec::new(),
                receipt: None,
                pauses: crate::pause::PauseSpans::empty(),
                settings_cuts: Vec::new(),
                openings: Vec::new(),
                torn_tail: false,
                valid_prefix: Vec::new(),
                torn_tail_bytes: None,
            },
            staging: None,
            write_blocked: false,
            #[cfg(test)]
            next_append_fault: first_fault,
        };
        if let Err(err) = owner.append(&Entry::Start(start)) {
            // Close the handle before removing the newly created empty file (required on Windows).
            drop(owner);
            let _ = fs::remove_file(&path);
            return Err(err);
        }
        Ok(owner)
    }

    pub fn open(root: &Path) -> Result<Self, ManifestError> {
        crate::writer_fence::ensure_free(&root.join(MANIFEST_FILE))?;
        let manifest = read_manifest(root)?;
        if manifest.torn_tail {
            return Err(ManifestError::Corrupt(
                "manifest has a torn final entry; recovery must quarantine it first".into(),
            ));
        }
        let path = root.join(MANIFEST_FILE);
        if !is_plain_dir(root)? || !is_plain_regular_file(&path)? {
            return Err(ManifestError::Invalid(
                "manifest root or file is not a local regular path".into(),
            ));
        }
        let file = open_append_nofollow(&path)?;
        crate::writer_fence::ensure_free(&path)?;
        Ok(Self {
            root: root.to_path_buf(),
            file,
            manifest,
            staging: None,
            write_blocked: false,
            #[cfg(test)]
            next_append_fault: None,
        })
    }

    pub fn manifest(&self) -> &CaptureManifest {
        &self.manifest
    }

    pub fn publish_receipt(&mut self, receipt: RecoveryReceipt) -> Result<(), ManifestError> {
        if self.manifest.receipt.is_some() {
            return Ok(());
        }
        self.ensure_writable()?;
        if !valid_receipt(
            &receipt,
            &self.manifest.checkpoints,
            !self.manifest.openings.is_empty(),
            &self.manifest.pauses,
        ) {
            return Err(ManifestError::Invalid(
                "recovery receipt is inconsistent with the capture journal".into(),
            ));
        }
        self.append(&Entry::Receipt(receipt.clone()))?;
        self.manifest.receipt = Some(receipt);
        Ok(())
    }

    pub(crate) fn ensure_writable(&self) -> Result<(), ManifestError> {
        crate::writer_fence::ensure_free(&self.root.join(MANIFEST_FILE))?;
        if self.write_blocked {
            return Err(write_blocked_error());
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn set_next_append_fault(&mut self, fault: AppendFault) {
        self.next_append_fault = Some(fault);
    }

    pub(crate) fn append(&mut self, entry: &Entry) -> Result<(), ManifestError> {
        self.ensure_writable()?;
        #[cfg(test)]
        crate::writer_fence::hooks::after_check();
        let bytes = serde_json::to_vec(entry)?;
        let manifest_path = self.root.join(MANIFEST_FILE);
        // The first check above is only a quick refusal. The one that counts
        // runs inside the journal's write lock, and the lock is held until
        // the write, its sync and any rollback are done.
        let section = crate::writer_fence::WriteSection::enter(&self.root, &self.file)?;
        if self.write_blocked {
            return Err(write_blocked_error());
        }
        #[cfg(test)]
        let fault = self.next_append_fault.take();
        append_bytes_checked(
            section,
            &mut self.file,
            &manifest_path,
            &bytes,
            #[cfg(test)]
            fault,
        )
        .map_err(|(err, blocked)| {
            if blocked {
                self.write_blocked = true;
            }
            err
        })
    }
}

fn write_blocked_error() -> ManifestError {
    ManifestError::Invalid(
        "capture manifest could not be restored after a write failure; further writes are refused"
            .into(),
    )
}

fn create_plain_dir(path: &Path) -> Result<(), ManifestError> {
    match fs::symlink_metadata(path) {
        Ok(_) => {
            return is_plain_dir(path)?
                .then_some(())
                .ok_or_else(|| ManifestError::Invalid("capture directory is not local".into()));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => return Err(io(path, source)),
    }
    let parent = path
        .parent()
        .ok_or_else(|| ManifestError::Invalid("capture directory has no safe parent".into()))?;
    if parent != path {
        create_plain_dir(parent)?;
    }
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(source) => return Err(io(path, source)),
    };
    is_plain_dir(path)?
        .then_some(())
        .ok_or_else(|| ManifestError::Invalid("capture directory is not local".into()))
}

fn open_append_nofollow(path: &Path) -> Result<File, ManifestError> {
    let mut options = OpenOptions::new();
    options.read(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    let file = crate::single_name::open_windows_handle_nofollow(path, &options)
        .map_err(|source| io(path, source))?;
    #[cfg(not(windows))]
    let file = options.open(path).map_err(|source| io(path, source))?;
    let meta = file.metadata().map_err(|source| io(path, source))?;
    if !meta.file_type().is_file() || meta.file_type().is_symlink() {
        return Err(ManifestError::Invalid(
            "manifest path is not a local regular file".into(),
        ));
    }
    // A second name (hard link) of another file is never appended to.
    if !crate::has_single_name(&file).map_err(|source| io(path, source))? {
        return Err(ManifestError::Invalid(
            "the capture manifest is a second name (hard link) of another file, so nothing is              written to it; copy the project folder to a new place and open the copy"
                .into(),
        ));
    }
    Ok(file)
}
pub fn read_manifest(root: &Path) -> Result<CaptureManifest, ManifestError> {
    crate::journal::read(root)
}

pub(crate) fn sha256(path: &Path) -> Result<String, ManifestError> {
    use std::io::Read;
    let mut file = File::open(path).map_err(|source| io(path, source))?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|source| io(path, source))?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(format!("{:x}", digest.finalize()))
}
pub(crate) fn io(path: &Path, source: std::io::Error) -> ManifestError {
    ManifestError::Io {
        path: path.to_path_buf(),
        source,
    }
}
