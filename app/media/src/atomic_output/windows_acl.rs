//! Windows DACL hardening and verification for Cut's private export staging
//! directories (`%LOCALAPPDATA%/ShellX Cut/export-staging` and children).
//!
//! Uses handle-based `SetKernelObjectSecurity` / `GetKernelObjectSecurity` with a
//! protected DACL granting `FILE_ALL_ACCESS` only to the current process token's
//! user SID, eliminating parent inheritance and avoiding path-based ACL races.

use cut_core::{error_codes, CutError};
use std::ffi::c_void;
use std::mem::offset_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_INSUFFICIENT_BUFFER, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::{
    AddAccessAllowedAceEx, EqualSid, GetKernelObjectSecurity, GetLengthSid,
    GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
    GetSidLengthRequired, GetTokenInformation, InitializeAcl, InitializeSecurityDescriptor,
    IsValidSid, SetKernelObjectSecurity, SetSecurityDescriptorControl, SetSecurityDescriptorDacl,
    SetSecurityDescriptorOwner, TokenOwner, TokenUser, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
    ACL_REVISION, CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, OBJECT_INHERIT_ACE,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSID, SECURITY_DESCRIPTOR,
    SE_DACL_PROTECTED, SID, TOKEN_INFORMATION_CLASS, TOKEN_OWNER, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ALL_ACCESS, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING, READ_CONTROL, SYNCHRONIZE, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

// [MS-DTYP] constants not re-exported without Win32_System_SystemServices.
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;

/// Every entry of a DACL, or `None` unless the ACL fits in the `room` bytes
/// its holder has and each of its `AceCount` entries has a whole header and a
/// declared size that stays inside the ACL.
///
/// Entries are found from the sizes checked here (not with `GetAce`, which
/// follows them unchecked). Each returned pointer is DWORD-aligned: the ACL
/// start is checked, the first entry follows the 8-byte ACL header, and every
/// accepted size is a multiple of 4.
///
/// # Safety
/// `acl` must be null or point to `room` readable bytes that stay live while
/// the returned pointers are used.
unsafe fn bounded_aces(acl: *const ACL, room: usize) -> Option<Vec<*mut c_void>> {
    let align = size_of::<u32>();
    if acl.is_null() || !(acl as usize).is_multiple_of(align) || room < size_of::<ACL>() {
        return None;
    }
    let header = unsafe { acl.read() };
    let acl_size = usize::from(header.AclSize);
    // 2..=4 are the ACL revisions Windows defines.
    if !(2..=4).contains(&header.AclRevision) || acl_size < size_of::<ACL>() || acl_size > room {
        return None;
    }
    let mut aces = Vec::new();
    let mut offset = size_of::<ACL>();
    for _ in 0..header.AceCount {
        let left = acl_size - offset;
        if left < size_of::<ACE_HEADER>() {
            return None;
        }
        let ace = unsafe { acl.cast::<u8>().add(offset) };
        let size = usize::from(unsafe { ace.cast::<ACE_HEADER>().read() }.AceSize);
        if size < size_of::<ACE_HEADER>() || !size.is_multiple_of(align) || size > left {
            return None;
        }
        aces.push(ace.cast_mut().cast::<c_void>());
        offset += size;
    }
    Some(aces)
}

/// # Safety
/// `ace` must be an entry returned by `bounded_aces` (or point to a live,
/// DWORD-aligned buffer holding at least a header and its declared size). The
/// caller must keep it live while using the returned SID.
unsafe fn read_allow_ace(ace: *mut c_void) -> Option<(ACCESS_ALLOWED_ACE, PSID)> {
    let header = unsafe { ace.cast::<ACE_HEADER>().read() };
    let ace_size = usize::from(header.AceSize);
    if header.AceType != ACCESS_ALLOWED_ACE_TYPE || ace_size < size_of::<ACCESS_ALLOWED_ACE>() {
        return None;
    }

    let sid_offset = offset_of!(ACCESS_ALLOWED_ACE, SidStart);
    let sid_space = ace_size - sid_offset;
    if sid_space < offset_of!(SID, SubAuthority) {
        return None;
    }
    let sid = unsafe { ace.cast::<u8>().add(sid_offset) };
    let count = unsafe { sid.add(offset_of!(SID, SubAuthorityCount)).read() };
    // Bound the SID before passing its pointer to any Windows SID reader.
    if unsafe { GetSidLengthRequired(count) } as usize > sid_space
        || unsafe { IsValidSid(sid.cast()) } == 0
        || unsafe { GetLengthSid(sid.cast()) } as usize > sid_space
    {
        return None;
    }
    Some((
        unsafe { ace.cast::<ACCESS_ALLOWED_ACE>().read() },
        sid.cast(),
    ))
}

struct TokenSid {
    buf: Vec<u64>,
    extract: unsafe fn(*const u8) -> PSID,
}

impl TokenSid {
    fn user() -> Result<Self, CutError> {
        unsafe fn sid_from_user(ptr: *const u8) -> PSID {
            (*(ptr.cast::<TOKEN_USER>())).User.Sid
        }
        Self::query(
            TokenUser,
            std::mem::size_of::<TOKEN_USER>(),
            sid_from_user,
            "current Windows user SID is invalid",
        )
    }

    fn default_owner() -> Result<Self, CutError> {
        unsafe fn sid_from_owner(ptr: *const u8) -> PSID {
            (*(ptr.cast::<TOKEN_OWNER>())).Owner
        }
        Self::query(
            TokenOwner,
            std::mem::size_of::<TOKEN_OWNER>(),
            sid_from_owner,
            "current Windows token default owner SID is invalid",
        )
    }

    fn query(
        class: TOKEN_INFORMATION_CLASS,
        min_bytes: usize,
        extract: unsafe fn(*const u8) -> PSID,
        invalid_msg: &'static str,
    ) -> Result<Self, CutError> {
        let mut token: HANDLE = null_mut();
        // SAFETY: `GetCurrentProcess()` returns a pseudo-handle requiring no close.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: `token` is a newly opened token handle owned by this guard.
        let token_guard = unsafe { OwnedHandle::from_raw_handle(token.cast()) };
        let mut needed = 0u32;
        // SAFETY: probing required buffer size for token SID information.
        unsafe {
            GetTokenInformation(
                token_guard.as_raw_handle().cast(),
                class,
                null_mut(),
                0,
                &mut needed,
            );
        }
        let err = unsafe { GetLastError() };
        if err != ERROR_INSUFFICIENT_BUFFER && err != 0 {
            return Err(std::io::Error::from_raw_os_error(err as i32).into());
        }
        let words = (needed as usize).max(min_bytes).div_ceil(8);
        let mut buf = vec![0u64; words];
        if unsafe {
            GetTokenInformation(
                token_guard.as_raw_handle().cast(),
                class,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                &mut needed,
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        let sid = unsafe { extract(buf.as_ptr().cast()) };
        if sid.is_null() || unsafe { IsValidSid(sid) } == 0 {
            return Err(CutError::new(
                error_codes::IO,
                invalid_msg,
                "Windows could not confirm which account Cut is running under",
            )
            .with_suggested_action(
                "check that this Windows account has a valid user profile, then retry the export",
            ));
        }
        Ok(Self { buf, extract })
    }

    fn as_psid(&self) -> PSID {
        // SAFETY: `self.buf` holds initialized token SID bytes validated in `query`.
        unsafe { (self.extract)(self.buf.as_ptr().cast()) }
    }
}

fn open_dir_handle_no_follow(path: &Path, desired_access: u32) -> Result<std::fs::File, CutError> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: `wide` is NUL-terminated and remains live across the Win32 call.
    let raw = unsafe {
        CreateFileW(
            wide.as_ptr(),
            desired_access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: `raw` is a valid directory handle just created by `CreateFileW`.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw.cast()) };
    let file = std::fs::File::from(handle);
    let tag = cut_core::reparse::handle_reparse_tag(&file)?;
    if tag.is_some_and(cut_core::reparse::is_name_surrogate_tag) {
        return Err(CutError::new(
            error_codes::IO,
            format!(
                "private staging directory is a link or junction: {}",
                path.display()
            ),
            "staging directory must be a plain local directory",
        ).with_suggested_action("use a private local ShellX Cut data folder without a link or junction, then retry export"));
    }
    let meta = file.metadata()?;
    if !meta.is_dir() {
        return Err(CutError::new(
            error_codes::IO,
            format!(
                "private staging path is not a directory: {}",
                path.display()
            ),
            "the private staging path is a file, not a folder",
        )
        .with_suggested_action(
            "Relaunch Cut with SHELLX_CUT_HOME set to a private local folder, then retry export.",
        ));
    }
    Ok(file)
}

/// Harden `path` with a protected DACL granting full access ONLY to the current
/// user SID, and verify the live descriptor via `GetKernelObjectSecurity`.
pub(super) fn harden_and_verify_private_dir(path: &Path) -> Result<(), CutError> {
    let user = TokenSid::user()?;
    let user_sid = user.as_psid();
    let read_access = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE;
    let handle = open_dir_handle_no_follow(path, read_access)?;
    let requested = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let mut descriptor = read_security_descriptor(handle.as_raw_handle().cast(), requested)?;
    if verify_private_user_acl(path, &mut descriptor, user_sid).is_ok() {
        return Ok(());
    }

    // Only request the rights needed to correct the existing descriptor.
    // Modify access can omit WRITE_OWNER even when the user owns the folder.
    let already_owned = descriptor_owner_is(&descriptor, user_sid)?;
    let write_access = WRITE_DAC | if already_owned { 0 } else { WRITE_OWNER };
    let writable = open_dir_handle_no_follow(path, read_access | write_access)?;
    let (volume, index, _) = cut_core::reparse::handle_identity(&handle)?;
    let (write_volume, write_index, _) = cut_core::reparse::handle_identity(&writable)?;
    if (volume, index) != (write_volume, write_index) {
        return Err(acl_error(
            path,
            "private staging directory changed before its permissions could be set",
        ));
    }
    let handle = writable;

    let sid_len = unsafe { GetLengthSid(user_sid) } as usize;
    let acl_bytes = std::mem::size_of::<ACL>() + std::mem::size_of::<ACCESS_ALLOWED_ACE>()
        - std::mem::size_of::<u32>()
        + sid_len;
    let acl_words = acl_bytes.div_ceil(4);
    let mut acl_buf = vec![0u32; acl_words];
    let acl_ptr: *mut ACL = acl_buf.as_mut_ptr().cast();

    if unsafe { InitializeAcl(acl_ptr, (acl_words * 4) as u32, ACL_REVISION) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let flags = OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE;
    if unsafe { AddAccessAllowedAceEx(acl_ptr, ACL_REVISION, flags, FILE_ALL_ACCESS, user_sid) }
        == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }

    let mut sd: SECURITY_DESCRIPTOR = unsafe { std::mem::zeroed() };
    let sd_ptr: *mut core::ffi::c_void = (&mut sd as *mut SECURITY_DESCRIPTOR).cast();
    if unsafe { InitializeSecurityDescriptor(sd_ptr, SECURITY_DESCRIPTOR_REVISION) } == 0
        || unsafe { SetSecurityDescriptorDacl(sd_ptr, 1, acl_ptr, 0) } == 0
        // `SetKernelObjectSecurity` ignores PROTECTED_DACL_SECURITY_INFORMATION:
        // the protection must be carried by the descriptor's own control bits.
        || unsafe { SetSecurityDescriptorControl(sd_ptr, SE_DACL_PROTECTED, SE_DACL_PROTECTED) }
            == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }

    let mut info_flags = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
    if !already_owned {
        if unsafe { SetSecurityDescriptorOwner(sd_ptr, user_sid, 0) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        info_flags |= OWNER_SECURITY_INFORMATION;
    }
    if unsafe { SetKernelObjectSecurity(handle.as_raw_handle().cast(), info_flags, sd_ptr) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }

    verify_handle_private_user_acl(path, handle.as_raw_handle().cast(), user_sid)
}

#[allow(dead_code)]
pub(super) fn verify_existing_private_dir(path: &Path) -> Result<(), CutError> {
    let user = TokenSid::user()?;
    let handle = open_dir_handle_no_follow(
        path,
        FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | READ_CONTROL,
    )?;
    verify_handle_private_user_acl(path, handle.as_raw_handle().cast(), user.as_psid())
}

/// True only when `path` is a file that is not a link and whose owner is the
/// current user SID or the token's default owner SID (e.g. BUILTIN\Administrators
/// for an elevated process). Any read failure answers false (the file is then kept).
pub(super) fn file_is_owned_by_current_user(path: &Path) -> bool {
    owned_by_current_user(path).unwrap_or(false)
}

fn owned_by_current_user(path: &Path) -> Result<bool, CutError> {
    let user = TokenSid::user()?;
    let default_owner = TokenSid::default_owner().ok();
    let handle = {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: `wide` is NUL-terminated and remains live across the Win32 call.
        let raw = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_READ_ATTRIBUTES | READ_CONTROL,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: `raw` is a valid handle just created by `CreateFileW`.
        std::fs::File::from(unsafe { OwnedHandle::from_raw_handle(raw.cast()) })
    };
    if cut_core::reparse::handle_reparse_tag(&handle)?.is_some() || !handle.metadata()?.is_file() {
        return Ok(false);
    }
    let raw: HANDLE = handle.as_raw_handle().cast();
    let mut needed = 0u32;
    unsafe {
        GetKernelObjectSecurity(raw, OWNER_SECURITY_INFORMATION, null_mut(), 0, &mut needed);
    }
    let err = unsafe { GetLastError() };
    if err != ERROR_INSUFFICIENT_BUFFER && err != 0 {
        return Err(std::io::Error::from_raw_os_error(err as i32).into());
    }
    let words = (needed as usize)
        .max(std::mem::size_of::<SECURITY_DESCRIPTOR>())
        .div_ceil(8);
    let mut sd_buf = vec![0u64; words];
    let sd_ptr: *mut core::ffi::c_void = sd_buf.as_mut_ptr().cast();
    if unsafe {
        GetKernelObjectSecurity(
            raw,
            OWNER_SECURITY_INFORMATION,
            sd_ptr,
            (sd_buf.len() * 8) as u32,
            &mut needed,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    let mut owner: PSID = null_mut();
    let mut owner_defaulted = 0;
    if unsafe { GetSecurityDescriptorOwner(sd_ptr, &mut owner, &mut owner_defaulted) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(!owner.is_null()
        && unsafe {
            EqualSid(owner, user.as_psid()) != 0
                || default_owner
                    .as_ref()
                    .is_some_and(|d| EqualSid(owner, d.as_psid()) != 0)
        })
}

fn read_security_descriptor(handle: HANDLE, requested: u32) -> Result<Vec<u64>, CutError> {
    let mut needed = 0u32;
    unsafe {
        GetKernelObjectSecurity(handle, requested, null_mut(), 0, &mut needed);
    }
    let err = unsafe { GetLastError() };
    if err != ERROR_INSUFFICIENT_BUFFER && err != 0 {
        return Err(std::io::Error::from_raw_os_error(err as i32).into());
    }
    let words = (needed as usize)
        .max(std::mem::size_of::<SECURITY_DESCRIPTOR>())
        .div_ceil(8);
    let mut sd_buf = vec![0u64; words];
    let sd_ptr: *mut core::ffi::c_void = sd_buf.as_mut_ptr().cast();
    if unsafe {
        GetKernelObjectSecurity(
            handle,
            requested,
            sd_ptr,
            (sd_buf.len() * 8) as u32,
            &mut needed,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }

    Ok(sd_buf)
}

fn descriptor_owner_is(descriptor: &[u64], user_sid: PSID) -> Result<bool, CutError> {
    let mut owner: PSID = null_mut();
    let mut owner_defaulted = 0;
    let sd_ptr = descriptor.as_ptr().cast_mut().cast();
    if unsafe { GetSecurityDescriptorOwner(sd_ptr, &mut owner, &mut owner_defaulted) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(!owner.is_null() && unsafe { EqualSid(owner, user_sid) } != 0)
}

fn verify_handle_private_user_acl(
    path: &Path,
    handle: HANDLE,
    user_sid: PSID,
) -> Result<(), CutError> {
    let requested = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let mut descriptor = read_security_descriptor(handle, requested)?;
    verify_private_user_acl(path, &mut descriptor, user_sid)
}

fn verify_private_user_acl(
    path: &Path,
    descriptor: &mut [u64],
    user_sid: PSID,
) -> Result<(), CutError> {
    let held = std::mem::size_of_val(descriptor);
    let sd_ptr = descriptor.as_mut_ptr().cast();
    let mut control = 0u16;
    let mut rev = 0u32;
    if unsafe { GetSecurityDescriptorControl(sd_ptr, &mut control, &mut rev) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    if (control & SE_DACL_PROTECTED) == 0 {
        return Err(acl_error(
            path,
            "private staging DACL is not protected from inherited permissions",
        ));
    }

    if !descriptor_owner_is(descriptor, user_sid)? {
        return Err(acl_error(
            path,
            "private staging directory owner is not the current user",
        ));
    }

    let mut dacl_present = 0;
    let mut dacl_defaulted = 0;
    let mut dacl: *mut ACL = null_mut();
    if unsafe {
        GetSecurityDescriptorDacl(sd_ptr, &mut dacl_present, &mut dacl, &mut dacl_defaulted)
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    if dacl_present == 0 || dacl.is_null() {
        return Err(acl_error(path, "private staging directory lacks a DACL"));
    }

    // The DACL pointer lies in `descriptor`; what is left of that buffer from
    // there on bounds the ACL and every entry in it.
    let room = (dacl as usize)
        .checked_sub(sd_ptr as usize)
        .and_then(|offset| held.checked_sub(offset))
        .unwrap_or(0);
    let Some(aces) = (unsafe { bounded_aces(dacl, room) }) else {
        return Err(acl_error(
            path,
            "private staging ACL has a malformed list or entry",
        ));
    };
    let &[ace_raw] = aces.as_slice() else {
        return Err(acl_error(
            path,
            &format!(
                "expected exactly 1 current-user ACE in staging ACL, found {}",
                aces.len()
            ),
        ));
    };
    let Some((ace, ace_sid)) = (unsafe { read_allow_ace(ace_raw) }) else {
        return Err(acl_error(
            path,
            "private staging ACL sole ACE is not an allow entry",
        ));
    };
    if ace.Mask != FILE_ALL_ACCESS
        || u32::from(ace.Header.AceFlags) != (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE)
    {
        return Err(acl_error(
            path,
            "private staging ACL must grant the owner full access inherited by files and folders",
        ));
    }
    if unsafe { EqualSid(ace_sid, user_sid) } == 0 {
        return Err(acl_error(
            path,
            "private staging ACL grants access to another principal",
        ));
    }
    Ok(())
}

fn acl_error(path: &Path, cause: &str) -> CutError {
    CutError::new(
        error_codes::IO,
        format!(
            "private export staging directory is not private: {}",
            path.display()
        ),
        cause,
    )
    .with_suggested_action(
        "use a ShellX Cut data folder private to this Windows account, then retry export",
    )
}

#[cfg(test)]
mod tests;
