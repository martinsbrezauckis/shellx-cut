//! Whether an opened file has exactly one name (item 140 sweep).
//!
//! A capture folder can come inside a received project. A file there may be a
//! hard link: a second name of a file elsewhere on the same disk. Appending to
//! or truncating such a name changes that other file, so every journal or
//! manifest this crate reopens for writing must have a single name. The count
//! is read from the open handle, so it is the file actually opened.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// `true` when the open file has exactly one name.
pub fn has_single_name(file: &File) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(file.metadata()?.nlink() == 1)
    }
    #[cfg(windows)]
    {
        let (_, _, links) = windows_handle_identity(file)?;
        Ok(links == 1)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = file;
        Ok(true)
    }
}

/// `true` when `left` and `right` refer to the exact same file object on disk
/// (matching device/inode on Unix or volume serial number + file index on Windows).
#[cfg(any(windows, test))]
pub(crate) fn same_open_file(left: &File, right: &File) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let left_meta = left.metadata()?;
        let right_meta = right.metadata()?;
        Ok(left_meta.dev() == right_meta.dev() && left_meta.ino() == right_meta.ino())
    }
    #[cfg(windows)]
    {
        let (l_vol, l_idx, _) = windows_handle_identity(left)?;
        let (r_vol, r_idx, _) = windows_handle_identity(right)?;
        Ok(l_vol == r_vol && l_idx == r_idx)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (left, right);
        Ok(true)
    }
}

/// The identity of the file object behind an open handle: device + inode on
/// Unix (macOS included), volume serial number + file index on Windows. Two
/// spellings of one file (symlinked parent, `..`, case, verbatim prefix) give
/// the same identity. Where it cannot be read, the caller must fail closed.
pub(crate) fn file_identity(file: &File) -> io::Result<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata()?;
        Ok((meta.dev(), meta.ino()))
    }
    #[cfg(windows)]
    {
        let (volume, index, _) = windows_handle_identity(file)?;
        Ok((u64::from(volume), index))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = file;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "no file identity on this system",
        ))
    }
}

/// Open a directory read-only so that its identity can be read from the handle
/// and so that, while the handle lives, nothing else can be given that
/// identity: an open handle keeps the inode (Unix) or the file record
/// (NTFS file index) allocated even when the directory is removed meanwhile.
pub(crate) fn open_directory(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Opening a directory handle needs backup semantics on Windows.
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS);
    }
    let dir = options.open(path)?;
    if !dir.metadata()?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path is not a directory",
        ));
    }
    Ok(dir)
}

/// Open an existing local regular file read-only without following symlinks or
/// name-surrogate reparse points, and refuse hard links (`nlink != 1`) checked
/// on the opened handle itself.
pub(crate) fn open_readonly_nofollow(path: &Path) -> io::Result<File> {
    let file = open_regular_nofollow(path)?;
    if !has_single_name(&file)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path is a hard link",
        ));
    }
    Ok(file)
}

/// The same open without the hard-link refusal: for reading a file's identity
/// only. A second name changes nothing about which file it is, and the writers
/// refuse such a journal on their own.
pub(crate) fn open_regular_nofollow(path: &Path) -> io::Result<File> {
    let initial = std::fs::symlink_metadata(path)?;
    if !initial.file_type().is_file() || initial.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path is a link or not a local regular file",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    let file = open_windows_handle_nofollow(path, &options)?;
    #[cfg(not(windows))]
    let file = options.open(path)?;

    let meta = file.metadata()?;
    if !meta.file_type().is_file() || meta.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "opened path is not a local regular file",
        ));
    }
    Ok(file)
}

#[cfg(windows)]
pub(crate) fn open_windows_handle_nofollow(path: &Path, options: &OpenOptions) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

    let mut nofollow = options.clone();
    nofollow.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    let entry = nofollow.open(path)?;
    match cut_core::reparse::handle_reparse_tag(&entry)? {
        None => Ok(entry),
        Some(tag) => reopen_reparse_content(path, options, &entry, tag),
    }
}

#[cfg(windows)]
fn reopen_reparse_content(
    path: &Path,
    options: &OpenOptions,
    entry: &File,
    tag: u32,
) -> io::Result<File> {
    if cut_core::reparse::is_name_surrogate_tag(tag) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path is a reparse link",
        ));
    }
    // Cloud placeholders and WOF files carry their own content. Reopen
    // normally, but never accept a different file under the same name.
    let content = options.open(path)?;
    if !same_open_file(entry, &content)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path changed during reparse check",
        ));
    }
    Ok(content)
}

#[cfg(windows)]
fn windows_handle_identity(file: &File) -> io::Result<(u32, u64, u32)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };

    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: file owns a live handle and info has the required writable ABI.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok((info.dwVolumeSerialNumber, index, info.nNumberOfLinks))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires Windows symbolic-link privilege or Developer Mode"]
    fn manifest_append_refuses_a_file_symlink() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("manifest");
        let link = temp.path().join("link");
        std::fs::write(&file, "original").unwrap();
        std::os::windows::fs::symlink_file(&file, &link).unwrap();
        let mut options = OpenOptions::new();
        options.read(true).append(true);
        let err = open_windows_handle_nofollow(&link, &options).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(err.to_string(), "path is a reparse link");
    }

    #[test]
    fn junction_tag_is_rejected_before_reopening() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("target")).unwrap();
        let made = std::process::Command::new("cmd")
            .current_dir(temp.path())
            .args(["/D", "/C", "mklink", "/J", "junction", "target"])
            .output()
            .unwrap();
        assert!(made.status.success(), "mklink failed: {made:?}");
        let junction = temp.path().join("junction");
        let entry = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&junction)
            .unwrap();
        let tag = cut_core::reparse::handle_reparse_tag(&entry)
            .unwrap()
            .unwrap();
        assert_eq!(tag, 0xA000_0003);
        let mut options = OpenOptions::new();
        options.read(true);
        let err = reopen_reparse_content(&junction, &options, &entry, tag).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(err.to_string(), "path is a reparse link");
    }

    #[test]
    fn cloud_tag_allows_only_the_original_file() {
        // Supply the cloud tag without requiring a sync provider. Both
        // handles and the replacement on disk are real.
        const CLOUD: u32 = 0x9000_001A;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("manifest");
        std::fs::write(&path, "original").unwrap();
        let mut options = OpenOptions::new();
        options.read(true);
        let entry = open_windows_handle_nofollow(&path, &options).unwrap();
        let content = reopen_reparse_content(&path, &options, &entry, CLOUD).unwrap();
        assert_eq!(std::io::read_to_string(content).unwrap(), "original");
        std::fs::rename(&path, temp.path().join("moved")).unwrap();
        std::fs::write(&path, "replacement").unwrap();
        let err = reopen_reparse_content(&path, &options, &entry, CLOUD).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(err.to_string(), "path changed during reparse check");
    }
}
