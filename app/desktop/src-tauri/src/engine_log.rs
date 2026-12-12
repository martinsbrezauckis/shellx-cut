//! Shared destination for the bundled engine's stderr and updater diagnostics.
pub(crate) mod legacy;
use std::ffi::OsStr;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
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
        return (root.is_absolute() && root.is_dir()).then(|| root.join(LOG_NAME));
    }
    let folder = default?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.recursive(true).create(&folder).ok()?;
    let meta = folder.symlink_metadata().ok()?;
    if !meta.is_dir() {
        return None;
    }
    #[cfg(unix)]
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return None;
    }
    #[cfg(windows)]
    if is_reparse_point(&meta) {
        return None;
    }
    Some(folder.join(LOG_NAME))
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

fn checked_engine_log(path: &Path, access: Access) -> io::Result<File> {
    let mut options = OpenOptions::new();
    match access {
        Access::Read => options.read(true),
        Access::Append => options.append(true).create(true),
        Access::AfterRotation => options.append(true).create_new(true),
    };
    #[cfg(unix)]
    // Nonblocking applies to reads as well, before the file type is known.
    options
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    #[cfg(windows)]
    {
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(ErrorKind::InvalidInput.into());
    }
    #[cfg(windows)]
    if is_reparse_point(&meta) {
        return Err(ErrorKind::InvalidInput.into());
    }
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
    checked_engine_log(path, Access::Append)
}

pub(super) fn open_engine_log_for_launch(path: &Path) -> io::Result<File> {
    let file = open_engine_log_for_append(path)?;
    if file.metadata()?.len() <= ENGINE_LOG_MAX_BYTES {
        return Ok(file);
    }

    // Only rotate at launch. Keep the final rejection written before restart
    // and never truncate by path. Rename replaces the old backup in one step.
    let backup = path.with_extension("log.1");
    match checked_engine_log(&backup, Access::Read) {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    fs::rename(path, backup)?;
    checked_engine_log(path, Access::AfterRotation)
}

/// Return only the loader's missing-library line from this launch.
pub(super) fn missing_library_line(log: Option<(&Path, u64)>) -> Option<String> {
    let (path, start) = log?;
    let mut file = checked_engine_log(path, Access::Read).ok()?;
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
