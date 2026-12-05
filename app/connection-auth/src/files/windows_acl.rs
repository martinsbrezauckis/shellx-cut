//! Current-user-only Windows ACL creation and validation for metadata files.

use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{
    CloseHandle, LocalFree, GENERIC_ALL, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    EqualSid, GetAce, GetSecurityDescriptorControl, GetTokenInformation, TokenUser,
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, INHERIT_ONLY_ACE,
    OWNER_SECURITY_INFORMATION, SECURITY_ATTRIBUTES, SE_DACL_PROTECTED, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ALL_ACCESS,
    FILE_APPEND_DATA, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DELETE_CHILD,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_WRITE_ATTRIBUTES,
    FILE_WRITE_DATA, FILE_WRITE_EA, OPEN_EXISTING, READ_CONTROL, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::map_error;
use crate::{StoreError, StoreResult};

pub(super) fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn sid_text(sid: *mut c_void) -> StoreResult<String> {
    let mut raw = ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut raw) } == 0 || raw.is_null() {
        return Err(StoreError::Io);
    }
    let mut n = 0;
    while unsafe { *raw.add(n) } != 0 {
        n += 1;
        if n > 256 {
            unsafe { LocalFree(raw.cast::<c_void>()) };
            return Err(StoreError::Io);
        }
    }
    let text = String::from_utf16(unsafe { std::slice::from_raw_parts(raw, n) })
        .map_err(|_| StoreError::Io);
    unsafe { LocalFree(raw.cast::<c_void>()) };
    text
}

fn privileged_or_current(sid: *mut c_void, user: &UserSid) -> StoreResult<bool> {
    if unsafe { EqualSid(sid, user.ptr()) } != 0 {
        return Ok(true);
    }
    let text = sid_text(sid)?;
    Ok(matches!(text.as_str(), "S-1-5-18" | "S-1-5-32-544"))
}

pub(super) struct UserSid {
    // TOKEN_USER is pointer-aligned inside this storage and owns the pointed-to SID.
    token_info: Vec<usize>,
    text: String,
}

impl UserSid {
    pub(super) fn current() -> StoreResult<Self> {
        let mut token: HANDLE = ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(StoreError::Io);
        }
        let mut length = 0;
        unsafe { GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut length) };
        if length == 0 || length > 65536 {
            unsafe { CloseHandle(token) };
            return Err(StoreError::Io);
        }
        let mut token_info = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                token_info.as_mut_ptr().cast::<c_void>(),
                length,
                &mut length,
            )
        };
        unsafe { CloseHandle(token) };
        if ok == 0 {
            return Err(StoreError::Io);
        }
        let sid = unsafe { (*(token_info.as_ptr().cast::<TOKEN_USER>())).User.Sid };
        if sid.is_null() {
            return Err(StoreError::Io);
        }
        Ok(Self {
            token_info,
            text: sid_text(sid)?,
        })
    }

    fn ptr(&self) -> *mut c_void {
        unsafe { (*(self.token_info.as_ptr().cast::<TOKEN_USER>())).User.Sid }
    }
}

pub(super) struct PrivateDescriptor(*mut c_void);

impl PrivateDescriptor {
    pub(super) fn new(user: &UserSid) -> StoreResult<Self> {
        // Explicit owner and protected DACL for the current SID. An elevated
        // token can otherwise choose Administrators as the default owner.
        let sddl = format!("O:{}D:P(A;;FA;;;{})", user.text, user.text);
        let wide_sddl: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
        let mut descriptor = ptr::null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide_sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(StoreError::Io);
        }
        Ok(Self(descriptor))
    }

    pub(super) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}

impl Drop for PrivateDescriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

pub(super) fn open_and_check(
    path: &Path,
    expect_dir: bool,
    user: &UserSid,
) -> StoreResult<OwnedHandle> {
    let path = wide(path);
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_READ_ATTRIBUTES | READ_CONTROL | if expect_dir { 0 } else { FILE_GENERIC_READ },
            FILE_SHARE_READ | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT
                | if expect_dir {
                    FILE_FLAG_BACKUP_SEMANTICS
                } else {
                    0
                },
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(map_error());
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    validate_handle(handle.as_raw_handle(), expect_dir, user)?;
    Ok(handle)
}

/// Existing state homes may have standard SYSTEM and Administrators ACEs.
/// Other accounts may read a parent name, but cannot create, replace, delete,
/// or alter the protected child folder through the parent's ACL.
pub(super) fn open_and_check_home(path: &Path, user: &UserSid) -> StoreResult<OwnedHandle> {
    let path = wide(path);
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_READ_ATTRIBUTES | READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(map_error());
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) } == 0 {
        return Err(StoreError::Io);
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
    {
        return Err(StoreError::UnsafeProfile);
    }
    check_home_acl(handle.as_raw_handle(), user)?;
    Ok(handle)
}

fn check_home_acl(handle: HANDLE, user: &UserSid) -> StoreResult<()> {
    const MUTATING: u32 = FILE_WRITE_DATA
        | FILE_APPEND_DATA
        | FILE_WRITE_EA
        | FILE_WRITE_ATTRIBUTES
        | FILE_DELETE_CHILD
        | DELETE
        | WRITE_DAC
        | WRITE_OWNER
        | GENERIC_ALL
        | GENERIC_WRITE;
    let mut owner = ptr::null_mut();
    let mut acl: *mut ACL = ptr::null_mut();
    let mut sd = ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut acl,
            ptr::null_mut(),
            &mut sd,
        )
    };
    if status != 0 || sd.is_null() {
        return Err(StoreError::Io);
    }
    let result = (|| {
        if owner.is_null() || acl.is_null() || !privileged_or_current(owner, user)? {
            return Err(StoreError::UnsafeProfile);
        }
        for index in 0..unsafe { (*acl).AceCount } {
            let mut ace: *mut c_void = ptr::null_mut();
            if unsafe { GetAce(acl, u32::from(index), &mut ace) } == 0 || ace.is_null() {
                return Err(StoreError::UnsafeProfile);
            }
            let header = unsafe { &*ace.cast::<ACE_HEADER>() };
            if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 || header.AceType == 1 {
                // Inherit-only ACEs do not act on this folder; explicit child
                // DACLs are protected. Deny ACEs grant no access.
                continue;
            }
            if header.AceType != 0 || usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>()
            {
                return Err(StoreError::UnsafeProfile);
            }
            let allowed = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
            if allowed.Mask & MUTATING != 0 {
                let ace_sid = ptr::addr_of!(allowed.SidStart).cast_mut().cast::<c_void>();
                if !privileged_or_current(ace_sid, user)? {
                    return Err(StoreError::UnsafeProfile);
                }
            }
        }
        Ok(())
    })();
    unsafe { LocalFree(sd) };
    result
}

pub(super) fn validate_handle(handle: HANDLE, expect_dir: bool, user: &UserSid) -> StoreResult<()> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
        return Err(StoreError::Io);
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != expect_dir
        || (!expect_dir && info.nNumberOfLinks != 1)
    {
        return Err(StoreError::UnsafeProfile);
    }
    check_acl(handle, user)
}

fn check_acl(handle: HANDLE, user: &UserSid) -> StoreResult<()> {
    let mut owner = ptr::null_mut();
    let mut acl: *mut ACL = ptr::null_mut();
    let mut sd = ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut acl,
            ptr::null_mut(),
            &mut sd,
        )
    };
    if status != 0 {
        return Err(StoreError::Io);
    }
    if sd.is_null() {
        return Err(StoreError::Io);
    }
    let result = unsafe {
        let mut control = 0;
        let mut revision = 0;
        let mut ace: *mut c_void = ptr::null_mut();
        if owner.is_null()
            || EqualSid(owner, user.ptr()) == 0
            || acl.is_null()
            || (*acl).AceCount != 1
            || GetSecurityDescriptorControl(sd, &mut control, &mut revision) == 0
            || control & SE_DACL_PROTECTED == 0
            || GetAce(acl, 0, &mut ace) == 0
            || ace.is_null()
        {
            Err(StoreError::UnsafeProfile)
        } else {
            let header = &*(ace.cast::<ACE_HEADER>());
            let allowed = &*(ace.cast::<ACCESS_ALLOWED_ACE>());
            let ace_sid = ptr::addr_of!(allowed.SidStart).cast_mut().cast::<c_void>();
            if header.AceType != 0
                || header.AceFlags != 0
                || allowed.Mask != FILE_ALL_ACCESS
                || EqualSid(ace_sid, user.ptr()) == 0
            {
                Err(StoreError::UnsafeProfile)
            } else {
                Ok(())
            }
        }
    };
    unsafe { LocalFree(sd) };
    result
}
