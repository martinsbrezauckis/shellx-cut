//! Authenticate the process that supplied a hidden-worker request before any
//! Keychain access. A signed executable path alone is insufficient here.
use super::{
    acl::{trusted_paths, TEAM_ID},
    OwnedRef,
};
use crate::{StoreError, StoreKey, StoreResult};
use core_foundation_sys::base::kCFAllocatorDefault;
use core_foundation_sys::dictionary::{
    kCFTypeDictionaryKeyCallBacks, kCFTypeDictionaryValueCallBacks, CFDictionaryCreate,
};
use core_foundation_sys::number::{kCFNumberSInt32Type, CFNumberCreate};
use core_foundation_sys::string::{kCFStringEncodingUTF8, CFStringCreateWithCString};
use security_framework_sys::code_signing::{
    kSecCSNoNetworkAccess, kSecCSStrictValidate, kSecGuestAttributePid, SecCodeCheckValidity,
    SecCodeCopyGuestWithAttributes, SecRequirementCreateWithString,
};
use std::ffi::{c_void, CStr, CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr;

pub(super) fn verify_worker_parent(key: &StoreKey) -> StoreResult<()> {
    if key.is_test() {
        return Err(StoreError::UnsafeProfile);
    }
    let pid = unsafe { libc::getppid() };
    if pid <= 1 {
        return Err(StoreError::Denied);
    }
    let own_exe = std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .map_err(|_| StoreError::Denied)?;
    if parent_path(pid)? != own_exe {
        return Err(StoreError::Denied);
    }
    if !key.is_test() {
        // This verifies the actual installed bundle and both exact trusted ACL
        // applications. The running parent is checked separately below.
        trusted_paths(key).map_err(|_| StoreError::Denied)?;
        let identifier = match own_exe.file_name().and_then(|name| name.to_str()) {
            Some("cutd") => "cutd",
            Some("shellx-cut") => "lv.shellx.cut",
            _ => return Err(StoreError::Denied),
        };
        verify_running_signature(pid, identifier)?;
    }
    if unsafe { libc::getppid() } != pid || parent_path(pid)? != own_exe {
        return Err(StoreError::Denied);
    }
    Ok(())
}

fn parent_path(pid: libc::pid_t) -> StoreResult<PathBuf> {
    let mut buffer = [0u8; 4096];
    let length =
        unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    if length <= 0 {
        return Err(StoreError::Denied);
    }
    if usize::try_from(length).map_err(|_| StoreError::Denied)? > buffer.len() {
        return Err(StoreError::Denied);
    }
    let path = CStr::from_bytes_until_nul(&buffer).map_err(|_| StoreError::Denied)?;
    PathBuf::from(OsStr::from_bytes(path.to_bytes()))
        .canonicalize()
        .map_err(|_| StoreError::Denied)
}

fn verify_running_signature(pid: libc::pid_t, identifier: &str) -> StoreResult<()> {
    let number = OwnedRef(unsafe {
        CFNumberCreate(
            kCFAllocatorDefault,
            kCFNumberSInt32Type,
            (&pid as *const libc::pid_t).cast(),
        )
        .cast()
    });
    if number.0.is_null() {
        return Err(StoreError::Denied);
    }
    let key = unsafe { kSecGuestAttributePid };
    if key.is_null() {
        return Err(StoreError::Denied);
    }
    let keys = [key.cast::<c_void>()];
    let values = [number.0.cast::<c_void>()];
    let attrs = OwnedRef(unsafe {
        CFDictionaryCreate(
            kCFAllocatorDefault,
            keys.as_ptr(),
            values.as_ptr(),
            1,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        )
        .cast()
    });
    if attrs.0.is_null() {
        return Err(StoreError::Denied);
    }
    let mut code = ptr::null_mut();
    let status =
        unsafe { SecCodeCopyGuestWithAttributes(ptr::null_mut(), attrs.0.cast(), 0, &mut code) };
    if status != 0 || code.is_null() {
        return Err(StoreError::Denied);
    }
    let code = OwnedRef(code.cast());
    let text = CString::new(format!(
        "identifier \"{identifier}\" and anchor apple generic and certificate leaf[subject.OU] = \"{TEAM_ID}\""
    ))
    .map_err(|_| StoreError::Denied)?;
    let text = OwnedRef(unsafe {
        CFStringCreateWithCString(kCFAllocatorDefault, text.as_ptr(), kCFStringEncodingUTF8).cast()
    });
    if text.0.is_null() {
        return Err(StoreError::Denied);
    }
    let mut requirement = ptr::null_mut();
    let status = unsafe { SecRequirementCreateWithString(text.0.cast(), 0, &mut requirement) };
    if status != 0 || requirement.is_null() {
        return Err(StoreError::Denied);
    }
    let requirement = OwnedRef(requirement.cast());
    let status = unsafe {
        SecCodeCheckValidity(
            code.0.cast_mut().cast(),
            kSecCSStrictValidate | kSecCSNoNetworkAccess,
            requirement.0.cast_mut().cast(),
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(StoreError::Denied)
    }
}
