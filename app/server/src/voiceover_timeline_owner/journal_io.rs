//! Canonical, synced, no-follow storage for private voiceover take journals.
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use cut_core::{error_codes, CutError};
use record_recovery::CaptureRoot;

use super::journal::{VoiceoverTakeJournalEntry, VoiceoverTakeJournalState};

pub(super) const VOICEOVER_TAKE_JOURNAL_FILE: &str = ".voiceover-take.jsonl";
const MAX_VOICEOVER_JOURNAL_BYTES: u64 = 8 * 1024 * 1024;

/// One fixed, private journal leaf under a validated project capture directory.
/// Each append validates a cloned state before it reaches disk, writes canonical
/// JSONL, and synchronizes both the leaf and its parent directory.
#[derive(Debug)]
pub(super) struct VoiceoverTakeJournalFile {
    root: CaptureRoot,
    take_id: String,
    path: PathBuf,
    file: File,
    state: VoiceoverTakeJournalState,
    #[cfg(test)]
    fail_next_append: bool,
}

impl VoiceoverTakeJournalFile {
    pub(super) fn create_new(
        root: &CaptureRoot,
        take_id: &str,
        state: VoiceoverTakeJournalState,
    ) -> Result<Self, CutError> {
        let path = journal_path(root, take_id)?;
        reject_existing_leaf(&path)?;
        let mut file = create_new_nofollow(&path)?;
        ensure_same_leaf(&file, &path)?;
        append_canonical_entry(
            &mut file,
            &path,
            &VoiceoverTakeJournalEntry::Intent {
                intent: state.intent.clone(),
            },
        )?;
        Ok(Self {
            root: root.clone(),
            take_id: take_id.into(),
            path,
            file,
            state,
            #[cfg(test)]
            fail_next_append: false,
        })
    }

    pub(super) fn open(root: &CaptureRoot, take_id: &str) -> Result<Self, CutError> {
        let path = journal_path(root, take_id)?;
        let mut file = open_existing_nofollow(&path, true)?;
        ensure_open_regular(&file)?;
        let state = VoiceoverTakeJournalState::replay(read_exact_entries(&mut file)?)?;
        Ok(Self {
            root: root.clone(),
            take_id: take_id.into(),
            path,
            file,
            state,
            #[cfg(test)]
            fail_next_append: false,
        })
    }

    pub(super) fn state(&self) -> &VoiceoverTakeJournalState {
        &self.state
    }

    pub(super) fn append(&mut self, entry: VoiceoverTakeJournalEntry) -> Result<(), CutError> {
        let mut next = self.state.clone();
        next.apply(entry.clone())?;
        let path = journal_path(&self.root, &self.take_id)?;
        if path != self.path || !is_plain_regular_file(&path)? {
            return Err(io_error("voiceover journal leaf is no longer local", "Keep the project and recording intact, then report the take request id and failure details."));
        }
        ensure_same_leaf(&self.file, &path)?;
        #[cfg(test)]
        if std::mem::replace(&mut self.fail_next_append, false) {
            return Err(io_error("injected voiceover journal append failure", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."));
        }
        append_canonical_entry(&mut self.file, &path, &entry)?;
        self.state = next;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn fail_next_append_for_test(&mut self) {
        self.fail_next_append = true;
    }
}

fn journal_path(root: &CaptureRoot, take_id: &str) -> Result<PathBuf, CutError> {
    root.capture_file(take_id, VOICEOVER_TAKE_JOURNAL_FILE)
        .map_err(|_| io_error("derive private voiceover journal path", "Keep the project and recording intact, then report the take request id and failure details."))
}

fn reject_existing_leaf(path: &Path) -> Result<(), CutError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(io_error(
            "refusing to replace an existing voiceover journal",
         "Keep the project and recording intact, then report the take request id and failure details.")),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(io_error("inspect private voiceover journal leaf", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues.")),
    }
}

fn create_new_nofollow(path: &Path) -> Result<File, CutError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    nofollow(&mut options);
    options
        .open(path)
        .map_err(|_| io_error("create private voiceover journal", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."))
}

fn open_existing_nofollow(path: &Path, append: bool) -> Result<File, CutError> {
    if !is_plain_regular_file(path)? {
        return Err(io_error(
            "private voiceover journal is not a regular local file",
         "Keep the project and recording intact, then report the take request id and failure details."));
    }
    let mut options = OpenOptions::new();
    options.read(true).append(append);
    nofollow(&mut options);
    options
        .open(path)
        .map_err(|_| io_error("open private voiceover journal", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."))
}

#[cfg(unix)]
fn nofollow(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;

    options.custom_flags(libc::O_NOFOLLOW);
}

#[cfg(windows)]
fn nofollow(options: &mut OpenOptions) {
    use std::os::windows::fs::OpenOptionsExt;

    options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
}

#[cfg(not(any(unix, windows)))]
fn nofollow(_options: &mut OpenOptions) {}

fn ensure_same_leaf(file: &File, path: &Path) -> Result<(), CutError> {
    ensure_open_regular(file)?;
    let current = open_existing_nofollow(path, false)?;
    ensure_open_regular(&current)?;
    if same_open_file(file, &current)? {
        Ok(())
    } else {
        Err(io_error(
            "private voiceover journal was replaced while open",
         "Keep the project and recording intact, then report the take request id and failure details."))
    }
}

fn ensure_open_regular(file: &File) -> Result<(), CutError> {
    let metadata = file
        .metadata()
        .map_err(|_| io_error("inspect private voiceover journal", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."))?;
    // A second name (hard link) of another file is never appended to.
    let single = record_recovery::has_single_name(file).unwrap_or(false);
    if metadata.file_type().is_file() && !is_reparse(&metadata) && single {
        Ok(())
    } else {
        Err(io_error(
            "private voiceover journal is not a local file with one name",
         "Keep the project and recording intact, then report the take request id and failure details."))
    }
}

#[cfg(unix)]
fn same_open_file(left: &File, right: &File) -> Result<bool, CutError> {
    use std::os::unix::fs::MetadataExt;

    let left = left
        .metadata()
        .map_err(|_| io_error("inspect private voiceover journal", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."))?;
    let right = right
        .metadata()
        .map_err(|_| io_error("inspect private voiceover journal", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."))?;
    Ok(left.dev() == right.dev() && left.ino() == right.ino())
}

#[cfg(windows)]
fn same_open_file(left: &File, right: &File) -> Result<bool, CutError> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
    };

    fn identity(file: &File) -> Result<(u32, u32, u32), CutError> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle is live for this call and `info` is writable.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut info) } == 0 {
            return Err(io_error("inspect private voiceover journal", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."));
        }
        Ok((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }

    Ok(identity(left)? == identity(right)?)
}

#[cfg(not(any(unix, windows)))]
fn same_open_file(_left: &File, _right: &File) -> Result<bool, CutError> {
    Err(io_error(
        "private voiceover journal identity is unsupported",
     "Keep the project and recording intact, then report the take request id and failure details."))
}

fn read_exact_entries(file: &mut File) -> Result<Vec<VoiceoverTakeJournalEntry>, CutError> {
    file.seek(SeekFrom::Start(0))
        .map_err(|_| io_error("read private voiceover journal", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."))?;
    if file
        .metadata()
        .map_err(|_| io_error("inspect private voiceover journal", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."))?
        .len()
        > MAX_VOICEOVER_JOURNAL_BYTES
    {
        return Err(io_error("private voiceover journal exceeds its byte limit", "Keep the project and recording intact, then report the take request id and failure details."));
    }
    let mut bytes = Vec::new();
    file.take(MAX_VOICEOVER_JOURNAL_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| io_error("read private voiceover journal", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."))?;
    if bytes.len() as u64 > MAX_VOICEOVER_JOURNAL_BYTES {
        return Err(io_error("private voiceover journal exceeds its byte limit", "Keep the project and recording intact, then report the take request id and failure details."));
    }
    if !bytes.ends_with(b"\n") {
        return Err(io_error("private voiceover journal has a torn final entry", "Keep the project and recording intact, then report the take request id and failure details."));
    }
    bytes[..bytes.len().saturating_sub(1)]
        .split(|byte| *byte == b'\n')
        .enumerate()
        .map(|(index, line)| {
            if line.is_empty() {
                return Err(io_error(
                    "private voiceover journal contains an empty entry",
                 "Keep the project and recording intact, then report the take request id and failure details."));
            }
            let entry = serde_json::from_slice(line)
                .map_err(|_| io_error("private voiceover journal entry is malformed", "Keep the project and recording intact, then report the take request id and failure details."))?;
            let canonical = serde_json::to_vec(&entry)
                .map_err(|_| io_error("canonicalize private voiceover journal entry", "Keep the project and recording intact, then report the take request id and failure details."))?;
            (canonical == line).then_some(entry).ok_or_else(|| {
                io_error(format!(
                    "private voiceover journal entry {} is not canonical",
                    index + 1
                ), "Keep the project and recording intact, then report the take request id and failure details.")
            })
        })
        .collect()
}

fn append_canonical_entry(
    file: &mut File,
    path: &Path,
    entry: &VoiceoverTakeJournalEntry,
) -> Result<(), CutError> {
    let bytes = serde_json::to_vec(entry)
        .map_err(|_| io_error("serialize private voiceover journal entry", "Keep the project and recording intact, then report the take request id and failure details."))?;
    let current_len = file
        .metadata()
        .map_err(|_| io_error("inspect private voiceover journal", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."))?
        .len();
    if current_len
        .saturating_add(bytes.len() as u64)
        .saturating_add(1)
        > MAX_VOICEOVER_JOURNAL_BYTES
    {
        return Err(io_error("private voiceover journal exceeds its byte limit", "Keep the project and recording intact, then report the take request id and failure details."));
    }
    file.write_all(&bytes)
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.flush())
        .and_then(|()| file.sync_all())
        .map_err(|_| io_error("sync private voiceover journal entry", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."))?;
    sync_parent(path)
}

#[cfg(test)]
#[path = "journal_io_link_tests.rs"]
mod link_tests;

#[cfg(test)]
mod size_limit_tests {
    use super::*;

    #[test]
    fn oversized_voiceover_journal_is_rejected_before_replay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(VOICEOVER_TAKE_JOURNAL_FILE);
        let mut file = File::create(&path).unwrap();
        file.set_len(MAX_VOICEOVER_JOURNAL_BYTES + 1).unwrap();
        assert!(read_exact_entries(&mut file).is_err());
    }
}

#[cfg(unix)]
fn sync_parent(path: &Path) -> Result<(), CutError> {
    File::open(path.parent().unwrap_or(Path::new(".")))
        .and_then(|directory| directory.sync_all())
        .map_err(|_| io_error("sync private voiceover journal directory", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."))
}
#[cfg(not(unix))]
fn sync_parent(_path: &Path) -> Result<(), CutError> {
    Ok(())
}

fn is_plain_regular_file(path: &Path) -> Result<bool, CutError> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|_| io_error("inspect private voiceover journal leaf", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."))?;
    Ok(metadata.file_type().is_file()
        && !metadata.file_type().is_symlink()
        && !is_reparse(&metadata))
}

/// Only a name-surrogate reparse point (symbolic link, junction) names another
/// entry. Cloud placeholders, compressed and deduplicated files are the file
/// itself, so they are not refused here (the shared project-file rule).
fn is_reparse(metadata: &fs::Metadata) -> bool {
    cut_core::reparse::names_another_entry(metadata)
}
fn io_error(detail: impl Into<String>, action: &str) -> CutError {
    let detail = detail.into();
    tracing::warn!(detail = %detail, "voiceover recovery detail");
    CutError::new(
        error_codes::IO,
        "The saved recording information could not be read or saved",
        "Cut could not read or save the recording information",
    )
    .with_suggested_action(action)
}
#[cfg(test)]
mod refusal_word_tests;
