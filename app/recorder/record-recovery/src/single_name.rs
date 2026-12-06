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
    match windows_reparse_tag(&entry)? {
        None => Ok(entry),
        Some(tag) if (tag & 0x2000_0000) != 0 => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path is a reparse link",
        )),
        Some(_) => {
            // Non-surrogate reparse point (e.g. cloud placeholder or WOF compression):
            // reopen normally and verify the underlying file identity matches.
            let content = options.open(path)?;
            if !same_open_file(&entry, &content)? {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "path changed during reparse check",
                ));
            }
            Ok(content)
        }
    }
}

#[cfg(windows)]
pub(crate) fn windows_reparse_tag(file: &File) -> io::Result<Option<u32>> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileAttributeTagInfo, GetFileInformationByHandleEx, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_TAG_INFO,
    };

    let mut info: FILE_ATTRIBUTE_TAG_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: `file` owns a live handle and `info` is valid writable storage.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle() as _,
            FileAttributeTagInfo,
            std::ptr::addr_of_mut!(info).cast(),
            std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0).then_some(info.ReparseTag))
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
