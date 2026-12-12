//! Port-busy checks without listening sockets, child bound-port reporting, and
//! instance-bound readiness verification for the desktop shell.

use std::io::Read;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[cfg(windows)]
use crate::windows_identity_pipe::Child;
#[cfg(unix)]
use std::process::Child;

pub(crate) struct BoundReport {
    pub(crate) addr: String,
    pub(crate) instance: String,
}

pub(crate) enum ChildProbe {
    Ready(String),
    NotYet,
    Rejected(String),
}

/// Check whether `addr` (an already-validated `127.0.0.1:<port>`) is currently
/// bound, without putting a test socket into `LISTEN` state on Unix so a
/// concurrently forked child can never accept connections for nobody.
pub(crate) fn addr_is_busy_without_listening(addr: &str) -> bool {
    #[cfg(unix)]
    {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        let Ok(parsed) = addr.parse::<std::net::SocketAddrV4>() else {
            return true;
        };
        let create = || unsafe {
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let flags = libc::SOCK_STREAM | libc::SOCK_CLOEXEC;
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            let flags = libc::SOCK_STREAM;
            let fd = libc::socket(libc::AF_INET, flags, 0);
            if fd < 0 {
                return None;
            }
            let socket = OwnedFd::from_raw_fd(fd);
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            if libc::fcntl(socket.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) < 0 {
                return None;
            }
            Some(socket)
        };
        let Some(socket) = crate::spawn_gate::with_gate(create) else {
            return true;
        };
        let mut raw_addr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        #[cfg(target_vendor = "apple")]
        {
            raw_addr.sin_len = std::mem::size_of::<libc::sockaddr_in>() as _;
        }
        raw_addr.sin_family = libc::AF_INET as _;
        raw_addr.sin_port = parsed.port().to_be();
        raw_addr.sin_addr.s_addr = u32::from_ne_bytes(parsed.ip().octets());
        let len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
        // The engine binds with SO_REUSEADDR (tokio/mio set it on Unix), so this probe must
        // use the same address-reuse rules. Without it, bind() fails while only TIME_WAIT
        // sockets from a just-quit engine hold the port (macOS, also Linux). The probe would
        // then call a bindable port busy and the desktop would pick a fallback port. The UI
        // loads from the engine's own origin, and localStorage is per origin including the
        // port, so settings and chat history would look empty. With reuse, a LISTEN socket or
        // another process's bound socket (no reuse) still makes bind() fail, as intended.
        let one: libc::c_int = 1;
        // SAFETY: valid socket fd; `one` outlives the call and the length matches its type.
        let reuse = unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_REUSEADDR,
                (&one as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        if reuse != 0 {
            return true;
        }
        // SAFETY: valid sockaddr_in and socket fd; bind without listen().
        unsafe {
            libc::bind(
                socket.as_raw_fd(),
                (&raw_addr as *const libc::sockaddr_in).cast(),
                len,
            ) != 0
        }
    }
    #[cfg(not(unix))]
    {
        std::net::TcpListener::bind(addr).is_err()
    }
}

pub(crate) fn read_bound_report(
    reader: std::io::PipeReader,
    child: &mut Child,
    deadline: Instant,
    startup_log: Option<(&Path, u64)>,
    log_location: &str,
) -> Result<BoundReport, String> {
    let (tx, rx) = mpsc::sync_channel(1);
    let handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let res = reader.take(512).read_to_end(&mut buf).map(|_| buf);
        let _ = tx.send(res);
    });

    let bytes = loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Ok(buf)) => break buf,
            Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => break Vec::new(),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(err) = check_child_exit(child, startup_log, log_location) {
                    let _ = handle.join();
                    return Err(err);
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = handle.join();
                    return Err(format!(
                        "engine unavailable: cutd did not report its bound address within {}s; see {}",
                        crate::ENGINE_READY_TIMEOUT.as_secs(),
                        log_location
                    ));
                }
            }
        }
    };
    let _ = handle.join();

    if bytes.is_empty() {
        // The write end closed before any report; allow a brief moment for the
        // exiting child to finish tearing down so we surface its exit status.
        let exit_wait = Instant::now() + Duration::from_millis(250);
        loop {
            if let Some(err) = check_child_exit(child, startup_log, log_location) {
                return Err(err);
            }
            if Instant::now() >= exit_wait {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!(
            "engine unavailable: cutd closed its startup channel without reporting an address; see {}",
            log_location
        ));
    }

    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let addr = lines.next().unwrap_or("").to_string();
    let instance = lines.next().unwrap_or("").to_string();
    if addr.is_empty() || instance.is_empty() {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!(
            "engine unavailable: cutd sent an incomplete startup address report; see {}",
            log_location
        ));
    }
    if let Err(reason) = crate::validated_engine_origin(&format!("http://{addr}/")) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("engine unavailable: {reason}"));
    }
    Ok(BoundReport { addr, instance })
}

fn check_child_exit(
    child: &mut Child,
    startup_log: Option<(&Path, u64)>,
    log_location: &str,
) -> Option<String> {
    let Ok(Some(status)) = child.try_wait() else {
        return None;
    };
    if status.code() == Some(76) {
        return Some(crate::ENGINE_HOME_BUSY.into());
    }
    if status.code() == Some(75) {
        return Some(crate::ENGINE_PORT_COLLISION.to_string());
    }
    let loader = crate::missing_library_line(startup_log)
        .map(|line| format!(": {line}"))
        .unwrap_or_default();
    Some(format!(
        "engine unavailable: cutd exited during startup ({status}){loader}; see {}",
        log_location
    ))
}

/// Verify that a `/api/agent` HTTP response came from THIS start's exact engine:
/// HTTP 200, `"product" == "ShellX Cut"`, matching `"version"`, matching
/// `"process_id"`, and matching non-empty `"instance"`.
pub(crate) fn verify_spawned_child_response(
    raw: &str,
    expected_pid: u32,
    expected_instance: &str,
    shell_version: &str,
) -> ChildProbe {
    let Some((_, body)) = raw.split_once("\r\n\r\n") else {
        return ChildProbe::NotYet;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return ChildProbe::NotYet;
    };
    if value.get("process_id").and_then(serde_json::Value::as_u64) != Some(u64::from(expected_pid))
    {
        return ChildProbe::NotYet;
    }
    if crate::http_status(raw) != Some(200) {
        return ChildProbe::Rejected("engine identity endpoint did not return HTTP 200".into());
    }
    let engine_version = match crate::update_identity::engine_version_from_http(raw) {
        Ok(version) => version,
        Err(reason) => return ChildProbe::Rejected(reason),
    };
    if let Err(reason) =
        crate::update_identity::require_coherent_versions(shell_version, &engine_version)
    {
        return ChildProbe::Rejected(reason);
    }
    if expected_instance.is_empty() {
        return ChildProbe::Rejected("desktop startup did not receive an engine instance".into());
    }
    if let Err(reason) = crate::update_identity::require_same_instance(
        Some(expected_instance),
        crate::update_identity::engine_instance_from_http(raw).as_deref(),
    ) {
        return ChildProbe::Rejected(reason);
    }
    ChildProbe::Ready(engine_version)
}
