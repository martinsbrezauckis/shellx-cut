//! Bind the desktop-owned engine listener and report its bound address and instance.

use std::io::Write;
use std::net::SocketAddr;
use std::sync::{Mutex, OnceLock};

const PORT_PIPE_ENV: &str = "SHELLX_CUT_DESKTOP_PORT_PIPE";
const PORT_FALLBACK_ENV: &str = "SHELLX_CUT_DESKTOP_PORT_FALLBACK";
const PORT_RETRY_ENV: &str = "SHELLX_CUT_DESKTOP_PORT_RETRY";

static REPORT_PIPE: OnceLock<Mutex<Option<std::fs::File>>> = OnceLock::new();

#[derive(Debug)]
struct DesktopPortCollision;

impl std::fmt::Display for DesktopPortCollision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Local connection is busy; the desktop will try another.")
    }
}

impl std::error::Error for DesktopPortCollision {}

/// Take ownership of the optional desktop port-report pipe before workers or
/// child tools start, and mark it non-inheritable so grandchildren never hold it.
pub(crate) fn initialize() {
    let pipe = take_report_pipe();
    let _ = REPORT_PIPE.set(Mutex::new(pipe));
}

fn take_report_pipe() -> Option<std::fs::File> {
    let descriptor = std::env::var(PORT_PIPE_ENV).ok();
    std::env::remove_var(PORT_PIPE_ENV);
    #[cfg(unix)]
    {
        use std::os::fd::FromRawFd;
        let fd = descriptor?.parse::<i32>().ok().filter(|fd| *fd >= 3)?;
        let mut info = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: validating an inherited fd with fstat before wrapping it.
        if unsafe { libc::fstat(fd, info.as_mut_ptr()) } != 0 {
            return None;
        }
        let info = unsafe { info.assume_init() };
        if info.st_mode & libc::S_IFMT != libc::S_IFIFO {
            return None;
        }
        // SAFETY: standard fcntl FD_CLOEXEC so cutd children never inherit the pipe.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags >= 0 {
            let _ = unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
        }
        // SAFETY: the desktop shell transferred ownership of this pipe write end to cutd.
        Some(unsafe { std::fs::File::from_raw_fd(fd) })
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::Foundation::SetHandleInformation;
        use windows_sys::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE};
        let raw = descriptor?.parse::<usize>().ok()?;
        if raw == 0 || raw == usize::MAX {
            return None;
        }
        let handle = raw as *mut std::ffi::c_void;
        // SAFETY: validating an inherited handle before wrapping it.
        if unsafe { GetFileType(handle) } != FILE_TYPE_PIPE {
            return None;
        }
        // SAFETY: clear inheritable flag so cutd children never inherit the pipe.
        unsafe { SetHandleInformation(handle, 1, 0) };
        // SAFETY: the desktop shell transferred ownership of this pipe write end to cutd.
        Some(unsafe { std::fs::File::from_raw_handle(handle) })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = descriptor;
        None
    }
}

fn fallback_addr(requested: &str) -> String {
    requested
        .parse::<SocketAddr>()
        .map(|addr| SocketAddr::new(addr.ip(), 0).to_string())
        .unwrap_or_else(|_| "127.0.0.1:0".to_string())
}

pub(crate) async fn bind(addr: &str) -> anyhow::Result<(tokio::net::TcpListener, String)> {
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Err(error)
            if error.kind() == std::io::ErrorKind::AddrInUse
                && std::env::var_os(PORT_FALLBACK_ENV).as_deref()
                    == Some(std::ffi::OsStr::new("1")) =>
        {
            tokio::net::TcpListener::bind(fallback_addr(addr)).await?
        }
        Err(error)
            if error.kind() == std::io::ErrorKind::AddrInUse
                && std::env::var_os(PORT_RETRY_ENV).as_deref()
                    == Some(std::ffi::OsStr::new("1")) =>
        {
            return Err(DesktopPortCollision.into());
        }
        result => result?,
    };
    let bound = listener
        .local_addr()
        .map(|local| local.to_string())
        .unwrap_or_else(|_| addr.to_string());
    Ok((listener, bound))
}

pub(crate) fn report_bound(bound: &str, instance: &str) {
    let Some(slot) = REPORT_PIPE.get() else {
        return;
    };
    let mut guard = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(mut pipe) = guard.take() else {
        return;
    };
    let payload = format!("{bound}\n{instance}\n");
    let _ = pipe.write_all(payload.as_bytes());
    let _ = pipe.flush();
}

pub(crate) fn exit_after(result: anyhow::Result<()>) {
    if let Err(error) = result {
        eprintln!("Error: {error:?}");
        std::process::exit(if error.is::<DesktopPortCollision>() {
            75
        } else if error.is::<HomeBusy>() {
            76
        } else {
            1
        });
    }
}

#[derive(Debug)]
struct HomeBusy;

impl std::fmt::Display for HomeBusy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Close any other copy of Cut and retry opening this data folder.")
    }
}

impl std::error::Error for HomeBusy {}

/// The desktop owns the advertised socket. Only the private port-report
/// channel can opt a child into using a separate transport behind it.
pub(crate) fn public_addr() -> Option<String> {
    REPORT_PIPE.get()?.lock().ok()?.as_ref()?;
    let addr = std::env::var("SHELLX_CUT_DESKTOP_PUBLIC_ADDR").ok()?;
    let socket = addr.parse::<std::net::SocketAddrV4>().ok()?;
    (*socket.ip() == std::net::Ipv4Addr::LOCALHOST && socket.port() != 0).then_some(addr)
}

/// Only a successful exclusive lock acquisition creates this guard.
pub(crate) struct HomeLock {
    _file: std::fs::File,
}

/// Keep this handle through runtime teardown. Never unlink the lock file:
/// another process could otherwise lock a different inode in the same home.
pub(crate) fn claim_home() -> anyhow::Result<HomeLock> {
    let home = crate::userdata::shellx_cut_home()
        .ok_or_else(|| anyhow::anyhow!("Cut needs a data folder."))?;
    crate::userdata::create_private_state_home_at(&home)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    }
    let file = options.open(home.join("engine.lock"))?;
    if !file.metadata()?.is_file() {
        anyhow::bail!("Cut could not lock its data folder.");
    }
    match file.try_lock() {
        Ok(()) => (),
        Err(std::fs::TryLockError::WouldBlock) => return Err(HomeBusy.into()),
        Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
    }
    // A listener at a recorded address says nothing about who holds
    // this home. Only the local run identity can identify a legacy writer.
    let lock = HomeLock { _file: file };
    if crate::engine_lifeline::previous_engine_active(&lock) {
        return Err(HomeBusy.into());
    }
    Ok(lock)
}
