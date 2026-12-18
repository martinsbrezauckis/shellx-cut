use super::*;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::SocketAddr;
use std::sync::atomic::AtomicUsize;

fn private_root() -> PathBuf {
    for _ in 0..1024 {
        let name = format!("cut-f9-{:016x}", getrandom::u64().unwrap());
        let mut root = std::env::temp_dir().join(&name);
        // Long CI scratch paths can exceed sun_path once the endpoint is appended.
        if SocketAddr::from_pathname(root.join(SOCKET_DIRECTORY).join(SOCKET_NAME)).is_err() {
            root = Path::new("/tmp").join(name);
        }
        match fs::DirBuilder::new().mode(0o700).create(&root) {
            Ok(()) => return root,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => panic!("could not create short private test root: {error}"),
        }
    }
    panic!("could not create an exclusive short private test root");
}

fn remove_root(root: &Path) {
    let _ = fs::remove_dir_all(root);
}

#[test]
fn recovers_a_private_stale_socket_but_never_a_live_one() {
    let root = private_root();
    let directory = private_directory(&root).unwrap();
    let socket_path = directory.join(SOCKET_NAME);
    assert!(
        socket_path.as_os_str().len() < 108,
        "test socket path must remain within the usual Unix-domain limit"
    );
    let stale = UnixListener::bind(&socket_path).unwrap();
    fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600)).unwrap();
    drop(stale);

    let (listener, current_path, identity, lock) = bind_owned_socket_in(&root).unwrap();
    assert_eq!(current_path, socket_path);
    assert!(listener.local_addr().is_ok());
    let error = match bind_owned_socket_in(&root) {
        Err(error) => error,
        Ok(_) => panic!("a live Global F9 listener must keep exclusive ownership"),
    };
    assert!(error.contains("another ShellX Cut instance owns Global F9"));
    drop(listener);
    remove_owned_socket(&socket_path, identity);
    drop(lock);
    remove_root(&root);
}

#[test]
fn recovers_socket_when_inherited_listener_has_no_acceptor() {
    let root = private_root();
    let directory = private_directory(&root).unwrap();
    let path = directory.join(SOCKET_NAME);
    let listener = UnixListener::bind(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let inherited = listener.try_clone().unwrap();
    drop(listener);
    assert!(UnixStream::connect(&path).is_ok());
    let (replacement, path, identity, lock) =
        bind_owned_socket_in(&root).expect("a listener held only by a child must be recovered");
    drop(replacement);
    remove_owned_socket(&path, identity);
    drop(lock);
    drop(inherited);
    remove_root(&root);
}

#[test]
fn slow_answering_listener_is_not_recovered() {
    let root = private_root();
    let directory = private_directory(&root).unwrap();
    let path = directory.join(SOCKET_NAME);
    let listener = UnixListener::bind(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let answered = Arc::new(AtomicBool::new(false));
    let worker_answered = answered.clone();
    let worker = thread::spawn(move || {
        thread::sleep(Duration::from_millis(220));
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        let mut accepted = 0;
        while accepted < 2 && std::time::Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let mut byte = [0];
                    assert_eq!(stream.read(&mut byte).unwrap(), 0);
                    worker_answered.store(true, Ordering::Release);
                    accepted += 1;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("accept failed: {error}"),
            }
        }
    });
    let result = recover_stale_socket(&path);
    let answered_before_return = answered.load(Ordering::Acquire);
    worker.join().unwrap();
    assert!(result.unwrap_err().contains("another ShellX Cut instance"));
    assert!(
        answered_before_return,
        "ownership must be verified by an answer"
    );
    assert!(path.exists());
    remove_root(&root);
}

// Keep an unserviced listener open until the operation finishes. Dropping
// it after the deadline also frees a regressed blocking connect for join.
fn with_full_queue(operation: impl FnOnce(PathBuf, Service) + Send + 'static) {
    let root = private_root();
    let (listener, socket_path, socket_identity, lock) = bind_owned_socket_in(&root).unwrap();
    let _queued = UnixStream::connect(&socket_path).unwrap();
    // One queued client exceeds a zero backlog on Linux.
    socket2::SockRef::from(&listener).listen(0).unwrap();
    let service = Service {
        socket_path,
        socket_identity,
        _lock: lock,
        stop: Arc::new(AtomicBool::new(false)),
        alive: Arc::new(AtomicBool::new(false)),
        worker: None,
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    let worker_root = root.clone();
    let worker = thread::spawn(move || {
        operation(worker_root, service);
        let _ = sender.send(());
    });
    let result = receiver.recv_timeout(Duration::from_millis(800));
    drop(listener);
    let joined = worker.join();
    remove_root(&root);
    joined.unwrap();
    result.expect("a full queue must not block Global F9");
}

#[test]
fn full_queue_refuses_recovery_and_preserves_the_listener() {
    with_full_queue(|_, service| {
        let path = &service.socket_path;
        assert!(recover_stale_socket(path).is_err());
        assert_eq!(
            validate_private_socket(path).unwrap().ino,
            service.socket_identity.ino
        );
    });
}

#[test]
fn full_queue_refuses_forwarding() {
    with_full_queue(|root, _service| {
        assert!(forward_fixed_event_in(root).is_err());
    });
}

#[test]
fn full_queue_does_not_block_service_shutdown() {
    with_full_queue(|root, service| {
        drop(service);
        assert!(!root.join(SOCKET_DIRECTORY).join(SOCKET_NAME).exists());
    });
}

#[test]
fn stale_socket_recovery_during_child_spawns() {
    let stop = Arc::new(AtomicBool::new(false));
    let child_stop = stop.clone();
    let spawner = thread::spawn(move || {
        while !child_stop.load(Ordering::Acquire) {
            let mut command = std::process::Command::new("/bin/true");
            assert!(crate::spawn_gate::status(&mut command).unwrap().success());
        }
    });
    let mut failures = Vec::new();
    for iteration in 0..200 {
        let root = private_root();
        let directory = private_directory(&root).unwrap();
        let path = directory.join(SOCKET_NAME);
        let stale = UnixListener::bind(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        drop(stale);
        match bind_owned_socket_in(&root) {
            Ok((listener, path, identity, lock)) => {
                drop(listener);
                remove_owned_socket(&path, identity);
                drop(lock);
            }
            Err(error) => failures.push(format!("{iteration}: {error}")),
        }
        remove_root(&root);
    }
    stop.store(true, Ordering::Release);
    spawner.join().unwrap();
    assert!(
        failures.is_empty(),
        "{} of 200 failed: {failures:?}",
        failures.len()
    );
}

#[test]
fn missing_runtime_directory_is_reported_without_its_private_path() {
    let root = private_root();
    let missing = root.join("private-name-that-must-not-appear");
    let error = match bind_owned_socket_in(&missing) {
        Err(error) => error,
        Ok(_) => panic!("a missing runtime directory must not create a listener"),
    };
    assert!(error.contains("could not inspect XDG_RUNTIME_DIR"));
    assert!(!error.contains("private-name-that-must-not-appear"));
    assert!(error.len() < 256);
    remove_root(&root);
}

#[test]
fn missing_runtime_setting_is_reported_in_an_isolated_process() {
    const CHILD: &str = "CUT_F9_MISSING_RUNTIME_TEST";
    if std::env::var_os(CHILD).is_some() {
        let error = runtime_root().unwrap_err();
        assert_eq!(error, "XDG_RUNTIME_DIR is required for GNOME global F9.");
        return;
    }
    // Test children start through the shell's spawn gate like every other process start (the source guard reads this file).
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "record_hotkey::gnome::socket::tests::missing_runtime_setting_is_reported_in_an_isolated_process",
        ])
        .env(CHILD, "1")
        .env_remove("XDG_RUNTIME_DIR");
    let output = crate::spawn_gate::output(&mut command).unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn accept_error_log_is_short_and_contains_no_private_path() {
    const CHILD: &str = "CUT_F9_LOG_TEST";
    if std::env::var_os(CHILD).is_some() {
        serve_with_accept(
            || Err(std::io::Error::from_raw_os_error(libc::EACCES)),
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(true)),
            || {},
            |_| {},
        );
        return;
    }
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "record_hotkey::gnome::socket::tests::accept_error_log_is_short_and_contains_no_private_path",
            "--nocapture",
        ])
        .env(CHILD, "1");
    let output = crate::spawn_gate::output(&mut command).unwrap();
    assert!(output.status.success());
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(log.contains("Permission denied"));
    assert!(log.len() < 256);
    assert!(!log.contains('/'));
}

#[test]
fn killed_owner_leaves_a_socket_that_the_next_owner_recovers() {
    const CHILD_ROOT: &str = "CUT_F9_CRASH_TEST_ROOT";
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        let root = PathBuf::from(root);
        let _owned = bind_owned_socket_in(&root).unwrap();
        fs::write(root.join("ready"), b"ready").unwrap();
        thread::sleep(Duration::from_secs(30));
        return;
    }
    let root = private_root();
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "record_hotkey::gnome::socket::tests::killed_owner_leaves_a_socket_that_the_next_owner_recovers",
        ])
        .env(CHILD_ROOT, &root);
    let mut child = crate::spawn_gate::spawn(&mut command).unwrap();
    for _ in 0..200 {
        if root.join("ready").exists() {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    let ready = root.join("ready").exists();
    if ready {
        assert!(bind_owned_socket_in(&root).is_err());
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(ready, "owner process did not become ready");
    let (listener, path, identity, lock) = bind_owned_socket_in(&root).unwrap();
    drop(listener);
    remove_owned_socket(&path, identity);
    drop(lock);
    remove_root(&root);
}

#[test]
fn spawn_failure_removes_the_bound_socket_and_releases_the_lock() {
    let root = private_root();
    let socket_path = root.join(SOCKET_DIRECTORY).join(SOCKET_NAME);
    let error = match Service::start_in(
        root.clone(),
        || {},
        |_| {},
        |_listener, _stop, _alive, _callback, _on_failure| {
            Err(std::io::Error::other("synthetic thread failure"))
        },
    ) {
        Err(error) => error,
        Ok(_) => panic!("the synthetic worker start must fail"),
    };
    assert!(error.contains("synthetic thread failure"));
    assert!(!socket_path.exists());
    let (listener, path, identity, lock) = bind_owned_socket_in(&root).unwrap();
    drop(listener);
    remove_owned_socket(&path, identity);
    drop(lock);
    remove_root(&root);
}

#[test]
fn forwarder_requires_the_exact_private_endpoint_and_reaches_the_listener() {
    let root = private_root();
    let calls = Arc::new(AtomicUsize::new(0));
    let callback_calls = calls.clone();
    let service = Service::start_in(
        root.clone(),
        move || {
            callback_calls.fetch_add(1, Ordering::SeqCst);
        },
        |_| {},
        |listener, stop, alive, callback, on_failure| {
            thread::Builder::new().spawn(move || serve(listener, stop, alive, callback, on_failure))
        },
    )
    .unwrap();
    let path = forwarding_socket_path(root.clone()).unwrap();
    assert_eq!(path, root.join(SOCKET_DIRECTORY).join(SOCKET_NAME));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
    assert!(forwarding_socket_path(root.clone()).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    forward_fixed_event_in(root.clone()).unwrap();
    for _ in 0..20 {
        if calls.load(Ordering::SeqCst) == 1 {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(service.is_alive());
    drop(service);
    remove_root(&root);
}

#[test]
fn unexpected_accept_failure_retires_and_releases_the_owned_listener_for_retry() {
    let root = private_root();
    let reason = Arc::new(std::sync::Mutex::new(None));
    let reported = reason.clone();
    let service = Service::start_in(
        root.clone(),
        || panic!("no shortcut callback should run after failed accept"),
        move |error| *reported.lock().unwrap() = Some(error),
        |_listener, stop, alive, callback, on_failure| {
            thread::Builder::new().spawn(move || {
                serve_with_accept(
                    || Err(std::io::Error::from_raw_os_error(libc::EMFILE)),
                    stop,
                    alive,
                    callback,
                    on_failure,
                )
            })
        },
    )
    .unwrap();
    for _ in 0..20 {
        if service.worker.as_ref().unwrap().is_finished() && reason.lock().unwrap().is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(!service.is_alive());
    assert!(service.worker.as_ref().unwrap().is_finished());
    assert!(reason
        .lock()
        .unwrap()
        .as_deref()
        .unwrap()
        .contains("Too many open files"));
    drop(service);
    let retry = Service::start_in(
        root.clone(),
        || {},
        |_| {},
        |listener, stop, alive, callback, on_failure| {
            thread::Builder::new().spawn(move || serve(listener, stop, alive, callback, on_failure))
        },
    )
    .unwrap();
    assert!(retry.is_alive());
    drop(retry);
    remove_root(&root);
}

#[test]
fn retry_releases_ownership_even_if_a_child_inherits_the_lock_descriptor() {
    let root = private_root();
    let service = Service::start_in(
        root.clone(),
        || {},
        |_| {},
        |listener, stop, alive, callback, on_failure| {
            thread::Builder::new().spawn(move || serve(listener, stop, alive, callback, on_failure))
        },
    )
    .unwrap();
    // A fork temporarily holds the same open file description until exec.
    let inherited = service._lock._file.try_clone().unwrap();
    assert!(bind_owned_socket_in(&root).is_err());
    drop(service);
    let (listener, path, identity, lock) = bind_owned_socket_in(&root).unwrap();
    drop(listener);
    remove_owned_socket(&path, identity);
    drop(lock);
    drop(inherited);
    remove_root(&root);
}

#[test]
fn a_stopped_owned_listener_cannot_leave_the_published_capability_enabled() {
    use super::super::super::{capability, Capability, RecordHotkeyState, Runtime};

    let root = private_root();
    let service = Service::start_in(
        root.clone(),
        || {},
        |_| {},
        |_listener, _stop, _alive, _callback, _on_failure| thread::Builder::new().spawn(|| {}),
    )
    .unwrap();
    for _ in 0..20 {
        if service.worker.as_ref().unwrap().is_finished() {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(service.worker.as_ref().unwrap().is_finished());

    let state = RecordHotkeyState {
        capability: std::sync::Mutex::new(Capability::gnome("configured", true, None)),
        runtime: std::sync::Mutex::new(Runtime {
            service: Some(service),
        }),
    };
    for published in ["configured", "observed"] {
        *state.capability.lock().unwrap() = Capability::gnome(published, true, None);
        let actual = capability(&state);
        assert_eq!(
            actual.state, "disabled",
            "stale {published} after worker exit"
        );
        assert!(!actual.enabled);
        assert_eq!(actual.scope, "focused_only");
    }
    drop(state);
    remove_root(&root);
}
