//! Port-choice and readiness-probe tests for the desktop shell.
use super::*;

#[test]
fn readiness_probe_rejects_missing_or_wrong_identity_and_instance() {
    fn probe(status: &str, body: &str, expected_pid: u32, expected_instance: &str) -> bool {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let status = status.to_string();
        let body = body.to_string();
        let responder = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len(),
            )
            .unwrap();
        });
        let accepted = matches!(
            child_answers_at(&addr, expected_pid, expected_instance),
            engine_port::ChildProbe::Ready(_)
        );
        responder.join().unwrap();
        accepted
    }

    // Matching PID, product, version, and instance must pass.
    let valid = serde_json::json!({
        "product": "ShellX Cut",
        "version": env!("CARGO_PKG_VERSION"),
        "process_id": 123,
        "instance": "expected-instance",
    })
    .to_string();
    assert!(probe("200 OK", &valid, 123, "expected-instance"));

    // Wrong product with matching PID must be rejected.
    let wrong_product = serde_json::json!({
        "product": "Other App",
        "version": env!("CARGO_PKG_VERSION"),
        "process_id": 123,
        "instance": "expected-instance",
    })
    .to_string();
    assert!(
        !probe("200 OK", &wrong_product, 123, "expected-instance"),
        "readiness probe accepted non-ShellX Cut responder with matching PID"
    );

    // Non-200 status with matching PID must be rejected.
    assert!(
        !probe(
            "404 Not Found",
            r#"{"process_id":123}"#,
            123,
            "expected-instance"
        ),
        "readiness probe accepted HTTP 404 response"
    );

    // Missing instance must be rejected.
    let missing_instance = serde_json::json!({
        "product": "ShellX Cut",
        "version": env!("CARGO_PKG_VERSION"),
        "process_id": 123,
    })
    .to_string();
    assert!(
        !probe("200 OK", &missing_instance, 123, "expected-instance"),
        "readiness probe accepted response without instance identity"
    );

    // Wrong instance with matching PID, product, and version must be rejected.
    let wrong_instance = serde_json::json!({
        "product": "ShellX Cut",
        "version": env!("CARGO_PKG_VERSION"),
        "process_id": 123,
        "instance": "stale-or-other-engine",
    })
    .to_string();
    assert!(
        !probe("200 OK", &wrong_instance, 123, "expected-instance"),
        "readiness probe accepted a different engine instance"
    );

    // Mismatched version must be rejected.
    let wrong_version = serde_json::json!({
        "product": "ShellX Cut",
        "version": "0.0.0-mismatch",
        "process_id": 123,
        "instance": "expected-instance",
    })
    .to_string();
    assert!(
        !probe("200 OK", &wrong_version, 123, "expected-instance"),
        "readiness probe accepted a mismatched engine version"
    );
}

#[test]
fn shell_delegates_fallback_port_binding_instead_of_bind_and_drop() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let occupied = listener.local_addr().unwrap().to_string();
    let responder = listener.try_clone().unwrap();
    let reply = std::thread::spawn(move || {
        let (mut stream, _) = responder.accept().unwrap();
        let mut req = [0u8; 512];
        let _ = stream.read(&mut req);
        stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .unwrap();
    });

    let (selected, reuse) = pick_engine_addr_for(&occupied).unwrap();
    reply.join().unwrap();

    assert!(!reuse);
    assert_eq!(
        selected, "127.0.0.1:0",
        "shell must let the engine bind an OS-chosen port instead of choosing and dropping {selected}"
    );
}

#[cfg(unix)]
#[test]
fn unreachable_recorded_port_probe_does_not_open_a_listening_socket_for_forked_children() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let probe_addr = {
        let sock = TcpListener::bind("127.0.0.1:0").unwrap();
        sock.local_addr().unwrap().to_string()
    };
    let home = std::env::temp_dir().join(format!("cut-fork-probe-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("engine.addr"), format!("{probe_addr}\n")).unwrap();

    if std::env::var_os("CUT_PORT_FORK_TEST_CHILD").is_none() {
        let output = crate::spawn_gate::output(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "port_choice_tests::unreachable_recorded_port_probe_does_not_open_a_listening_socket_for_forked_children",
                    "--nocapture",
                ])
                .env("CUT_PORT_FORK_TEST_CHILD", "1")
                .env("SHELLX_CUT_HOME", &home),
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(&home);
        assert!(
            output.status.success(),
            "fork listener fault reproduced:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    // Verify busy/free detection without listen() and with no phantom listener across fork().
    let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
    let occupied_addr = occupied.local_addr().unwrap().to_string();
    assert!(engine_port::addr_is_busy_without_listening(&occupied_addr));
    drop(occupied);
    assert!(!engine_port::addr_is_busy_without_listening(&probe_addr));

    let stop = Arc::new(AtomicBool::new(false));
    let mut forkers = Vec::new();
    for _ in 0..4 {
        let stop_fork = Arc::clone(&stop);
        forkers.push(std::thread::spawn(move || {
            while !stop_fork.load(Ordering::Relaxed) {
                let pid = unsafe { libc::fork() };
                if pid == 0 {
                    unsafe {
                        libc::usleep(2_000);
                        libc::_exit(0);
                    }
                } else if pid > 0 {
                    let mut status = 0;
                    unsafe { libc::waitpid(pid, &mut status, 0) };
                }
            }
        }));
    }

    let mut phantom_connections = 0usize;
    let sock_addr: std::net::SocketAddr = probe_addr.parse().unwrap();
    for _ in 0..5_000 {
        let _ = pick_engine_addr();
        if let Ok(stream) = TcpStream::connect_timeout(&sock_addr, Duration::from_millis(50)) {
            drop(stream);
            phantom_connections += 1;
            break;
        }
    }
    stop.store(true, Ordering::Relaxed);
    for forker in forkers {
        forker.join().unwrap();
    }
    assert_eq!(
        phantom_connections, 0,
        "a forked child inherited a listening socket from pick_engine_addr and accepted a probe connection to nobody"
    );
}

#[cfg(unix)]
#[test]
fn read_bound_report_validates_address_and_instance_from_child_pipe() {
    let spawn_sleep = || {
        let mut command = Command::new("sh");
        command
            .args(["-c", "sleep 2"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::spawn_gate::spawn(&mut command).unwrap()
    };

    // Valid loopback address + instance succeeds.
    let (reader, mut writer) = std::io::pipe().unwrap();
    let mut child = spawn_sleep();
    writer.write_all(b"127.0.0.1:45678\nabcdef1234\n").unwrap();
    drop(writer);
    let report = engine_port::read_bound_report(
        reader,
        &mut child,
        Instant::now() + Duration::from_secs(5),
        None,
        "test.log",
    )
    .unwrap();
    assert_eq!(report.addr, "127.0.0.1:45678");
    assert_eq!(report.instance, "abcdef1234");
    let _ = child.kill();
    let _ = child.wait();

    // Non-loopback address fails closed and kills the child.
    let (reader, mut writer) = std::io::pipe().unwrap();
    let mut child = spawn_sleep();
    writer.write_all(b"192.0.2.10:6161\nabcdef1234\n").unwrap();
    drop(writer);
    let err = engine_port::read_bound_report(
        reader,
        &mut child,
        Instant::now() + Duration::from_secs(5),
        None,
        "test.log",
    )
    .err()
    .unwrap();
    assert!(
        err.contains("not an exact root HTTP loopback origin"),
        "{err}"
    );

    // Missing instance fails closed.
    let (reader, mut writer) = std::io::pipe().unwrap();
    let mut child = spawn_sleep();
    writer.write_all(b"127.0.0.1:45678\n").unwrap();
    drop(writer);
    let err = engine_port::read_bound_report(
        reader,
        &mut child,
        Instant::now() + Duration::from_secs(5),
        None,
        "test.log",
    )
    .err()
    .unwrap();
    assert!(err.contains("incomplete startup address report"), "{err}");
}
