//! Windows metadata files: explicit current-user ACL, no reparse points.

#[path = "windows_acl.rs"]
mod acl;

use std::io::{Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND,
    ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, CreateFileW, MoveFileExW, ReplaceFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, MOVEFILE_WRITE_THROUGH, OPEN_ALWAYS, READ_CONTROL,
};

use crate::{StoreError, StoreResult};
use acl::{open_and_check, open_and_check_home, validate_handle, wide, PrivateDescriptor, UserSid};

const MAX_POLICY_BYTES: u64 = 4096;
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

fn map_error() -> StoreError {
    match unsafe { GetLastError() } {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => StoreError::Missing,
        ERROR_ACCESS_DENIED => StoreError::Denied,
        ERROR_SHARING_VIOLATION => StoreError::Busy,
        _ => StoreError::Io,
    }
}

pub(crate) fn ensure_private_dir(path: &Path) -> StoreResult<()> {
    let user = UserSid::current()?;
    let descriptor = PrivateDescriptor::new(&user)?;
    let attrs = descriptor.attributes();
    let path_wide = wide(path);
    let created = unsafe { CreateDirectoryW(path_wide.as_ptr(), &attrs) };
    if created == 0 && unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
        return Err(map_error());
    }
    let _handle = open_and_check(path, true, &user)?;
    Ok(())
}

pub(crate) fn ensure_private_home(path: &Path) -> StoreResult<()> {
    let user = UserSid::current()?;
    let parent = path.parent().ok_or(StoreError::UnsafeProfile)?;
    let _parent = open_and_check_home(parent, &user)?;
    let descriptor = PrivateDescriptor::new(&user)?;
    let attrs = descriptor.attributes();
    let path_wide = wide(path);
    let created = unsafe { CreateDirectoryW(path_wide.as_ptr(), &attrs) };
    if created == 0 {
        if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
            return Err(map_error());
        }
        // A legacy state home may inherit standard SYSTEM/Admin access. It is
        // safe only when no other account can modify it or delete children.
        let _existing = open_and_check_home(path, &user)?;
    } else {
        let _new = open_and_check(path, true, &user)?;
    }
    Ok(())
}

pub(crate) fn read_private(path: &Path) -> StoreResult<Option<Vec<u8>>> {
    let parent = path.parent().ok_or(StoreError::UnsafeProfile)?;
    let user = UserSid::current()?;
    let _dir = open_and_check(parent, true, &user)?;
    let handle = match open_and_check(path, false, &user) {
        Ok(handle) => handle,
        Err(StoreError::Missing) => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut file = std::fs::File::from(handle);
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(MAX_POLICY_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| StoreError::Io)?;
    if bytes.len() as u64 > MAX_POLICY_BYTES {
        return Err(StoreError::Corrupt);
    }
    Ok(Some(bytes))
}

pub(crate) fn open_lock(path: &Path) -> StoreResult<std::fs::File> {
    let parent = path.parent().ok_or(StoreError::UnsafeProfile)?;
    let user = UserSid::current()?;
    let _dir = open_and_check(parent, true, &user)?;
    let descriptor = PrivateDescriptor::new(&user)?;
    let attrs = descriptor.attributes();
    let path_wide = wide(path);
    let handle = unsafe {
        CreateFileW(
            path_wide.as_ptr(),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            &attrs,
            OPEN_ALWAYS,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_ATTRIBUTE_NORMAL,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(map_error());
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    validate_handle(handle.as_raw_handle(), false, &user)?;
    Ok(std::fs::File::from(handle))
}

pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> StoreResult<()> {
    if bytes.len() as u64 > MAX_POLICY_BYTES {
        return Err(StoreError::Corrupt);
    }
    let parent = path.parent().ok_or(StoreError::UnsafeProfile)?;
    let user = UserSid::current()?;
    let _dir = open_and_check(parent, true, &user)?;
    match open_and_check(path, false, &user) {
        Ok(_) | Err(StoreError::Missing) => {}
        Err(error) => return Err(error),
    }
    let descriptor = PrivateDescriptor::new(&user)?;
    let attrs = descriptor.attributes();
    let name = path.file_name().ok_or(StoreError::UnsafeProfile)?;
    let temp_name = format!(
        ".{}.{}-{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    );
    let temp = parent.join(temp_name);
    let temp_wide = wide(&temp);
    let handle = unsafe {
        CreateFileW(
            temp_wide.as_ptr(),
            FILE_GENERIC_WRITE,
            0,
            &attrs,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(map_error());
    }
    let result = (|| {
        let mut file = unsafe { std::fs::File::from_raw_handle(handle) };
        file.write_all(bytes).map_err(|_| StoreError::Io)?;
        file.sync_all().map_err(|_| StoreError::Io)?;
        drop(file);
        let path_wide = wide(path);
        match open_and_check(path, false, &user) {
            Ok(_) => {
                if unsafe {
                    ReplaceFileW(
                        path_wide.as_ptr(),
                        temp_wide.as_ptr(),
                        ptr::null(),
                        0,
                        ptr::null(),
                        ptr::null(),
                    )
                } == 0
                {
                    return Err(map_error());
                }
            }
            Err(StoreError::Missing) => {
                if unsafe {
                    MoveFileExW(
                        temp_wide.as_ptr(),
                        path_wide.as_ptr(),
                        MOVEFILE_WRITE_THROUGH,
                    )
                } == 0
                {
                    return Err(map_error());
                }
            }
            Err(error) => return Err(error),
        }
        let _verified = open_and_check(path, false, &user)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}
