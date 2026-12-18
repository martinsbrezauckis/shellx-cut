//! Read project files and disposable caches without following project-supplied
//! links.

use super::BoundedCacheRead;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::path::Path;

/// A regular file that does not name another entry. On Windows a reparse
/// point that is not a name surrogate (for example a cloud-file placeholder)
/// is the file itself; the link count is checked on the opened handle there.
fn plain_file(metadata: &Metadata, allow_hard_links: bool) -> bool {
    let plain = metadata.is_file() && !crate::reparse::names_another_entry(metadata);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        plain && (allow_hard_links || metadata.nlink() == 1)
    }
    #[cfg(not(unix))]
    {
        let _ = allow_hard_links;
        plain
    }
}

fn admitted_handle(
    file: &File,
    before: &Metadata,
    opened: &Metadata,
    allow_hard_links: bool,
) -> io::Result<bool> {
    if !plain_file(opened, allow_hard_links) {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = file;
        Ok(before.dev() == opened.dev() && before.ino() == opened.ino())
    }
    #[cfg(windows)]
    {
        // The handle came from `open_windows`, which already refused a
        // name-surrogate reparse point and confirmed the file identity. A
        // tag that cannot be read refuses the file.
        let _ = before;
        let admitted_link_count = allow_hard_links || crate::reparse::handle_identity(file)?.2 == 1;
        let not_surrogate = !crate::reparse::handle_reparse_tag(file)?
            .is_some_and(crate::reparse::is_name_surrogate_tag);
        Ok(admitted_link_count && not_surrogate)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, before);
        Ok(false)
    }
}

/// Whether a project path is absent, an ordinary single-link file, or anything
/// else (a link, a Windows reparse point, a file shared with another path, a
/// directory, a pipe or a device).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlainFileState {
    /// Nothing exists at the path.
    Missing,
    /// An ordinary file with exactly one name, opened without following a link.
    Plain,
    /// Something exists at the path but it is not an ordinary single-link file.
    NotPlain,
}

/// Open `path` only if it is an ordinary single-link file, without following
/// a link at the final component, and confirm the opened handle is that file.
enum OpenFailure {
    State(PlainFileState),
    Io(io::Error),
}

#[cfg(windows)]
thread_local! {
    static SCOPED_RETRY_BUDGET: std::cell::Cell<Option<std::time::Duration>> = const { std::cell::Cell::new(None) };
}

/// Limit retry sleeps across a synchronous operation that opens many files.
/// Nested operations share the existing budget.
pub fn with_plain_file_retry_budget<T>(
    budget: std::time::Duration,
    operation: impl FnOnce() -> T,
) -> T {
    #[cfg(windows)]
    {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                SCOPED_RETRY_BUDGET.with(|slot| slot.set(None));
            }
        }
        if SCOPED_RETRY_BUDGET.with(|slot| slot.get().is_some()) {
            return operation();
        }
        SCOPED_RETRY_BUDGET.with(|slot| slot.set(Some(budget)));
        let _reset = Reset;
        operation()
    }
    #[cfg(not(windows))]
    {
        let _ = budget;
        operation()
    }
}

#[cfg(windows)]
fn charge_scoped_retry(delay: std::time::Duration) -> bool {
    SCOPED_RETRY_BUDGET.with(|slot| match slot.get() {
        Some(left) if left < delay => false,
        Some(left) => {
            slot.set(Some(left - delay));
            true
        }
        None => true,
    })
}

fn open_plain(path: &Path) -> Result<(File, Metadata), OpenFailure> {
    open_plain_with_budget(path, &mut std::time::Duration::from_millis(175), false)
}

#[cfg(any(windows, test))]
fn retry_open<T>(
    budget: &mut std::time::Duration,
    mut open: impl FnMut() -> Result<T, OpenFailure>,
) -> Result<T, OpenFailure> {
    for delay in [25, 50, 100].map(std::time::Duration::from_millis) {
        match open() {
            Err(OpenFailure::Io(error))
                if matches!(error.raw_os_error(), Some(32 | 33)) && delay <= *budget =>
            {
                #[cfg(windows)]
                if !charge_scoped_retry(delay) {
                    return Err(OpenFailure::Io(error));
                }
                *budget -= delay;
                std::thread::sleep(delay);
            }
            result => return result,
        }
    }
    open()
}

fn open_plain_with_budget(
    path: &Path,
    budget: &mut std::time::Duration,
    allow_hard_links: bool,
) -> Result<(File, Metadata), OpenFailure> {
    // Windows can report a sharing violation even while inspecting the name,
    // before a file handle is opened. Charge both steps to the same budget.
    #[cfg(windows)]
    let before_result = retry_open(budget, || {
        std::fs::symlink_metadata(path).map_err(OpenFailure::Io)
    });
    #[cfg(not(windows))]
    let before_result = std::fs::symlink_metadata(path).map_err(OpenFailure::Io);
    let before = match before_result {
        Ok(metadata) => metadata,
        Err(OpenFailure::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(OpenFailure::State(PlainFileState::Missing))
        }
        Err(error) => return Err(error),
    };
    open_checked(path, &before, budget, allow_hard_links)
}

fn open_checked(
    path: &Path,
    before: &Metadata,
    budget: &mut std::time::Duration,
    allow_hard_links: bool,
) -> Result<(File, Metadata), OpenFailure> {
    if !plain_file(before, allow_hard_links) {
        return Err(OpenFailure::State(PlainFileState::NotPlain));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(target_os = "linux")]
        const O_NOFOLLOW: i32 = 0o400000;
        #[cfg(target_os = "macos")]
        const O_NOFOLLOW: i32 = 0x100;
        options.custom_flags(O_NOFOLLOW);
    }
    #[cfg(windows)]
    let file = open_windows(path, &mut options, budget)?;
    #[cfg(not(windows))]
    let file = {
        let _ = budget;
        options.open(path).map_err(OpenFailure::Io)?
    };
    let metadata = file.metadata().map_err(OpenFailure::Io)?;
    if !admitted_handle(&file, before, &metadata, allow_hard_links).map_err(OpenFailure::Io)? {
        return Err(OpenFailure::State(PlainFileState::NotPlain));
    }
    Ok((file, metadata))
}

/// Open the entry itself first (`FILE_FLAG_OPEN_REPARSE_POINT`) and read its
/// reparse tag. A name surrogate (symbolic link, junction) or an unreadable
/// tag is refused. A file without a reparse point is used as opened. A file
/// with another kind of reparse point (cloud placeholder, compression) is
/// opened again normally so its owner can supply the content, and must be the
/// same file (volume and file index) as the entry inspected first.
#[cfg(windows)]
fn open_windows(
    path: &Path,
    options: &mut OpenOptions,
    budget: &mut std::time::Duration,
) -> Result<File, OpenFailure> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    let entry = retry_open(budget, || {
        options
            .clone()
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(OpenFailure::Io)
    })?;
    match crate::reparse::handle_reparse_tag(&entry) {
        Err(error) => Err(OpenFailure::Io(error)),
        Ok(None) => Ok(entry),
        Ok(Some(tag)) if crate::reparse::is_name_surrogate_tag(tag) => {
            Err(OpenFailure::State(PlainFileState::NotPlain))
        }
        Ok(Some(_)) => {
            let content = retry_open(budget, || options.open(path).map_err(OpenFailure::Io))?;
            let first = crate::reparse::handle_identity(&entry).map_err(OpenFailure::Io)?;
            let second = crate::reparse::handle_identity(&content).map_err(OpenFailure::Io)?;
            match (first, second) {
                ((volume, index, _), (volume2, index2, _))
                    if volume == volume2 && index == index2 =>
                {
                    Ok(content)
                }
                _ => Err(OpenFailure::State(PlainFileState::NotPlain)),
            }
        }
    }
}

/// Open a project file for streaming only when it is an ordinary single-link
/// file, without following a link at its name. Large inputs (a partial audio
/// file) use this where [`read_bounded_cache`] would hold everything in memory.
pub fn open_plain_file(path: &Path) -> Result<File, PlainFileState> {
    public_file_result(open_plain(path))
}

/// Open an ordinary media file without following its final entry. A Library
/// source may have multiple names. Callers must verify its full fingerprint
/// before linking or copying it as project-derived media.
pub fn open_library_media(path: &Path) -> Result<File, PlainFileState> {
    public_file_result(open_plain_with_budget(
        path,
        &mut std::time::Duration::from_millis(175),
        true,
    ))
}

fn public_file_result(
    result: Result<(File, Metadata), OpenFailure>,
) -> Result<File, PlainFileState> {
    result
        .map(|(file, _)| file)
        .map_err(|failure| match failure {
            OpenFailure::State(state) => state,
            OpenFailure::Io(_) => PlainFileState::NotPlain,
        })
}

/// Classify a project path with the same rules [`read_bounded_cache`] uses.
/// The caller must already have admitted the parent directory chain.
pub fn plain_file_state(path: &Path) -> PlainFileState {
    plain_file_state_with_budget(path, &mut std::time::Duration::from_millis(175))
}

/// Classify a file while preserving I/O failures for callers that may remove it.
pub fn plain_file_state_detailed(path: &Path) -> io::Result<PlainFileState> {
    match open_plain(path) {
        Ok(_) => Ok(PlainFileState::Plain),
        Err(OpenFailure::State(state)) => Ok(state),
        Err(OpenFailure::Io(error)) => Err(error),
    }
}

/// Classify a file while charging retry sleeps to a shared operation budget.
pub fn plain_file_state_with_budget(
    path: &Path,
    budget: &mut std::time::Duration,
) -> PlainFileState {
    match open_plain_with_budget(path, budget, false) {
        Ok(_) => PlainFileState::Plain,
        Err(OpenFailure::State(state)) => state,
        Err(OpenFailure::Io(_)) => PlainFileState::NotPlain,
    }
}

/// Read a project file only when it is an ordinary single-link file, without
/// following project-supplied links, and stop at `limit` bytes.
///
/// Project-generated parent directories are admitted by ProjectStore::open,
/// the snapshot reader, or the calling verb. The selected project root may
/// intentionally be a symlink; its leaves may not alias unrelated files.
/// Rejected caches are unavailable so the caller keeps its ordinary journal
/// replay fallback.
pub fn read_bounded_cache(path: &Path, limit: u64) -> BoundedCacheRead {
    read_bounded_cache_detailed(path, limit).unwrap_or(BoundedCacheRead::Unavailable)
}

/// Read a file while charging retry sleeps to a shared operation budget.
pub fn read_bounded_cache_with_budget(
    path: &Path,
    limit: u64,
    budget: &mut std::time::Duration,
) -> BoundedCacheRead {
    read_bounded_cache_detailed_with_budget(path, limit, budget)
        .unwrap_or(BoundedCacheRead::Unavailable)
}

/// As `read_bounded_cache`, but retains I/O errors so callers preserving
/// irreplaceable data can distinguish a busy file from a rejected entry.
pub fn read_bounded_cache_detailed(path: &Path, limit: u64) -> io::Result<BoundedCacheRead> {
    read_bounded_cache_detailed_with_budget(path, limit, &mut std::time::Duration::from_millis(175))
}

fn read_bounded_cache_detailed_with_budget(
    path: &Path,
    limit: u64,
    budget: &mut std::time::Duration,
) -> io::Result<BoundedCacheRead> {
    let (file, metadata) = match open_plain_with_budget(path, budget, false) {
        Ok(opened) => opened,
        Err(OpenFailure::State(_)) => return Ok(BoundedCacheRead::Unavailable),
        Err(OpenFailure::Io(error)) => return Err(error),
    };
    Ok(match read_with_limit(file, &metadata, limit)? {
        Some(bytes) => BoundedCacheRead::Bytes(bytes),
        None => BoundedCacheRead::Oversized,
    })
}

/// Read a visual index or evidence receipt after the caller admits its parents.
/// Unlike [`read_bounded_cache`], this allows hard links, does not retry busy
/// files and preserves I/O errors, including a missing path.
pub fn read_bounded_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let before = std::fs::symlink_metadata(path)?;
    let mut budget = std::time::Duration::ZERO;
    let (file, metadata) =
        open_checked(path, &before, &mut budget, true).map_err(|error| match error {
            OpenFailure::State(_) => {
                io::Error::new(io::ErrorKind::InvalidData, "not a regular file")
            }
            OpenFailure::Io(error) => error,
        })?;
    read_with_limit(file, &metadata, limit)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "file exceeds byte limit"))
}

/// Return None for oversized files, including those that grow during the read.
fn read_with_limit(file: File, metadata: &Metadata, limit: u64) -> io::Result<Option<Vec<u8>>> {
    if metadata.len() > limit {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= limit).then_some(bytes))
}

/// Retry short Windows sharing and access conflicts without changing admission rules.
pub fn read_bounded_cache_retry(path: &Path, limit: u64) -> io::Result<BoundedCacheRead> {
    read_bounded_cache_retry_with_budget(path, limit, &mut std::time::Duration::from_millis(775))
}

/// Use the longer retry schedule, sharing its sleep budget across an operation.
pub fn read_bounded_cache_retry_with_budget(
    path: &Path,
    limit: u64,
    budget: &mut std::time::Duration,
) -> io::Result<BoundedCacheRead> {
    #[cfg(windows)]
    let delays = [25, 50, 100, 200, 400];
    #[cfg(not(windows))]
    let delays: [u64; 0] = [];
    let mut delays = delays.into_iter();
    loop {
        let mut no_inner_retries = std::time::Duration::ZERO;
        match read_bounded_cache_detailed_with_budget(path, limit, &mut no_inner_retries) {
            Err(error) if matches!(error.raw_os_error(), Some(5 | 32 | 33)) => {
                match delays.next() {
                    Some(delay) if std::time::Duration::from_millis(delay) <= *budget => {
                        let delay = std::time::Duration::from_millis(delay);
                        #[cfg(windows)]
                        if !charge_scoped_retry(delay) {
                            return Err(error);
                        }
                        *budget -= delay;
                        std::thread::sleep(delay);
                    }
                    _ => return Err(error),
                }
            }
            result => return result,
        }
    }
}

static REPLACE_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Write `bytes` to a new private file beside `path`, then rename it onto
/// `path`. A link or shared (hard-linked) file already at `path` is replaced
/// as a name; its target is never opened or written. The caller must already
/// have admitted the parent directory chain.
pub fn replace_project_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("project-file");
    let sequence = REPLACE_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temporary = parent.join(format!(".{name}.{}.{sequence}.tmp", std::process::id()));
    // create_new never follows or reuses an existing entry at the temporary name.
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        });
    if let Err(error) = written {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    if let Err(first) = std::fs::rename(&temporary, path) {
        // A platform that refuses to rename over an existing name: remove only
        // a file or link entry (never its target), then retry once.
        let replaceable = std::fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.is_file() || metadata.file_type().is_symlink());
        let retried = if replaceable {
            std::fs::remove_file(path).and_then(|()| std::fs::rename(&temporary, path))
        } else {
            Err(first)
        };
        if let Err(error) = retried {
            let _ = std::fs::remove_file(&temporary);
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(test)]
mod retry_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn sharing_failure_retries_once_and_returns_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("item");
        std::fs::write(&path, b"contents").unwrap();
        let mut attempts = 0;
        let mut budget = Duration::from_millis(175);
        let mut file = retry_open(&mut budget, || {
            attempts += 1;
            if attempts == 1 {
                Err(OpenFailure::Io(io::Error::from_raw_os_error(32)))
            } else {
                File::open(&path).map_err(OpenFailure::Io)
            }
        })
        .unwrap_or_else(|_| panic!("open failed"));
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"contents");
        assert_eq!(attempts, 2);
        assert_eq!(budget, Duration::from_millis(150));
    }

    #[test]
    fn persistent_sharing_waits_175ms_but_denial_and_missing_do_not() {
        let start = Instant::now();
        let mut attempts = 0;
        let mut budget = Duration::from_millis(175);
        let result: Result<(), _> = retry_open(&mut budget, || {
            attempts += 1;
            Err(OpenFailure::Io(io::Error::from_raw_os_error(32)))
        });
        assert!(matches!(result, Err(OpenFailure::Io(ref e)) if e.raw_os_error() == Some(32)));
        assert_eq!(attempts, 4);
        assert!(start.elapsed() >= Duration::from_millis(175));
        assert_eq!(budget, Duration::ZERO);

        let start = Instant::now();
        let mut attempts = 0;
        let result: Result<(), _> = retry_open(&mut Duration::from_millis(175), || {
            attempts += 1;
            Err(OpenFailure::Io(io::Error::from_raw_os_error(5)))
        });
        assert!(matches!(result, Err(OpenFailure::Io(ref e)) if e.raw_os_error() == Some(5)));
        assert_eq!(attempts, 1);
        assert!(start.elapsed() < Duration::from_millis(150));
        let dir = tempfile::tempdir().unwrap();
        let start = Instant::now();
        assert!(matches!(
            read_bounded_cache(&dir.path().join("missing"), 10),
            BoundedCacheRead::Unavailable
        ));
        assert!(start.elapsed() < Duration::from_millis(150));
    }

    #[test]
    fn repeated_busy_files_share_the_same_sleep_budget() {
        let mut budget = Duration::from_millis(50);
        let mut attempts = 0;
        for _ in 0..3 {
            let result: Result<(), _> = retry_open(&mut budget, || {
                attempts += 1;
                Err(OpenFailure::Io(io::Error::from_raw_os_error(33)))
            });
            assert!(matches!(result, Err(OpenFailure::Io(_))));
        }
        assert_eq!(budget, Duration::ZERO);
        assert_eq!(attempts, 5);
    }

    #[cfg(windows)]
    #[test]
    fn nested_scans_share_the_outer_retry_budget() {
        let mut attempts = 0;
        with_plain_file_retry_budget(Duration::from_millis(25), || {
            for _ in 0..2 {
                with_plain_file_retry_budget(Duration::from_secs(10), || {
                    let result: Result<(), _> = retry_open(&mut Duration::from_millis(175), || {
                        attempts += 1;
                        Err(OpenFailure::Io(io::Error::from_raw_os_error(32)))
                    });
                    assert!(matches!(result, Err(OpenFailure::Io(_))));
                });
            }
        });
        assert_eq!(attempts, 3);
    }
}
