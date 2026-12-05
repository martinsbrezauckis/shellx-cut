//! Windows Credential Manager storage for one exact Cut credential target.

use std::ffi::c_void;
use std::ptr;
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_ACCESS_DENIED, ERROR_BUSY, ERROR_CANCELLED, ERROR_NOT_FOUND,
    ERROR_NOT_LOGGED_ON, ERROR_NO_SUCH_LOGON_SESSION, ERROR_TIMEOUT,
};
use windows_sys::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_MAX_CREDENTIAL_BLOB_SIZE,
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
};
use zeroize::{Zeroize, Zeroizing};

use crate::{SecretRecord, StoreError, StoreKey, StoreResult};

#[path = "windows_parent.rs"]
mod parent;
pub(crate) use parent::verify_worker_parent;

// Generic targets are matched case-insensitively. StoreKey supplies a versioned,
// fixed-format account identifier, so no user-controlled wildcard is accepted.
fn target(key: &StoreKey) -> StoreResult<Vec<u16>> {
    key.validate()?;
    let service = key.service();
    let account = key.account();
    Ok(format!("ShellXCut:{service}:{account}")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect())
}

fn last_error() -> StoreError {
    // Error codes are intentionally not interpolated into user-facing errors or
    // logs; this function never includes a credential name or value.
    match unsafe { GetLastError() } {
        ERROR_NOT_FOUND => StoreError::Missing,
        ERROR_ACCESS_DENIED => StoreError::Denied,
        ERROR_NO_SUCH_LOGON_SESSION | ERROR_NOT_LOGGED_ON => StoreError::Locked,
        ERROR_CANCELLED => StoreError::Denied,
        ERROR_TIMEOUT => StoreError::Timeout,
        ERROR_BUSY => StoreError::Busy,
        _ => StoreError::Io,
    }
}

pub(crate) fn read(key: &StoreKey) -> StoreResult<SecretRecord> {
    let name = target(key)?;
    let mut raw = ptr::null_mut();
    if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) } == 0 {
        return Err(last_error());
    }
    if raw.is_null() {
        return Err(StoreError::Io);
    }
    let result = unsafe {
        let credential: &mut CREDENTIALW = &mut *raw;
        if credential.CredentialBlobSize == 0
            || credential.CredentialBlobSize > CRED_MAX_CREDENTIAL_BLOB_SIZE
            || credential.CredentialBlob.is_null()
            || credential.Type != CRED_TYPE_GENERIC
            || credential.Persist != CRED_PERSIST_LOCAL_MACHINE
        {
            Err(StoreError::Corrupt)
        } else {
            let blob = std::slice::from_raw_parts_mut(
                credential.CredentialBlob,
                credential.CredentialBlobSize as usize,
            );
            let decoded = SecretRecord::decode(blob);
            blob.zeroize();
            decoded
        }
    };
    unsafe { CredFree(raw.cast::<c_void>()) };
    result
}

pub(crate) fn write(key: &StoreKey, record: &SecretRecord) -> StoreResult<()> {
    let mut name = target(key)?;
    let mut blob = Zeroizing::new(record.encode());
    if blob.is_empty() || blob.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
        return Err(StoreError::Corrupt);
    }
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: name.as_mut_ptr(),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // One Credential Manager write atomically replaces the whole versioned
    // token-plus-generation record. Only a successful native write is reported.
    let written = unsafe { CredWriteW(&credential, 0) };
    let error = if written == 0 {
        Some(last_error())
    } else {
        None
    };
    match error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

pub(crate) fn delete(key: &StoreKey) -> StoreResult<()> {
    let name = target(key)?;
    if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        return Err(last_error());
    }
    Ok(())
}
