//! Require the native worker to have been launched by this Cut executable.
//! This is provenance for the private pipe protocol, not an OS account boundary.

use std::ffi::c_void;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, STILL_ACTIVE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

use crate::{StoreError, StoreKey, StoreResult};

fn parent_pid() -> StoreResult<u32> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(StoreError::Denied);
    }
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = None;
    if unsafe { Process32FirstW(snapshot, &mut entry) } != 0 {
        loop {
            if entry.th32ProcessID == std::process::id() {
                found = Some(entry.th32ParentProcessID);
                break;
            }
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            if unsafe { Process32NextW(snapshot, &mut entry) } == 0 {
                break;
            }
        }
    }
    unsafe { CloseHandle(snapshot) };
    found.filter(|pid| *pid != 0).ok_or(StoreError::Denied)
}

fn image_path(process: *mut c_void) -> StoreResult<String> {
    // The Windows maximum extended path is below this bound. A truncated path
    // is rejected instead of compared with a possibly matching prefix.
    let mut path = vec![0u16; 32768];
    let mut length = path.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length) } == 0
        || length == 0
        || length as usize >= path.len()
    {
        return Err(StoreError::Denied);
    }
    let path = String::from_utf16(&path[..length as usize]).map_err(|_| StoreError::Denied)?;
    let canonical = PathBuf::from(path)
        .canonicalize()
        .map_err(|_| StoreError::Denied)?;
    Ok(canonical.to_string_lossy().to_lowercase())
}

pub(crate) fn verify_worker_parent(key: &StoreKey) -> StoreResult<()> {
    key.validate()?;
    let before = parent_pid()?;
    let parent = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, before) };
    if parent.is_null() {
        return Err(StoreError::Denied);
    }
    let parent = unsafe { OwnedHandle::from_raw_handle(parent) };
    let mut exit_code = 0;
    if unsafe {
        GetExitCodeProcess(
            std::os::windows::io::AsRawHandle::as_raw_handle(&parent),
            &mut exit_code,
        )
    } == 0
        || exit_code != STILL_ACTIVE as u32
    {
        return Err(StoreError::Denied);
    }
    let own_path = image_path(unsafe { GetCurrentProcess() })?;
    let parent_path = image_path(std::os::windows::io::AsRawHandle::as_raw_handle(&parent))?;
    if own_path != parent_path || parent_pid()? != before {
        return Err(StoreError::Denied);
    }
    Ok(())
}
