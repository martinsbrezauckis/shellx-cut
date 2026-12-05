//! Production Keychain path is the OS account's local login Keychain.
use super::{map_status, OwnedRef};
use crate::{StoreError, StoreResult};
use security_framework_sys::keychain::SecKeychainCopyDefault;
use std::ffi::{c_char, CStr, OsStr};
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::ptr;

#[link(name = "Security", kind = "framework")]
extern "C" {
    fn SecKeychainGetPath(
        keychain: security_framework_sys::base::SecKeychainRef,
        len: *mut u32,
        path: *mut c_char,
    ) -> i32;
}

pub(super) fn default_login_keychain() -> StoreResult<OwnedRef> {
    let mut raw = ptr::null_mut();
    let code = unsafe { SecKeychainCopyDefault(&mut raw) };
    if code != 0 {
        return Err(map_status(code));
    }
    if raw.is_null() {
        return Err(StoreError::Unavailable);
    }
    let owned = OwnedRef(raw.cast());
    let mut buffer = [0u8; 4096];
    let mut length = buffer.len() as u32;
    let code = unsafe { SecKeychainGetPath(raw, &mut length, buffer.as_mut_ptr().cast()) };
    if code != 0 {
        return Err(map_status(code));
    }
    let bytes = buffer
        .get(..usize::try_from(length).map_err(|_| StoreError::Unavailable)?)
        .ok_or(StoreError::Unavailable)?;
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    let path = Path::new(OsStr::from_bytes(&bytes[..end]));
    let home = account_home()?;
    let keychains = home.join("Library/Keychains");
    let expected_parent = keychains
        .canonicalize()
        .map_err(|_| StoreError::Unavailable)?;
    if expected_parent != keychains || path.parent() != Some(keychains.as_path()) {
        return Err(StoreError::Unavailable);
    }
    match path.file_name() {
        Some(name) if name == "login.keychain-db" || name == "login.keychain" => {}
        _ => return Err(StoreError::Unavailable),
    }
    let meta = std::fs::symlink_metadata(path).map_err(|_| StoreError::Unavailable)?;
    if !meta.file_type().is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.nlink() != 1
        || path.canonicalize().map_err(|_| StoreError::Unavailable)? != path
    {
        return Err(StoreError::Unavailable);
    }
    Ok(owned)
}

fn account_home() -> StoreResult<PathBuf> {
    let uid = unsafe { libc::geteuid() };
    let mut passwd = MaybeUninit::<libc::passwd>::uninit();
    let mut result = ptr::null_mut();
    let mut buffer = [0u8; 16384];
    let status = unsafe {
        libc::getpwuid_r(
            uid,
            passwd.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        )
    };
    if status != 0 || result.is_null() {
        return Err(StoreError::Unavailable);
    }
    let passwd = unsafe { passwd.assume_init() };
    if passwd.pw_dir.is_null() {
        return Err(StoreError::Unavailable);
    }
    let raw = unsafe { CStr::from_ptr(passwd.pw_dir) };
    let home = PathBuf::from(OsStr::from_bytes(raw.to_bytes()));
    if !home.is_absolute() {
        return Err(StoreError::Unavailable);
    }
    home.canonicalize().map_err(|_| StoreError::Unavailable)
}
