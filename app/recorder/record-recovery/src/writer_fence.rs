//! One write lock per recording FOLDER, and the process-wide fence for the
//! live take-back writer of that folder's journal.
//!
//! Every write to a journal in this process (an owner append with its rollback,
//! the torn-tail replacement, the take-back helper's append with its rollback)
//! runs inside ONE [`WriteSection`]: the section is taken, the fence is checked
//! again INSIDE it, the journal at the path is checked to be the writer's own
//! file, and the section is held until the write, its sync, any rollback and
//! any replacement are finished.
//!
//! The registry is keyed by the identity of the recording FOLDER (the journal's
//! parent directory; its file name is fixed), never by the journal file: the
//! torn-tail repair replaces the journal by rename, which gives it a new file
//! identity, and a key on the old file would no longer cover the journal at
//! the path. A slot keeps a handle of its folder open for as long as the slot
//! lives (and a section or a fence keeps the slot alive). An open handle
//! keeps the inode (Unix) or the NTFS file record (Windows) allocated even if
//! the folder is removed meanwhile, so no other folder can be given the same
//! identity while a section or a fence exists.
//!
//! Inside the section a writer re-reads the identity of the journal now at
//! the path and compares it with its own handle. A journal that was replaced
//! (or removed) is refused and nothing is written: an owner append refuses
//! with a fixed reason, a take-back helper behaves like a cancelled take-back
//! (the part stays unpublished, the owner stays write-blocked).
//!
//! The bounded take-back (`ManifestOwner::withdraw_resume_within`) appends on
//! a helper thread and stops WAITING for it after a deadline, but a thread
//! blocked inside an operating-system write cannot be cancelled. While that
//! helper lives it is the only writer the journal may have: it registers a
//! [`WriterFence`] on the folder, `ManifestOwner::open`, every append and the
//! torn-tail repair refuse that folder, and the entry disappears when the
//! helper returns (its rollback included).
//!
//! When the folder or the journal cannot be identified the journal is refused
//! (fail closed).

use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use crate::contract::ManifestError;
use crate::manifest::MANIFEST_FILE;

/// The fixed reason shown when the folder's journal has a live take-back writer.
pub(crate) const WRITER_LIVE_REASON: &str =
    "The recording is still finishing an earlier step. Try again in a moment.";

/// The fixed reason shown when the folder's or journal's identity cannot be read.
pub(crate) const UNIDENTIFIED_REASON: &str =
    "The recording could not be checked for another running step. Try again in a moment.";

/// The fixed reason shown when the journal at the path is no longer the file
/// the writer holds (it was replaced or removed meanwhile).
pub(crate) const REPLACED_REASON: &str =
    "The recording's journal was replaced while it was being written. Nothing was written.";

type FolderId = (u64, u64);

#[derive(Default)]
struct SlotState {
    /// A take-back writer is registered on this folder.
    fenced: bool,
    /// A write section is open.
    writing: bool,
}

struct Slot {
    state: Mutex<SlotState>,
    released: Condvar,
    /// The folder, held open for the life of the slot (see the module text).
    _folder: File,
}

impl Slot {
    fn lock(&self) -> MutexGuard<'_, SlotState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

static REGISTRY: Mutex<BTreeMap<FolderId, Arc<Slot>>> = Mutex::new(BTreeMap::new());

fn registry() -> MutexGuard<'static, BTreeMap<FolderId, Arc<Slot>>> {
    REGISTRY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn unidentified() -> ManifestError {
    ManifestError::Invalid(UNIDENTIFIED_REASON.into())
}

fn writer_live() -> ManifestError {
    ManifestError::Invalid(WRITER_LIVE_REASON.into())
}

fn replaced() -> ManifestError {
    ManifestError::Invalid(REPLACED_REASON.into())
}

/// An open recording folder and its identity.
struct Folder {
    id: FolderId,
    handle: File,
}

/// Identify the folder `dir` from an open handle. `None` when it does not
/// exist; any other failure is refused (fail closed).
fn identify_folder(dir: &Path) -> Result<Option<Folder>, ManifestError> {
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    match crate::single_name::open_directory(dir) {
        Ok(handle) => {
            let id = crate::single_name::file_identity(&handle).map_err(|_| unidentified())?;
            Ok(Some(Folder { id, handle }))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(unidentified()),
    }
}

/// The identity of the folder `dir` (test support).
#[cfg(test)]
pub(crate) fn folder_identity(dir: &Path) -> Result<Option<(u64, u64)>, ManifestError> {
    Ok(identify_folder(dir)?.map(|folder| folder.id))
}

fn slot_for(folder: Folder) -> (FolderId, Arc<Slot>) {
    let Folder { id, handle } = folder;
    let slot = Arc::clone(registry().entry(id).or_insert_with(|| {
        Arc::new(Slot {
            state: Mutex::new(SlotState::default()),
            released: Condvar::new(),
            _folder: handle,
        })
    }));
    (id, slot)
}

/// Forget an idle slot nobody else holds, so the registry stays small.
fn prune(id: FolderId, slot: &Arc<Slot>) {
    let mut map = registry();
    let idle = {
        let state = slot.lock();
        !state.fenced && !state.writing
    };
    // The registry and the caller are the only holders.
    if idle && Arc::strong_count(slot) == 2 {
        map.remove(&id);
    }
}

/// Check, with the section or fence held, that the journal now at `path` is
/// the very file behind `journal`. A replaced or removed journal is refused.
fn verify_journal(path: &Path, journal: &File) -> Result<(), ManifestError> {
    let own = crate::single_name::file_identity(journal).map_err(|_| unidentified())?;
    let now = crate::single_name::open_regular_nofollow(path)
        .and_then(|file| crate::single_name::file_identity(&file))
        .map_err(|_| replaced())?;
    if now == own {
        Ok(())
    } else {
        Err(replaced())
    }
}

/// The open write section of one recording folder; released on drop. Its
/// holder is the only writer of that folder's journal in this process until it
/// is dropped.
pub(crate) struct WriteSection {
    id: FolderId,
    slot: Arc<Slot>,
}

impl WriteSection {
    /// Wait for the folder's write lock, then INSIDE it check the fence and
    /// that the journal at `root` is the file behind `journal`. A folder that
    /// has a live take-back writer, or a journal that was replaced, is refused.
    pub(crate) fn enter(root: &Path, journal: &File) -> Result<Self, ManifestError> {
        let folder = identify_folder(root)?.ok_or_else(replaced)?;
        let (id, slot) = slot_for(folder);
        let section = Self::acquire(id, slot);
        if section.slot.lock().fenced {
            // Dropping the section releases the lock again.
            return Err(writer_live());
        }
        verify_journal(&root.join(MANIFEST_FILE), journal)?;
        Ok(section)
    }

    fn acquire(id: FolderId, slot: Arc<Slot>) -> Self {
        {
            let mut state = slot.lock();
            while state.writing {
                state = slot
                    .released
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            state.writing = true;
        }
        Self { id, slot }
    }
}

impl Drop for WriteSection {
    fn drop(&mut self) {
        self.slot.lock().writing = false;
        self.slot.released.notify_all();
        prune(self.id, &self.slot);
    }
}

/// Holds the fence for one folder; the entry is removed on drop.
pub(crate) struct WriterFence {
    id: FolderId,
    slot: Arc<Slot>,
    journal_path: PathBuf,
}

impl WriterFence {
    /// Claim the folder `root` for one live writer holding `journal`; refused
    /// while another holds it, or when `journal` is no longer the file at the
    /// path. Registering never waits for a writer that is inside its section:
    /// that writer finishes first, and the fence holder then takes its own
    /// section.
    pub(crate) fn enter(root: &Path, journal: &File) -> Result<Self, ManifestError> {
        let folder = identify_folder(root)?.ok_or_else(replaced)?;
        let journal_path = root.join(MANIFEST_FILE);
        verify_journal(&journal_path, journal)?;
        let (id, slot) = slot_for(folder);
        {
            let mut state = slot.lock();
            if state.fenced {
                drop(state);
                prune(id, &slot);
                return Err(writer_live());
            }
            state.fenced = true;
        }
        Ok(Self {
            id,
            slot,
            journal_path,
        })
    }

    /// The fence holder's own write section: waits for any writer that is
    /// inside its section and passes the fence check, because it IS the fence.
    /// Inside it the journal at the path must still be the holder's file: when
    /// it was replaced meanwhile (the torn-tail repair) nothing may be written.
    pub(crate) fn section(&self, journal: &File) -> Result<WriteSection, ManifestError> {
        let section = WriteSection::acquire(self.id, Arc::clone(&self.slot));
        verify_journal(&self.journal_path, journal)?;
        Ok(section)
    }
}

impl Drop for WriterFence {
    fn drop(&mut self) {
        self.slot.lock().fenced = false;
        self.slot.released.notify_all();
        prune(self.id, &self.slot);
    }
}

fn is_fenced(id: FolderId) -> bool {
    registry().get(&id).is_some_and(|slot| slot.lock().fenced)
}

/// A journal leaf that exists but is a link or cannot be opened as a regular
/// file is not identified: refused. A missing leaf passes.
fn check_leaf(journal: &Path) -> Result<(), ManifestError> {
    match crate::single_name::open_regular_nofollow(journal) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(unidentified()),
    }
}

/// Refuse the journal at `journal` when its FOLDER has a live take-back writer
/// or the folder or the journal leaf cannot be identified. A folder that does
/// not exist passes (nothing to write).
pub(crate) fn ensure_free(journal: &Path) -> Result<(), ManifestError> {
    check_leaf(journal)?;
    match identify_folder(journal.parent().unwrap_or_else(|| Path::new(".")))? {
        Some(folder) if is_fenced(folder.id) => Err(writer_live()),
        _ => Ok(()),
    }
}

/// True while a take-back writer for the journal in `root` is live: the
/// folder must not be deleted or replaced yet. The answer follows the FOLDER,
/// so it stays true for the whole life of the helper even when the journal
/// was replaced meanwhile. A folder or journal that cannot be identified
/// counts as live (fail closed); a folder that does not exist does not.
pub fn take_back_writer_live(root: &Path) -> bool {
    if check_leaf(&root.join(MANIFEST_FILE)).is_err() {
        return true;
    }
    match identify_folder(root) {
        Ok(Some(folder)) => is_fenced(folder.id),
        Ok(None) => false,
        Err(_) => true,
    }
}

/// Test hooks: each runs once on the CURRENT thread when that thread reaches
/// the named point of a journal write, so a test can hold one writer there.
#[cfg(test)]
pub(crate) mod hooks {
    use std::cell::RefCell;

    type Hook = Box<dyn FnOnce()>;

    thread_local! {
        static AFTER_CHECK: RefCell<Option<Hook>> = const { RefCell::new(None) };
        static IN_WRITE: RefCell<Option<Hook>> = const { RefCell::new(None) };
        static BEFORE_RESTORE: RefCell<Option<Hook>> = const { RefCell::new(None) };
        static BEFORE_REPLACE: RefCell<Option<Hook>> = const { RefCell::new(None) };
        static IN_REPLACE: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    fn run(slot: &'static std::thread::LocalKey<RefCell<Option<Hook>>>) {
        if let Some(hook) = slot.with(|cell| cell.borrow_mut().take()) {
            hook();
        }
    }

    /// After an owner append passed its first fence check.
    pub(crate) fn set_after_check(hook: impl FnOnce() + 'static) {
        AFTER_CHECK.with(|cell| *cell.borrow_mut() = Some(Box::new(hook)));
    }
    pub(crate) fn after_check() {
        run(&AFTER_CHECK);
    }
    /// Inside `append_bytes_checked`, after `old_len` was read, before the write.
    pub(crate) fn set_in_write(hook: impl FnOnce() + 'static) {
        IN_WRITE.with(|cell| *cell.borrow_mut() = Some(Box::new(hook)));
    }
    pub(crate) fn in_write() {
        run(&IN_WRITE);
    }
    /// Inside `append_bytes_checked`, a failed write, before it restores `old_len`.
    pub(crate) fn set_before_restore(hook: impl FnOnce() + 'static) {
        BEFORE_RESTORE.with(|cell| *cell.borrow_mut() = Some(Box::new(hook)));
    }
    pub(crate) fn before_restore() {
        run(&BEFORE_RESTORE);
    }
    /// In `repair_torn`, after its fence check, before the replacement.
    pub(crate) fn set_before_replace(hook: impl FnOnce() + 'static) {
        BEFORE_REPLACE.with(|cell| *cell.borrow_mut() = Some(Box::new(hook)));
    }
    pub(crate) fn before_replace() {
        run(&BEFORE_REPLACE);
    }

    /// In `repair_torn`, inside the write lock, before the replacement.
    pub(crate) fn set_in_replace(hook: impl FnOnce() + 'static) {
        IN_REPLACE.with(|cell| *cell.borrow_mut() = Some(Box::new(hook)));
    }
    pub(crate) fn in_replace() {
        run(&IN_REPLACE);
    }
}
