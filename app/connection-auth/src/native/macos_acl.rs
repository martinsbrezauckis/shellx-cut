//! Exact trusted-app ACL inputs for the file-based login Keychain item.
use super::{map_status, OwnedRef};
use crate::{StoreError, StoreKey, StoreResult};
use core_foundation_sys::base::{kCFAllocatorDefault, CFTypeRef};
use core_foundation_sys::string::{kCFStringEncodingUTF8, CFStringCreateWithCString};
use core_foundation_sys::url::CFURLCreateFromFileSystemRepresentation;
use security_framework_sys::code_signing::{
    kSecCSNoNetworkAccess, kSecCSStrictValidate, SecRequirementCreateWithString,
    SecStaticCodeCheckValidity, SecStaticCodeCreateWithPath,
};
use std::ffi::{c_char, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;

// Matches scripts/lib/macos-release-notarization.sh and tauri.conf.json.
pub(super) const TEAM_ID: &str = "4M329JW6R4";

#[link(name = "Security", kind = "framework")]
extern "C" {
    fn SecTrustedApplicationCreateFromPath(path: *const c_char, out: *mut CFTypeRef) -> i32;
}

pub(super) fn trusted_application(path: &Path) -> StoreResult<OwnedRef> {
    let bytes = CString::new(path.as_os_str().as_bytes()).map_err(|_| StoreError::Unavailable)?;
    let mut raw = ptr::null();
    let code = unsafe { SecTrustedApplicationCreateFromPath(bytes.as_ptr(), &mut raw) };
    if code != 0 {
        return Err(map_status(code));
    }
    if raw.is_null() {
        return Err(StoreError::Unavailable);
    }
    Ok(OwnedRef(raw))
}

pub(super) fn trusted_paths(key: &StoreKey) -> StoreResult<Vec<PathBuf>> {
    let caller = std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .map_err(|_| StoreError::Unavailable)?;
    if key.is_test() {
        return Ok(vec![caller]);
    }
    let parent = caller.parent().ok_or(StoreError::Unavailable)?;
    let contents = parent.parent().ok_or(StoreError::Unavailable)?;
    let bundle = contents.parent().ok_or(StoreError::Unavailable)?;
    if parent.file_name().is_none_or(|name| name != "MacOS")
        || contents.file_name().is_none_or(|name| name != "Contents")
        || bundle
            .file_name()
            .is_none_or(|name| name != "ShellX Cut.app")
        || !["cutd", "shellx-cut"]
            .iter()
            .any(|name| caller.file_name().is_some_and(|file| file == *name))
    {
        return Err(StoreError::Unavailable);
    }
    let shell = parent
        .join("shellx-cut")
        .canonicalize()
        .map_err(|_| StoreError::Unavailable)?;
    let engine = parent
        .join("cutd")
        .canonicalize()
        .map_err(|_| StoreError::Unavailable)?;
    if shell.parent() != Some(parent) || engine.parent() != Some(parent) {
        return Err(StoreError::Unavailable);
    }
    signed_by_cut(&shell, "lv.shellx.cut")?;
    signed_by_cut(&engine, "cutd")?;
    signed_by_cut(bundle, "lv.shellx.cut")?;
    Ok(vec![shell, engine])
}

fn signed_by_cut(path: &Path, identifier: &str) -> StoreResult<()> {
    let path_bytes = path.as_os_str().as_bytes();
    let url = OwnedRef(unsafe {
        CFURLCreateFromFileSystemRepresentation(
            kCFAllocatorDefault,
            path_bytes.as_ptr(),
            path_bytes.len() as isize,
            u8::from(path.is_dir()),
        )
        .cast()
    });
    if url.0.is_null() {
        return Err(StoreError::Unavailable);
    }
    let mut code = ptr::null_mut();
    let status = unsafe { SecStaticCodeCreateWithPath(url.0.cast(), 0, &mut code) };
    if status != 0 {
        return Err(StoreError::Unavailable);
    }
    let code = OwnedRef(code.cast());
    let requirement_text = CString::new(format!(
        "identifier \"{identifier}\" and anchor apple generic and certificate leaf[subject.OU] = \"{TEAM_ID}\""
    ))
    .map_err(|_| StoreError::Unavailable)?;
    let requirement_string = OwnedRef(unsafe {
        CFStringCreateWithCString(
            kCFAllocatorDefault,
            requirement_text.as_ptr(),
            kCFStringEncodingUTF8,
        )
        .cast()
    });
    if requirement_string.0.is_null() {
        return Err(StoreError::Unavailable);
    }
    let mut requirement = ptr::null_mut();
    let status =
        unsafe { SecRequirementCreateWithString(requirement_string.0.cast(), 0, &mut requirement) };
    if status != 0 {
        return Err(StoreError::Unavailable);
    }
    let requirement = OwnedRef(requirement.cast());
    let status = unsafe {
        SecStaticCodeCheckValidity(
            code.0.cast_mut().cast(),
            kSecCSStrictValidate | kSecCSNoNetworkAccess,
            requirement.0.cast_mut().cast(),
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(StoreError::Unavailable)
    }
}
