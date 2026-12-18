//! Log files use the same protected ACL at creation as the engine adoption record.
use super::Access;
use crate::engine_adoption::adoption_acl::windows_impl::{
    check_acl, create_private_file, read_handle_security_descriptor, TokenSid, WellKnownSid,
};
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::path::Path;
use windows_sys::Win32::Security::{WinBuiltinAdministratorsSid, WinLocalSystemSid};
use windows_sys::Win32::Storage::FileSystem::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Target {
    Folder,
    NewLog,
    ExistingLog,
}

pub(super) fn verify(file: &File, target: Target) -> io::Result<()> {
    let handle = file.as_raw_handle();
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: File keeps the handle live and info is writable.
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK
        || unsafe { GetFileInformationByHandle(handle, &mut info) } == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (target != Target::Folder && info.nNumberOfLinks != 1)
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    let user = TokenSid::user()?;
    let system = WellKnownSid::new(WinLocalSystemSid)?;
    let admins = WellKnownSid::new(WinBuiltinAdministratorsSid)?;
    let allowed = [user.as_psid(), system.as_psid(), admins.as_psid()];
    let mut sd = read_handle_security_descriptor(handle).ok_or(ErrorKind::PermissionDenied)?;
    // Existing directories and old logs may inherit a private ACL. An
    // elevated process can create an Administrators-owned directory.
    let owners = if target == Target::Folder {
        &allowed[..]
    } else {
        &allowed[..1]
    };
    if !check_acl(&mut sd, owners, &allowed, target == Target::NewLog) {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub(super) fn open(_dir: &File, path: &Path, access: Access) -> io::Result<File> {
    const APPEND: u32 = FILE_APPEND_DATA | FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE;
    const SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    if !matches!(access, Access::Read) {
        match create_private_file(path, APPEND, SHARE) {
            Ok(file) => {
                verify(&file, Target::NewLog)?;
                return Ok(file);
            }
            Err(err)
                if err.kind() == ErrorKind::AlreadyExists && matches!(access, Access::Append) => {}
            Err(err) => return Err(err),
        }
    }
    // Never create through this branch, even if the existing name disappears.
    let mut options = OpenOptions::new();
    match access {
        Access::Read => options.read(true),
        _ => options.access_mode(APPEND),
    };
    let file = options
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    verify(&file, Target::ExistingLog)?;
    Ok(file)
}

#[cfg(test)]
pub(super) fn create_test_folder(path: &Path) -> io::Result<()> {
    use std::mem::{size_of, size_of_val};
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::{
        AddAccessAllowedAceEx, InitializeAcl, InitializeSecurityDescriptor,
        SetSecurityDescriptorControl, SetSecurityDescriptorDacl, SetSecurityDescriptorOwner, ACL,
        ACL_REVISION, CONTAINER_INHERIT_ACE, OBJECT_INHERIT_ACE, SECURITY_ATTRIBUTES,
        SECURITY_DESCRIPTOR, SE_DACL_PROTECTED,
    };

    // TEMP can grant access to other users. Start private and let nested
    // fixtures (including the simulated LocalAppData) inherit only this user.
    let user = TokenSid::user()?;
    let sid = user.as_psid();
    let mut buffer = [0u32; 32]; // ACL header, one allow ACE and a SID of up to 68 bytes.
    let acl: *mut ACL = buffer.as_mut_ptr().cast();
    let flags = OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE;
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let sd = (&mut descriptor as *mut SECURITY_DESCRIPTOR).cast();
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let attrs = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };
    // SAFETY: The aligned ACL, token SID, descriptor and terminated path
    // remain live through CreateDirectoryW, which refuses existing paths.
    unsafe {
        if InitializeAcl(acl, size_of_val(&buffer) as u32, ACL_REVISION) == 0
            || AddAccessAllowedAceEx(acl, ACL_REVISION, flags, FILE_ALL_ACCESS, sid) == 0
            || InitializeSecurityDescriptor(sd, 1) == 0
            || SetSecurityDescriptorOwner(sd, sid, 0) == 0
            || SetSecurityDescriptorDacl(sd, 1, acl, 0) == 0
            || SetSecurityDescriptorControl(sd, SE_DACL_PROTECTED, SE_DACL_PROTECTED) == 0
            || CreateDirectoryW(wide.as_ptr(), &attrs) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
