//! Startup regression: a desktop engine can still answer while its old shell
//! is gone and its take is saving. It must finish before a fresh engine starts.
use super::*;
use std::path::Path;

const FIXTURE_ADDR: &str = "CUT_RELAUNCH_FIXTURE_ADDR";
const FIXTURE_READY: &str = "CUT_RELAUNCH_FIXTURE_READY";
const FIXTURE_INSTANCE: &str = "relaunch-fixture-inst";
const FIXTURE_SECRET: [u8; 32] = [0x42u8; 32];

#[test]
fn previous_desktop_engine_fixture() {
    if std::env::var_os("CUT_RELAUNCH_LIVE_PARENT_HOLD").is_some() {
        std::thread::sleep(Duration::from_millis(1500));
        return;
    }
    let Ok(addr) = std::env::var(FIXTURE_ADDR) else {
        return;
    };
    let listener = TcpListener::bind(&addr).unwrap();
    listener.set_nonblocking(true).unwrap();
    std::fs::write(std::env::var(FIXTURE_READY).unwrap(), b"ready").unwrap();
    let until = Instant::now() + Duration::from_millis(900);
    while Instant::now() < until {
        if let Ok((mut stream, _)) = listener.accept() {
            // Windows can inherit the nonblocking listener mode before the GET arrives.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            let mut request = [0u8; 2048];
            let read = stream.read(&mut request).unwrap_or(0);
            let request = String::from_utf8_lossy(&request[..read]);
            let first_line = request.lines().next().unwrap_or("");
            let parent = if std::env::var_os("CUT_RELAUNCH_STANDALONE").is_some() {
                serde_json::Value::Null
            } else {
                serde_json::json!(std::env::var("CUT_RELAUNCH_OLD_PARENT")
                    .unwrap()
                    .parse::<u32>()
                    .unwrap())
            };
            let body = if first_line.starts_with("GET /api/agent") {
                let mut obj = serde_json::json!({"product":"ShellX Cut", "version":env!("CARGO_PKG_VERSION"),
                    "instance": FIXTURE_INSTANCE, "process_id":std::process::id(), "desktop_parent_pid":parent});
                if let Some(proof) = engine_adoption::test_proof_from_request(
                    first_line,
                    &FIXTURE_SECRET,
                    FIXTURE_INSTANCE,
                    &addr,
                ) {
                    obj["adoption_proof"] = serde_json::json!(proof);
                }
                obj.to_string()
            } else {
                r#"{"verbs":["project.state"]}"#.to_string()
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn pick_from_previous_engine(
    home: &Path,
    use_recorded: bool,
    standalone: bool,
) -> ((String, bool), Duration) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    drop(listener);
    let ready = home.join("ready");
    engine_adoption::write_test_adoption_record(home, &addr, FIXTURE_INSTANCE, &FIXTURE_SECRET);
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "relaunch_tests::previous_desktop_engine_fixture",
            "--nocapture",
        ])
        .env(FIXTURE_ADDR, &addr)
        .env(FIXTURE_READY, &ready)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if standalone {
        command.env("CUT_RELAUNCH_STANDALONE", "1");
    }
    let mut retired = crate::spawn_gate::spawn(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "relaunch_tests::previous_desktop_engine_fixture"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    )
    .unwrap();
    let old_parent = retired.id();
    assert!(retired.wait().unwrap().success());
    command.env("CUT_RELAUNCH_OLD_PARENT", old_parent.to_string());
    let mut child = crate::spawn_gate::spawn(&mut command).unwrap();
    let reaper = std::thread::spawn(move || child.wait().unwrap());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready.exists() {
        assert!(Instant::now() < deadline, "fixture did not listen");
        std::thread::sleep(Duration::from_millis(5));
    }
    let started = Instant::now();
    let selected = if use_recorded {
        pick_engine_addr()
    } else {
        pick_engine_addr_for(&addr)
    };
    let waited = started.elapsed();
    assert!(reaper.join().unwrap().success());
    let _ = std::fs::remove_file(ready);
    (selected.unwrap(), waited)
}

#[test]
fn relaunch_waits_for_previous_desktop_engine_instead_of_adopting_it() {
    if let Some(home) = std::env::var_os("CUT_RELAUNCH_ISOLATED_HOME") {
        let ((_, reused), waited) = pick_from_previous_engine(Path::new(&home), false, false);
        assert!(
            !reused,
            "the previous shell's engine must finish before startup, never be adopted"
        );
        assert!(
            waited >= Duration::from_millis(500),
            "the saving engine was not waited for: {waited:?}"
        );
        return;
    }
    run_isolated_child_test(
        "relaunch_tests::relaunch_waits_for_previous_desktop_engine_instead_of_adopting_it",
        "wait-prev",
    );
}

#[test]
fn standalone_engine_is_still_adopted_without_waiting_for_its_exit() {
    if let Some(home) = std::env::var_os("CUT_RELAUNCH_ISOLATED_HOME") {
        let ((_, reused), waited) = pick_from_previous_engine(Path::new(&home), false, true);
        assert!(reused, "standalone engine adoption must keep working");
        assert!(
            waited < Duration::from_millis(700),
            "standalone adoption waited for exit: {waited:?}"
        );
        return;
    }
    run_isolated_child_test(
        "relaunch_tests::standalone_engine_is_still_adopted_without_waiting_for_its_exit",
        "standalone",
    );
}

fn run_isolated_child_test(test_name: &str, case: &str) {
    let root = std::env::temp_dir().join(format!("cut-relaunch-{case}-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let output = crate::spawn_gate::output(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test_name, "--nocapture"])
            .env("SHELLX_CUT_HOME", &root)
            .env("CUT_RELAUNCH_ISOLATED_HOME", &root),
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn recorded_alternate_engine_is_waited_for_before_default_port_selection() {
    if let Some(home) = std::env::var_os("CUT_RELAUNCH_ISOLATED_HOME") {
        let ((_, reused), waited) = pick_from_previous_engine(Path::new(&home), true, false);
        assert!(!reused);
        assert!(
            waited >= Duration::from_millis(500),
            "recorded engine was not waited for: {waited:?}"
        );
        return;
    }
    run_isolated_child_test(
        "relaunch_tests::recorded_alternate_engine_is_waited_for_before_default_port_selection",
        "alternate",
    );
}

#[test]
fn normal_start_does_not_wait_or_show_previous_recording_status() {
    if let Some(home) = std::env::var_os("CUT_RELAUNCH_ISOLATED_HOME") {
        let home = PathBuf::from(home);
        assert!(!previous_engine::waiting());
        let started = Instant::now();
        let (addr, reuse) = pick_engine_addr().unwrap();
        let elapsed = started.elapsed();
        assert!(!reuse);
        assert!(addr.starts_with("127.0.0.1:"));
        assert!(!previous_engine::waiting());
        assert!(
            elapsed < Duration::from_millis(500),
            "normal start took too long: {elapsed:?}"
        );
        // An empty discovery file behaves the same as a missing file.
        std::fs::write(home.join("engine.addr"), "   \n").unwrap();
        let started = Instant::now();
        let (_, reuse_empty) = pick_engine_addr().unwrap();
        assert!(!reuse_empty);
        assert!(!previous_engine::waiting());
        assert!(started.elapsed() < Duration::from_millis(500));
        return;
    }
    run_isolated_child_test(
        "relaunch_tests::normal_start_does_not_wait_or_show_previous_recording_status",
        "normal",
    );
    let fallback = include_str!("../../fallback/index.html");
    assert!(fallback.contains("waiting_for_previous_recording"));
    assert!(fallback.contains("Finishing the previous recording..."));
}

#[test]
fn live_previous_desktop_window_is_refused_without_stopping_its_engine() {
    if let Some(home) = std::env::var_os("CUT_RELAUNCH_ISOLATED_HOME") {
        let home = PathBuf::from(home);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        drop(listener);
        engine_adoption::write_test_adoption_record(
            &home,
            &addr,
            FIXTURE_INSTANCE,
            &FIXTURE_SECRET,
        );
        let ready = home.join("ready");
        let mut live_parent = crate::spawn_gate::spawn(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "relaunch_tests::previous_desktop_engine_fixture"])
                .env("CUT_RELAUNCH_LIVE_PARENT_HOLD", "1")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )
        .unwrap();
        let mut engine = crate::spawn_gate::spawn(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "relaunch_tests::previous_desktop_engine_fixture",
                    "--nocapture",
                ])
                .env(FIXTURE_ADDR, &addr)
                .env(FIXTURE_READY, &ready)
                .env("CUT_RELAUNCH_OLD_PARENT", live_parent.id().to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )
        .unwrap();
        let reaper = std::thread::spawn(move || engine.wait().unwrap());
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready.exists() {
            assert!(Instant::now() < deadline, "fixture did not listen");
            std::thread::sleep(Duration::from_millis(5));
        }
        let error = pick_engine_addr_for(&addr).unwrap_err();
        assert!(error.contains("Another ShellX Cut window is still open"));
        assert!(reaper.join().unwrap().success());
        let _ = live_parent.kill();
        let _ = live_parent.wait();
        let _ = std::fs::remove_file(ready);
        return;
    }
    run_isolated_child_test(
        "relaunch_tests::live_previous_desktop_window_is_refused_without_stopping_its_engine",
        "live-parent",
    );
}

#[test]
fn stale_non_cut_http_occupant_on_recorded_addr_does_not_block_startup() {
    if let Some(home) = std::env::var_os("CUT_RELAUNCH_ISOLATED_HOME") {
        let occupant = TcpListener::bind("127.0.0.1:0").unwrap();
        let occupied = occupant.local_addr().unwrap().to_string();
        let responder = occupant.try_clone().unwrap();
        let reply = std::thread::spawn(move || {
            let (mut stream, _) = responder.accept().unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        });
        std::fs::write(
            PathBuf::from(home).join("engine.addr"),
            format!("{occupied}\n"),
        )
        .unwrap();
        let started = Instant::now();
        let (selected, reuse) = pick_engine_addr().unwrap();
        reply.join().unwrap();
        assert!(!reuse);
        assert_ne!(selected, occupied);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "stale non-cut port blocked startup: {:?}",
            started.elapsed()
        );
        return;
    }
    run_isolated_child_test(
        "relaunch_tests::stale_non_cut_http_occupant_on_recorded_addr_does_not_block_startup",
        "stale-non-cut",
    );
}

#[test]
fn handover_busy_sets_waiting_state_and_times_out_cleanly() {
    if std::env::var_os("CUT_RELAUNCH_ISOLATED_HOME").is_some() {
        let mut saw_waiting = false;
        let result: Result<(), String> =
            retry_engine_start_with_budget(Duration::from_millis(60), || {
                if previous_engine::waiting() {
                    saw_waiting = true;
                }
                Err(ENGINE_HANDOVER_BUSY.to_string())
            });
        assert!(
            saw_waiting,
            "waiting flag must be visible during handover retries"
        );
        assert!(
            !previous_engine::waiting(),
            "waiting flag must clear after timeout"
        );
        let error = result.unwrap_err();
        assert!(error.contains("previous local engine is not responding"));
        assert!(error.contains("Nothing was stopped or changed"));
        return;
    }
    run_isolated_child_test(
        "relaunch_tests::handover_busy_sets_waiting_state_and_times_out_cleanly",
        "handover-timeout",
    );
}

#[test]
fn invalid_recorded_origin_fails_closed() {
    if let Some(home) = std::env::var_os("CUT_RELAUNCH_ISOLATED_HOME") {
        std::fs::write(PathBuf::from(home).join("engine.addr"), "192.0.2.10:6161\n").unwrap();
        assert!(pick_engine_addr().is_err());
        return;
    }
    run_isolated_child_test(
        "relaunch_tests::invalid_recorded_origin_fails_closed",
        "invalid-origin",
    );
}

#[test]
fn bundled_status_page_can_read_engine_state_without_granting_it_to_remote_content() {
    let capability: serde_json::Value =
        serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
    let permissions = capability["permissions"].as_array().unwrap();
    assert!(
        permissions
            .iter()
            .any(|permission| permission == "allow-engine-status"),
        "the local startup page must be allowed to read its engine status"
    );
    assert!(
        capability.get("remote").is_none(),
        "startup status permission must stay local"
    );
    let permission = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("permissions/engine-status.toml"),
    )
    .unwrap_or_default();
    assert!(permission.contains("commands.allow = [\"engine_status\"]"));
}
