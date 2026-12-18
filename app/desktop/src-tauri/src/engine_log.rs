//! Shared destination for the bundled engine's stderr and updater diagnostics.
pub(crate) mod legacy;
use std::ffi::OsStr;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const LOG_NAME: &str = "shellx-cut-engine.log";
const ENGINE_LOG_MAX_BYTES: u64 = 4 * 1024 * 1024;
const STARTUP_SCAN_BYTES: u64 = 64 * 1024;

fn default_folder() -> Option<PathBuf> {
    #[cfg(windows)]
    let folder = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("ShellX Cut");
    #[cfg(target_os = "macos")]
    let folder = PathBuf::from(std::env::var_os("HOME")?).join("Library/Logs/ShellX Cut");
    #[cfg(not(any(windows, target_os = "macos")))]
    let folder = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))?
        .join("shellx-cut");
    folder.is_absolute().then_some(folder)
}

pub(super) fn desktop_engine_log_path() -> Option<PathBuf> {
    engine_log_path(
        std::env::var_os("SHELLX_CUT_HOME").as_deref(),
        default_folder(),
    )
}

#[cfg(windows)]
fn is_reparse_point(meta: &Metadata) -> bool {
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

pub(super) fn engine_log_path(
    cut_home: Option<&OsStr>,
    default: Option<PathBuf>,
) -> Option<PathBuf> {
    // An explicit attempt home must already exist. Never fall back to the
    // interactive user's log or change permissions on a caller's directory.
    if let Some(home) = cut_home.filter(|home| !home.is_empty()) {
        let root = Path::new(home);
        private_folder(root).ok()?;
        return Some(root.join(LOG_NAME));
    }
    let folder = default?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.recursive(true).create(&folder).ok()?;
    private_folder(&folder).ok()?;
    Some(folder.join(LOG_NAME))
}

fn private_folder(folder: &Path) -> io::Result<File> {
    if !folder.is_absolute() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    options
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW);
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::*;
        // Keep the directory open without delete sharing through the log open.
        options
            .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let dir = options.open(folder)?;
    let meta = dir.metadata()?;
    if !meta.is_dir() {
        return Err(ErrorKind::InvalidInput.into());
    }
    #[cfg(unix)]
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(ErrorKind::PermissionDenied.into());
    }
    #[cfg(target_os = "macos")]
    check_acl(&dir)?;
    #[cfg(windows)]
    windows::verify(&dir, windows::Target::Folder)?;
    Ok(dir)
}

#[cfg(target_os = "macos")]
fn check_acl(file: &File) -> io::Result<()> {
    use crate::engine_adoption::adoption_acl::macos::fd_has_no_granting_acl;
    if !fd_has_no_granting_acl(file.as_raw_fd(), unsafe { libc::geteuid() }) {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Access {
    Read,
    Append,
    AfterRotation,
}

#[cfg(unix)]
pub(super) fn owned_single_link(meta: &Metadata, uid: u32) -> bool {
    meta.uid() == uid && meta.nlink() == 1
}

#[cfg(unix)]
fn file_name(path: &Path) -> io::Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    let name = path.file_name().ok_or(ErrorKind::InvalidInput)?;
    Ok(std::ffi::CString::new(name.as_bytes())?)
}

#[cfg(unix)]
fn open_in(dir: &File, path: &Path, access: Access) -> io::Result<File> {
    let name = file_name(path)?;
    let flags = match access {
        Access::Read => libc::O_RDONLY,
        Access::Append => libc::O_WRONLY | libc::O_APPEND | libc::O_CREAT,
        Access::AfterRotation => libc::O_WRONLY | libc::O_APPEND | libc::O_CREAT | libc::O_EXCL,
    } | libc::O_NOFOLLOW
        | libc::O_NONBLOCK
        | libc::O_CLOEXEC;
    // Open only the final component relative to the verified folder. The
    // descriptor is owned here and is transferred to File exactly once.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, 0o600 as libc::c_int) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn log_folder(path: &Path) -> io::Result<File> {
    private_folder(path.parent().ok_or(ErrorKind::InvalidInput)?)
}

fn checked_engine_log(dir: &File, path: &Path, access: Access) -> io::Result<File> {
    #[cfg(unix)]
    let file = open_in(dir, path, access)?;
    #[cfg(windows)]
    let file = windows::open(dir, path, access)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(ErrorKind::InvalidInput.into());
    }
    #[cfg(target_os = "macos")]
    check_acl(&file)?;
    #[cfg(unix)]
    {
        if !owned_single_link(&meta, unsafe { libc::geteuid() }) {
            return Err(ErrorKind::PermissionDenied.into());
        }
        if meta.mode() & 0o077 != 0 {
            // Repair only an owned, single-link file on the same descriptor,
            // before writing anything. A diagnostic read never changes it.
            if matches!(access, Access::Read) {
                return Err(ErrorKind::PermissionDenied.into());
            }
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
            if file.metadata()?.mode() & 0o077 != 0 {
                return Err(ErrorKind::PermissionDenied.into());
            }
        }
    }
    Ok(file)
}

pub(super) fn open_engine_log_for_append(path: &Path) -> io::Result<File> {
    checked_engine_log(&log_folder(path)?, path, Access::Append)
}

pub(super) fn open_engine_log_for_launch(path: &Path) -> io::Result<File> {
    let dir = log_folder(path)?;
    let file = checked_engine_log(&dir, path, Access::Append)?;
    if file.metadata()?.len() <= ENGINE_LOG_MAX_BYTES {
        return Ok(file);
    }

    // Only rotate at launch. Keep the final rejection written before restart
    // and never truncate by path. Rename replaces the old backup in one step.
    let backup = path.with_extension("log.1");
    match checked_engine_log(&dir, &backup, Access::Read) {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    #[cfg(unix)]
    {
        let fd = dir.as_raw_fd();
        let from = file_name(path)?;
        let to = file_name(&backup)?;
        // Both components are relative to the same live, verified directory.
        if unsafe { libc::renameat(fd, from.as_ptr(), fd, to.as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(windows)]
    fs::rename(path, backup)?;
    checked_engine_log(&dir, path, Access::AfterRotation)
}

/// Return only the loader's missing-library line from this launch.
pub(super) fn missing_library_line(log: Option<(&Path, u64)>) -> Option<String> {
    let (path, start) = log?;
    let mut file = checked_engine_log(&log_folder(path).ok()?, path, Access::Read).ok()?;
    let end = file.metadata().ok()?.len();
    if start >= end {
        return None;
    }
    file.seek(SeekFrom::Start(
        start.max(end.saturating_sub(STARTUP_SCAN_BYTES)),
    ))
    .ok()?;
    let mut bytes = Vec::new();
    file.take(STARTUP_SCAN_BYTES).read_to_end(&mut bytes).ok()?;
    String::from_utf8_lossy(&bytes)
        .lines()
        .rev()
        .find(|line| line.contains("error while loading shared libraries"))
        .map(|line| line.trim().chars().take(300).collect())
}

#[cfg(test)]
pub(crate) fn test_folder(case: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cut-log-{case}-{}", std::process::id()));
    #[cfg(unix)]
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    #[cfg(windows)]
    windows::create_test_folder(&dir).unwrap();
    dir
}
