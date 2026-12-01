//! A forced desktop exit does not end its engine immediately: the engine
//! finishes the take first. Observe that process; never stop or signal it.
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static WAITING: AtomicBool = AtomicBool::new(false);
const SAVE_BUDGET: Duration = Duration::from_secs(15 * 60 + 15);

pub(crate) fn waiting() -> bool {
    WAITING.load(Ordering::SeqCst)
}

pub(crate) struct Waiting;
impl Waiting {
    pub(crate) fn begin() -> Self {
        WAITING.store(true, Ordering::SeqCst);
        Self
    }
}
impl Drop for Waiting {
    fn drop(&mut self) {
        WAITING.store(false, Ordering::SeqCst);
    }
}

/// True means that a previous desktop engine was waited for, or exited
/// during the probe: select again, never navigate to that old origin.
pub(crate) fn wait_if_orphaned(addr: &str, raw: &str) -> Result<bool, String> {
    // Only the same engine that wrote this home's discovery record may supply
    // process facts. Version coherence is checked by the normal adopt path.
    let version = crate::update_identity::engine_version_from_http(raw)?;
    crate::update_identity::require_coherent_versions(env!("CARGO_PKG_VERSION"), &version)?;
    crate::update_identity::require_same_instance(
        crate::engine_stop::recorded_instance_for(addr).as_deref(),
        crate::update_identity::engine_instance_from_http(raw).as_deref(),
    )?;
    let body = raw
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .unwrap_or("");
    let info: serde_json::Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    let parent = match info.get("desktop_parent_pid") {
        Some(serde_json::Value::Null) => return Ok(false), // standalone engine
        Some(value) => valid_pid(value.as_u64().ok_or_else(observation_error)?)?,
        // Older engines cannot distinguish a saving desktop from a standalone
        // server. Keep the status page until they stop or explain the wait.
        None => return Err(crate::ENGINE_HANDOVER_BUSY.into()),
    };
    if parent == std::process::id() {
        return Err("This ShellX Cut window already owns the running engine. Close this window and open ShellX Cut again.".into());
    }
    if let Some(process) = Process::open(parent)? {
        if !process.exited()? {
            return Err("Another ShellX Cut window is still open. Use that window, or close it and open ShellX Cut again. Its recording was left untouched.".into());
        }
    }
    let pid = valid_pid(info.get("process_id").and_then(serde_json::Value::as_u64)
        .ok_or("The previous ShellX Cut engine did not report its process. Wait for it to finish saving, then open ShellX Cut again.")?)?;
    let Some(process) = Process::open(pid)? else {
        return Ok(true);
    };
    eprintln!("[shellx-cut] finishing previous desktop recording: waiting for engine {pid}");
    let _waiting = Waiting::begin();
    wait_until_exit(|| process.exited(), SAVE_BUDGET)?;
    eprintln!("[shellx-cut] previous desktop engine {pid} finished; starting cleanly");
    Ok(true)
}

fn valid_pid(pid: u64) -> Result<u32, String> {
    if pid == 0 || pid > i32::MAX as u64 {
        return Err("The previous ShellX Cut process could not be identified. Wait for it to finish saving, then open ShellX Cut again.".into());
    }
    Ok(pid as u32)
}

fn wait_until_exit(
    mut exited: impl FnMut() -> Result<bool, String>,
    budget: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + budget;
    while !exited()? {
        if Instant::now() >= deadline {
            return Err("The previous recording is still being saved. Its engine was left running to protect the recording. Wait for saving to finish, then close this window and open ShellX Cut again.".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

struct Process {
    #[cfg(target_os = "linux")]
    handle: std::os::fd::OwnedFd,
    #[cfg(windows)]
    handle: std::os::windows::io::OwnedHandle,
    #[cfg(target_os = "macos")]
    handle: std::os::fd::OwnedFd,
}

fn observation_error() -> String {
    "The previous ShellX Cut process could not be checked. Wait for it to finish saving, then close this window and open ShellX Cut again. The recording was left untouched.".into()
}

impl Process {
    #[cfg(target_os = "linux")]
    fn open(pid: u32) -> Result<Option<Self>, String> {
        use std::os::fd::FromRawFd;
        // SAFETY: pidfd_open only obtains a process-exit observation handle.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        if fd < 0 {
            return if std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                Ok(None)
            } else {
                Err(observation_error())
            };
        }
        Ok(Some(Self {
            handle: unsafe { std::os::fd::OwnedFd::from_raw_fd(fd as i32) },
        }))
    }

    #[cfg(target_os = "linux")]
    fn exited(&self) -> Result<bool, String> {
        use std::os::fd::AsRawFd;
        let mut event = libc::pollfd {
            fd: self.handle.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd, no blocking, no process mutation.
        match unsafe { libc::poll(&mut event, 1, 0) } {
            -1 => Err(observation_error()),
            0 => Ok(false),
            _ if event.revents & libc::POLLIN != 0 => Ok(true),
            _ => Err(observation_error()),
        }
    }

    #[cfg(windows)]
    fn open(pid: u32) -> Result<Option<Self>, String> {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_INVALID_PARAMETER};
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        };
        // SAFETY: query-only handle, closed by OwnedHandle; no terminate right.
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        };
        if handle.is_null() {
            return if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
                Ok(None)
            } else {
                Err(observation_error())
            };
        }
        Ok(Some(Self {
            handle: unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(handle) },
        }))
    }

    #[cfg(windows)]
    fn exited(&self) -> Result<bool, String> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        // SAFETY: a zero-time wait on the exact process object retained at observation.
        match unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(observation_error()),
        }
    }

    #[cfg(target_os = "macos")]
    fn open(pid: u32) -> Result<Option<Self>, String> {
        use std::os::fd::{AsRawFd, FromRawFd};
        // SAFETY: kqueue and EVFILT_PROC observe exit only; OwnedFd closes it.
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return Err(observation_error());
        }
        let handle = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
        let event = libc::kevent {
            ident: pid as usize,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ENABLE | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        if unsafe {
            libc::kevent(
                handle.as_raw_fd(),
                &event,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        } < 0
        {
            return if std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                Ok(None)
            } else {
                Err(observation_error())
            };
        }
        Ok(Some(Self { handle }))
    }

    #[cfg(target_os = "macos")]
    fn exited(&self) -> Result<bool, String> {
        use std::os::fd::AsRawFd;
        let mut event = std::mem::MaybeUninit::<libc::kevent>::uninit();
        let timeout = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: output space for one event, zero timeout; observation only.
        match unsafe {
            libc::kevent(
                self.handle.as_raw_fd(),
                std::ptr::null(),
                0,
                event.as_mut_ptr(),
                1,
                &timeout,
            )
        } {
            -1 => Err(observation_error()),
            0 => Ok(false),
            _ => {
                let event = unsafe { event.assume_init() };
                if event.flags & libc::EV_ERROR != 0 {
                    Err(observation_error())
                } else {
                    Ok(event.fflags & libc::NOTE_EXIT != 0)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saving_timeout_never_reports_success_or_hides_the_next_action() {
        let reason = wait_until_exit(|| Ok(false), Duration::ZERO).unwrap_err();
        assert!(reason.contains("left running to protect the recording"));
        assert!(reason.contains("open ShellX Cut again"));
        assert!(wait_until_exit(|| Ok(true), Duration::ZERO).is_ok());
    }
    #[test]
    fn uncertain_process_observation_never_allows_a_new_engine() {
        let reason = wait_until_exit(|| Err(observation_error()), Duration::ZERO).unwrap_err();
        assert!(reason.contains("left untouched"));
        assert!(valid_pid(0).is_err());
        assert!(valid_pid(u64::MAX).is_err());
    }
    fn discovery(parent: serde_json::Value) -> String {
        let body = serde_json::json!({"product": "ShellX Cut", "version":env!("CARGO_PKG_VERSION"),
            "process_id":std::process::id(), "desktop_parent_pid":parent});
        format!("HTTP/1.1 200 OK\r\n\r\n{body}")
    }
    #[test]
    fn another_desktop_is_not_adopted_or_stopped() {
        let reason = wait_if_orphaned(
            "127.0.0.1:9",
            &discovery(serde_json::json!(std::process::id())),
        )
        .unwrap_err();
        assert!(reason.contains("already owns the running engine"));
    }
    #[test]
    fn malformed_parent_identity_fails_closed() {
        assert!(wait_if_orphaned("127.0.0.1:9", &discovery(serde_json::json!("unknown"))).is_err());
    }
    #[test]
    fn current_process_is_observable_and_has_not_exited() {
        assert!(!Process::open(std::process::id())
            .unwrap()
            .unwrap()
            .exited()
            .unwrap());
    }
}
