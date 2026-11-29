//! Startup regression: automatic FFmpeg selection must not hold the loopback
//! listener behind a slow capability probe, nor begin on a headless/API-only
//! server. The first real Cut app-root mount is the only startup warm trigger.

#![cfg(unix)]

#[path = "../../desktop/src-tauri/src/desktop_identity_pipe.rs"]
mod desktop_identity_pipe;
#[path = "../../desktop/src-tauri/src/spawn_gate.rs"]
#[allow(dead_code)]
mod spawn_gate;

use futures_util::{SinkExt, StreamExt};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{client::IntoClientRequest, Message},
};

fn free_loopback_addr() -> String {
    static USED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<u16>>> =
        std::sync::OnceLock::new();
    let mut used = USED.get_or_init(Default::default).lock().unwrap();
    for _ in 0..1024 {
        // A listening socket can be copied into a child forked by another test thread;
        // a probe can then connect to a listener nobody serves.
        #[cfg(unix)]
        let addr = {
            use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let flags = libc::SOCK_CLOEXEC;
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            let flags = 0;
            let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM | flags, 0) };
            assert!(
                fd >= 0,
                "create test socket: {}",
                std::io::Error::last_os_error()
            );
            let socket = unsafe { OwnedFd::from_raw_fd(fd) };
            assert!(
                unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } >= 0,
                "set close-on-exec: {}",
                std::io::Error::last_os_error()
            );
            let mut addr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            #[cfg(target_vendor = "apple")]
            {
                addr.sin_len = std::mem::size_of::<libc::sockaddr_in>() as _;
            }
            addr.sin_family = libc::AF_INET as _;
            addr.sin_addr.s_addr = u32::from_ne_bytes([127, 0, 0, 1]);
            let mut len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
            assert_eq!(
                unsafe {
                    libc::bind(
                        socket.as_raw_fd(),
                        (&addr as *const libc::sockaddr_in).cast(),
                        len,
                    )
                },
                0,
                "bind test socket: {}",
                std::io::Error::last_os_error()
            );
            assert_eq!(
                unsafe {
                    libc::getsockname(
                        socket.as_raw_fd(),
                        (&mut addr as *mut libc::sockaddr_in).cast(),
                        &mut len,
                    )
                },
                0,
                "read test socket: {}",
                std::io::Error::last_os_error()
            );
            std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, u16::from_be(addr.sin_port))
        };
        #[cfg(windows)]
        let addr = TcpListener::bind("127.0.0.1:0")
            .expect("bind a temporary loopback port")
            .local_addr()
            .expect("read temporary loopback port");
        if used.insert(addr.port()) {
            return addr.to_string();
        }
    }
    panic!("could not select an unused test port after 1024 attempts");
}

fn listener_ready(addr: &str) -> bool {
    TcpStream::connect_timeout(
        &addr.parse().expect("test address"),
        Duration::from_millis(100),
    )
    .is_ok()
}

fn spawn_headless_server_with_slow_ffmpeg(
    root: &std::path::Path,
    addr: &str,
    fake_pid: &std::path::Path,
) -> std::process::Child {
    let ffmpeg_dir = root.join("ffmpeg");
    fs::create_dir(&ffmpeg_dir).expect("create fake ffmpeg directory");
    let fake_ffmpeg = ffmpeg_dir.join("ffmpeg");
    fs::write(
        &fake_ffmpeg,
        "#!/bin/sh\nif [ -n \"$SHELLX_CUT_DESKTOP_RELAY_IDENTITY\" ]; then touch \"$SHELLX_CUT_TEST_FAKE_FFMPEG_PID.identity-leaked\"; fi\nprintf '%s\\n' \"$$\" >> \"$SHELLX_CUT_TEST_FAKE_FFMPEG_PID\"\nexec sleep 8\n",
    )
    .expect("write deliberately slow fake ffmpeg");
    #[cfg(target_os = "linux")]
    fs::write(
        &fake_ffmpeg,
        r##"#!/usr/bin/python3
import os
marker = b'a' * 64
pidfile = os.environ['SHELLX_CUT_TEST_FAKE_FFMPEG_PID']
if marker in open('/proc/%d/environ' % os.getppid(), 'rb').read():
    open(pidfile + '.identity-leaked', 'w').close()
if any(marker in os.fsencode(k) + b'=' + os.fsencode(v) for k, v in os.environ.items()):
    open(pidfile + '.identity-leaked', 'w').close()
for fd in os.listdir('/proc/self/fd'):
    if int(fd) > 2:
        try:
            if os.readlink('/proc/self/fd/' + fd).startswith('pipe:'):
                open(pidfile + '.identity-leaked', 'w').close()
        except FileNotFoundError:
            pass
with open(pidfile, 'a') as f:
    print(os.getpid(), file=f)
os.execvp('sleep', ['sleep', '8'])
"##,
    )
    .expect("write child environment inspection");
    fs::set_permissions(&fake_ffmpeg, fs::Permissions::from_mode(0o755))
        .expect("make fake ffmpeg executable");

    let mut command = Command::new(env!("CARGO_BIN_EXE_cutd"));
    command
        .args(["serve", "--headless", "--addr", addr])
        .env("SHELLX_CUT_HOME", root.join("state"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("SHELLX_CUT_FFMPEG_DIR", &ffmpeg_dir)
        .env("SHELLX_CUT_FFMPEG_AUTO", "1")
        .env("SHELLX_CUT_TEST_FAKE_FFMPEG_PID", fake_pid)
        .env_remove("SHELLX_CUT_FFMPEG")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    desktop_identity_pipe::spawn(&mut command, &"a".repeat(64)).expect("spawn cutd")
}

fn stop_server(mut child: std::process::Child, fake_pid: &std::path::Path) -> String {
    let _ = child.kill();
    let _ = child.wait();
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut stderr);
    }
    if let Some(mut pipe) = child.stdout.take() {
        let _ = pipe.read_to_string(&mut stderr);
    }
    if let Ok(pids) = fs::read_to_string(fake_pid) {
        for pid in pids.lines().filter(|pid| !pid.trim().is_empty()) {
            let _ = Command::new("kill").arg("-9").arg(pid.trim()).status();
        }
    }
    stderr
}

#[tokio::test]
async fn automatic_ffmpeg_selection_waits_for_the_first_real_ui_mount() {
    let root = tempfile::tempdir().expect("temporary startup test root");
    let fake_pid = root.path().join("fake-ffmpeg.pid");
    let addr = free_loopback_addr();
    let started = Instant::now();
    let child = spawn_headless_server_with_slow_ffmpeg(root.path(), &addr, &fake_pid);

    let deadline = Instant::now() + Duration::from_secs(3);
    let ready = loop {
        if listener_ready(&addr) {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let ready_elapsed = started.elapsed();

    // This exceeds the previous 500 ms fallback. A headless/API-only server
    // must stay idle until a real app root reports its mount over the existing
    // loopback UI WebSocket.
    tokio::time::sleep(Duration::from_millis(750)).await;
    let probe_was_deferred = !fake_pid.exists();

    let mut wrong = format!("ws://{addr}/api/events")
        .into_client_request()
        .unwrap();
    wrong
        .headers_mut()
        .insert("Origin", "http://127.0.0.1:1".parse().unwrap());
    let failure = connect_async(wrong)
        .await
        .expect_err("another origin must be refused");
    assert!(
        matches!(failure, tokio_tungstenite::tungstenite::Error::Http(response) if response.status() == 403)
    );
    let (mut native_socket, _) = connect_async(format!("ws://{addr}/api/events"))
        .await
        .unwrap();
    native_socket
        .send(Message::Text(r#"{"type":"ui_hello"}"#.into()))
        .await
        .unwrap();
    let refused = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let frame = native_socket.next().await.unwrap().unwrap();
            let value: serde_json::Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            if value.get("error").is_some() {
                break value;
            }
        }
    })
    .await
    .expect("native registration refusal");
    assert_eq!(refused["error"]["code"], "forbidden");
    assert!(refused["error"]["cause"].is_string());
    assert!(refused["error"]["suggested_action"].is_string());
    native_socket
        .send(Message::Text(r#"{"type":"ui_mounted"}"#.into()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !fake_pid.exists(),
        "a native event reader cannot register as a UI"
    );
    let mut request = format!("ws://{addr}/api/events")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("Origin", format!("http://{addr}").parse().unwrap());
    let (mut ui_socket, _) = connect_async(request)
        .await
        .expect("connect the loopback UI WebSocket");
    ui_socket
        .send(Message::Text(r#"{"type":"ui_mounted"}"#.into()))
        .await
        .expect("send unregistered app-root message");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let probe_was_deferred_before_ui_registration = !fake_pid.exists();
    ui_socket
        .send(Message::Text(format!(
            r#"{{"type":"ui_hello","desktop_identity":"{}"}}"#,
            "a".repeat(64)
        )))
        .await
        .expect("register test UI socket");
    // A registered socket without its real-root event is still not enough.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let probe_was_deferred_until_mount = !fake_pid.exists();

    let app_root_mounted_at = Instant::now();
    ui_socket
        .send(Message::Text(r#"{"type":"ui_mounted"}"#.into()))
        .await
        .expect("send first app-root mount");
    ui_socket
        .send(Message::Text(r#"{"type":"ui_mounted"}"#.into()))
        .await
        .expect("send duplicate app-root mount");

    let probe_deadline = Instant::now() + Duration::from_secs(3);
    let probe_started_at = loop {
        if fake_pid.exists() {
            break Some(Instant::now());
        }
        if Instant::now() >= probe_deadline {
            break None;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let stderr = stop_server(child, &fake_pid);
    assert!(
        !root.path().join("fake-ffmpeg.pid.identity-leaked").exists(),
        "child tools must not inherit the desktop identity"
    );
    assert!(
        !stderr.contains(&"a".repeat(64)),
        "identity must not appear in server logs"
    );

    assert!(
        ready,
        "cutd did not open its loopback listener within 3 seconds: {stderr}"
    );
    assert!(
        ready_elapsed < Duration::from_secs(3),
        "automatic hardware probing blocked listener readiness",
    );
    assert!(
        probe_was_deferred,
        "a fixed delay probed before a headless/API-only server mounted Cut",
    );
    assert!(
        probe_was_deferred_before_ui_registration,
        "an unregistered WebSocket must not trigger the startup doctor",
    );
    assert!(
        probe_was_deferred_until_mount,
        "a registered UI socket without the real app-root event must not probe",
    );
    assert!(
        probe_started_at.is_some(),
        "automatic hardware probing never started after the real app-root event: {stderr}",
    );
    assert!(
        probe_started_at.expect("checked above") >= app_root_mounted_at,
        "slow FFmpeg marker must follow the real app-root event",
    );
}

#[tokio::test]
async fn explicit_doctor_request_keeps_headless_lazy_discovery_available() {
    let root = tempfile::tempdir().expect("temporary startup test root");
    let fake_pid = root.path().join("fake-ffmpeg.pid");
    let addr = free_loopback_addr();
    let child = spawn_headless_server_with_slow_ffmpeg(root.path(), &addr, &fake_pid);

    let deadline = Instant::now() + Duration::from_secs(3);
    while !listener_ready(&addr) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let listener_is_ready = listener_ready(&addr);
    tokio::time::sleep(Duration::from_millis(750)).await;
    let no_eager_probe = !fake_pid.exists();

    let mut request = TcpStream::connect(&addr).expect("connect the loopback API");
    request
        .write_all(
            b"POST /api/verb/system.doctor HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
        )
        .expect("request the lazy Doctor scan");
    let probe_deadline = Instant::now() + Duration::from_secs(3);
    let probe_started = loop {
        if fake_pid.exists() {
            break true;
        }
        if Instant::now() >= probe_deadline {
            break false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let stderr = stop_server(child, &fake_pid);
    assert!(
        !root.path().join("fake-ffmpeg.pid.identity-leaked").exists(),
        "child tools must not inherit the desktop identity"
    );
    assert!(
        !stderr.contains(&"a".repeat(64)),
        "identity must not appear in server logs"
    );

    assert!(
        listener_is_ready,
        "cutd did not open its loopback listener within 3 seconds: {stderr}"
    );
    assert!(
        no_eager_probe,
        "headless startup must not probe before an explicit Doctor request",
    );
    assert!(
        probe_started,
        "an explicit system.doctor request must retain lazy discovery: {stderr}",
    );
}

cut_core::isolate_test_process!();
