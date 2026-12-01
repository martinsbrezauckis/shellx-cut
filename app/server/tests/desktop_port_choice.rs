//! Engine port binding and port-report pipe contract for desktop-launched cutd.

#![cfg(unix)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

cut_core::isolate_test_process!();

fn make_port_pipe() -> (std::io::PipeReader, OwnedFd) {
    let (reader, writer) = std::io::pipe().expect("create port report pipe");
    let raw = writer.as_raw_fd();
    let dup = unsafe { libc::fcntl(raw, libc::F_DUPFD_CLOEXEC, 3) };
    assert!(
        dup >= 0,
        "dup pipe writer: {}",
        std::io::Error::last_os_error()
    );
    drop(writer);
    (reader, unsafe { OwnedFd::from_raw_fd(dup) })
}

fn spawn_cutd_with_port_pipe(
    home: &std::path::Path,
    addr: &str,
) -> (std::process::Child, std::io::PipeReader) {
    let (reader, writer) = make_port_pipe();
    let writer_fd = writer.as_raw_fd();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cutd"));
    cmd.args(["serve", "--headless", "--addr", addr])
        .env("SHELLX_CUT_HOME", home)
        .env("SHELLX_CUT_DESKTOP_PORT_FALLBACK", "1")
        .env("SHELLX_CUT_DESKTOP_PORT_PIPE", writer_fd.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(move || {
            let flags = libc::fcntl(writer_fd, libc::F_GETFD);
            if flags < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::fcntl(writer_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn().expect("spawn cutd");
    drop(writer);
    (child, reader)
}

fn read_port_report(mut reader: std::io::PipeReader) -> (String, String) {
    let mut raw = String::new();
    reader
        .read_to_string(&mut raw)
        .expect("read bound port report from cutd");
    let mut lines = raw.lines().map(str::trim).filter(|l| !l.is_empty());
    let bound = lines
        .next()
        .expect("cutd must report its bound address")
        .to_string();
    let instance = lines
        .next()
        .expect("cutd must report its instance identity")
        .to_string();
    (bound, instance)
}

fn http_get_agent(addr: &str) -> serde_json::Value {
    let sock_addr: std::net::SocketAddr = addr.parse().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(mut stream) = TcpStream::connect_timeout(&sock_addr, Duration::from_millis(500)) {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let req =
                format!("GET /api/agent HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
            if stream.write_all(req.as_bytes()).is_ok() {
                let mut raw = String::new();
                if stream.read_to_string(&mut raw).is_ok() {
                    if let Some((head, body)) = raw.split_once("\r\n\r\n") {
                        if head.starts_with("HTTP/1.1 200") {
                            return serde_json::from_str(body).expect("valid /api/agent JSON");
                        }
                    }
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for /api/agent on {addr}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn engine_falls_back_to_ephemeral_port_and_reports_bound_addr_and_instance() {
    let occupied_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let occupied_addr = occupied_listener.local_addr().unwrap().to_string();

    let home1 = tempfile::tempdir().unwrap();
    let home2 = tempfile::tempdir().unwrap();

    let (mut child1, reader1) = spawn_cutd_with_port_pipe(home1.path(), &occupied_addr);
    let (mut child2, reader2) = spawn_cutd_with_port_pipe(home2.path(), "127.0.0.1:0");

    let (bound1, instance1) = read_port_report(reader1);
    let (bound2, instance2) = read_port_report(reader2);

    assert_ne!(bound1, occupied_addr);
    assert_ne!(bound2, occupied_addr);
    assert_ne!(bound1, bound2);
    assert_ne!(instance1, instance2);
    assert!(!instance1.is_empty());
    assert!(!instance2.is_empty());

    let agent1 = http_get_agent(&bound1);
    assert_eq!(agent1["product"], "ShellX Cut");
    assert_eq!(agent1["process_id"], child1.id());
    assert_eq!(agent1["instance"], instance1);
    assert_eq!(agent1["runtime"]["addr"], bound1);

    let agent2 = http_get_agent(&bound2);
    assert_eq!(agent2["product"], "ShellX Cut");
    assert_eq!(agent2["process_id"], child2.id());
    assert_eq!(agent2["instance"], instance2);
    assert_eq!(agent2["runtime"]["addr"], bound2);

    let _ = child1.kill();
    let _ = child1.wait();
    let _ = child2.kill();
    let _ = child2.wait();
}
