//! Older releases wrote one fixed filename in temporary storage. Rotation
//! started in private storage, so a similarly named .1 here is not ours.
use super::{default_folder, LOG_NAME};
#[cfg(unix)]
use std::fs;
use std::fs::{File, OpenOptions};
use std::io;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub(crate) fn cleanup() {
    // Use the same resolver as the old writer (on Windows, TMP before TEMP).
    let temp = std::env::temp_dir();
    cleanup_in(&temp);
    #[cfg(windows)]
    if let Some(extra) = std::env::var_os("TEMP").map(PathBuf::from) {
        if extra.is_absolute() && extra != temp && !same_folder(&temp, &extra) {
            cleanup_in(&extra);
        }
    }
}

#[cfg(windows)]
fn same_folder(first: &Path, second: &Path) -> bool {
    matches!((first.canonicalize(), second.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn cleanup_in(temp: &Path) {
    if !temp.is_absolute() {
        return;
    }
    // Never retire an active log, even when the roots are aliases.
    let active = std::env::var_os("SHELLX_CUT_HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .or_else(default_folder);
    if let Some(active) = active {
        match active.canonicalize() {
            Ok(dir) if temp.canonicalize().is_ok_and(|old| old != dir) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => return,
        }
    }
    // Missing, busy or unverifiable files never prevent desktop startup.
    let _ = remove_legacy(temp);
}

pub(crate) fn remove_legacy(temp: &Path) -> io::Result<()> {
    #[cfg(windows)]
    for parent in temp.ancestors() {
        let meta = parent.symlink_metadata()?;
        if !meta.is_dir() || super::is_reparse_point(&meta) {
            return Ok(());
        }
    }
    let path = temp.join(LOG_NAME);
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    #[cfg(windows)]
    options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    // The old log may be 0644. Never read its contents or change its mode.
    let file = options.read(true).open(&path)?;
    remove_if_same(&path, &file)
}

#[cfg(unix)]
pub(crate) fn remove_if_same(path: &Path, file: &File) -> io::Result<()> {
    let opened = file.metadata()?;
    let uid = unsafe { libc::geteuid() };
    if !opened.is_file() || !super::owned_single_link(&opened, uid) {
        return Ok(());
    }
    let named = path.symlink_metadata()?;
    if named.is_file()
        && super::owned_single_link(&named, uid)
        && (named.dev(), named.ino()) == (opened.dev(), opened.ino())
    {
        fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) use self::windows::remove_if_same;

#[cfg(windows)]
mod windows {
    use super::*;
    use std::mem::{size_of, size_of_val};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Security::{
        EqualSid, GetKernelObjectSecurity, GetSecurityDescriptorOwner, GetTokenInformation,
        TokenUser, OWNER_SECURITY_INFORMATION, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FileDispositionInfo, GetFileInformationByHandle, SetFileInformationByHandle,
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, READ_CONTROL,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // A shared temp folder can contain files owned by a group that is also
    // this token's default owner. Only the individual account SID qualifies.
    fn owned_by_current_user(file: HANDLE) -> bool {
        let mut token = null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return false;
        }
        // SAFETY: OpenProcessToken returned a new handle owned by this scope.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        // Owner-only descriptor and token records each hold one SID. Aligned
        // storage stays live until comparison. Larger records fail the query.
        let mut descriptor = [0u64; 32];
        let mut record = [0u64; 32];
        let mut needed = 0;
        let mut owner = null_mut();
        let mut defaulted = 0;
        let sd = descriptor.as_mut_ptr().cast();
        // SAFETY: All pointers refer to live outputs with their byte capacities.
        // Each embedded SID is accessed only after its query succeeded.
        unsafe {
            if GetKernelObjectSecurity(
                file,
                OWNER_SECURITY_INFORMATION,
                sd,
                size_of_val(&descriptor) as u32,
                &mut needed,
            ) == 0
                || GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) == 0
                || owner.is_null()
            {
                return false;
            }
            if GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                record.as_mut_ptr().cast(),
                size_of_val(&record) as u32,
                &mut needed,
            ) == 0
            {
                return false;
            }
            let user = (*record.as_ptr().cast::<TOKEN_USER>()).User.Sid;
            !user.is_null() && EqualSid(owner, user) != 0
        }
    }

    fn identity(file: &File) -> io::Result<(u32, u32, u32)> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if !file.metadata()?.is_file()
            || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || info.nNumberOfLinks != 1
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }

    pub(crate) fn remove_if_same(path: &Path, opened: &File) -> io::Result<()> {
        let original = identity(opened)?;
        // Deny renames on the second handle, verify the name still refers to
        // the pinned file, and delete by handle without a third path lookup.
        let named = OpenOptions::new()
            .access_mode(DELETE | READ_CONTROL | FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        if identity(&named)? != original || !owned_by_current_user(named.as_raw_handle()) {
            return Ok(());
        }
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: The handle is live and disposition has the requested layout.
        if unsafe {
            SetFileInformationByHandle(
                named.as_raw_handle(),
                FileDispositionInfo,
                (&disposition as *const FILE_DISPOSITION_INFO).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
