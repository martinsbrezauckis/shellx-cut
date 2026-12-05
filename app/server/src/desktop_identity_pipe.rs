//! Consume the one-use desktop identity channel before starting any workers.
#[path = "desktop_identity_pipe/read_deadline.rs"]
mod read_deadline;

const PIPE_ENV: &str = "SHELLX_CUT_DESKTOP_RELAY_PIPE";

pub fn read_identity() -> Option<String> {
    let descriptor = std::env::var(PIPE_ENV).ok();
    std::env::remove_var(PIPE_ENV);
    #[cfg(unix)]
    let mut pipe = {
        use std::os::fd::FromRawFd;
        let fd = descriptor?.parse::<i32>().ok().filter(|fd| *fd >= 3)?;
        // Reject stale, closed, or non-pipe descriptors without taking ownership.
        let mut info = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe { libc::fstat(fd, info.as_mut_ptr()) } != 0 {
            return None;
        }
        let info = unsafe { info.assume_init() };
        if info.st_mode & libc::S_IFMT != libc::S_IFIFO {
            return None;
        }
        // SAFETY: the launcher transfers ownership of this pipe to cutd.
        unsafe { std::fs::File::from_raw_fd(fd) }
    };
    #[cfg(windows)]
    let mut pipe = {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE};
        use windows_sys::Win32::System::Console::{GetStdHandle, SetStdHandle, STD_INPUT_HANDLE};
        let raw = descriptor?.parse::<usize>().ok()?;
        if raw == 0 || raw == usize::MAX {
            return None;
        }
        let handle = raw as *mut std::ffi::c_void;
        if unsafe { GetFileType(handle) } != FILE_TYPE_PIPE {
            return None;
        }
        // SAFETY: the launcher transfers ownership of this validated pipe.
        let pipe = unsafe { std::fs::File::from_raw_handle(handle) };
        // The Windows launcher uses stdin for this one-use pipe. Closing an
        // owned handle does not clear the standard-handle slot. Detach it
        // before closing it so child spawns cannot inherit a stale handle.
        // SAFETY: startup has no workers yet, and we only clear this pipe.
        if unsafe { GetStdHandle(STD_INPUT_HANDLE) } == handle
            && unsafe { SetStdHandle(STD_INPUT_HANDLE, std::ptr::null_mut()) } == 0
        {
            return None;
        }
        pipe
    };
    read_deadline::read_payload(&mut pipe)
}
