use super::*;
use std::time::Duration;

#[cfg(unix)]
#[path = "frame_tests.rs"]
mod frames;

#[cfg(unix)]
#[path = "tool_missing_tests.rs"]
mod tool_missing;

#[cfg(any(unix, windows))]
use std::fs;

#[cfg(unix)]
fn tree_command(pid_file: &std::path::Path) -> Command {
    let mut command = Command::new("sh");
    command.args([
        "-c",
        "sleep 60 & child=$!; printf '%s' \"$child\" > \"$1\"; wait \"$child\"",
        "sh",
        &pid_file.display().to_string(),
    ]);
    command
}

#[cfg(unix)]
fn wait_for_pid(path: &std::path::Path) -> i32 {
    for _ in 0..100 {
        if let Ok(pid) = fs::read_to_string(path)
            .and_then(|text| text.trim().parse().map_err(std::io::Error::other))
        {
            return pid;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("grandchild pid file was not written: {}", path.display());
}

#[cfg(unix)]
fn assert_gone(pid: i32) {
    for _ in 0..100 {
        let result = unsafe { libc::kill(pid, 0) };
        if result == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("grandchild {pid} survived render process cleanup");
}

#[cfg(unix)]
#[test]
fn cancellation_reaps_the_ffmpeg_child_tree() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("grandchild.pid");
    let cancelled = Arc::new(AtomicBool::new(false));
    let probe = cancelled.clone();
    let control = RenderProcessControl::bounded(Duration::from_secs(5), move || {
        probe.load(Ordering::Acquire)
    });
    let task = std::thread::spawn({
        let mut command = tree_command(&pid_file);
        move || {
            with_render_process_control(&control, || {
                command_output_with_current_control(&mut command, "test render")
            })
        }
    });
    let pid = wait_for_pid(&pid_file);
    cancelled.store(true, Ordering::Release);
    let error = task.join().unwrap().unwrap_err();
    assert_eq!(error.code, error_codes::RENDER_CANCELLED);
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("Start the job again when you are ready.")
    );
    assert_gone(pid);
}

#[cfg(unix)]
#[test]
fn deadline_reaps_the_ffmpeg_child_tree() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("deadline-grandchild.pid");
    let task = std::thread::spawn({
        let mut command = tree_command(&pid_file);
        move || {
            command_output_with_control(
                &mut command,
                &RenderProcessControl::bounded(Duration::from_millis(80), || false),
                "test render",
            )
        }
    });
    let pid = wait_for_pid(&pid_file);
    let error = task.join().unwrap().unwrap_err();
    assert_eq!(error.code, error_codes::FFMPEG);
    assert_eq!(error.message, "operation timed out");
    assert_gone(pid);
}

#[cfg(unix)]
#[test]
fn bounded_probe_uses_the_active_render_deadline() {
    let started = std::time::Instant::now();
    let error = with_render_process_control(
        &RenderProcessControl::bounded(Duration::from_millis(80), || false),
        || {
            let mut command = Command::new("sh");
            command.args(["-c", "sleep 60"]);
            run_bounded_command(&mut command, "test owned probe")
        },
    )
    .unwrap_err();
    assert_eq!(error.message, "operation timed out");
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[cfg(unix)]
#[test]
fn leader_exit_cannot_leave_a_render_grandchild_holding_pipes() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("grandchild.pid");
    let mut command = Command::new("sh");
    command.args([
        "-c",
        "sleep 60 & child=$!; printf '%s' \"$child\" > \"$1\"; exit 0",
        "sh",
        &pid_file.display().to_string(),
    ]);
    let started = std::time::Instant::now();
    let output = command_output_with_control(
        &mut command,
        &RenderProcessControl::bounded(Duration::from_secs(5), || false),
        "test render",
    )
    .unwrap();
    assert!(output.status.success());
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_gone(wait_for_pid(&pid_file));
}

#[cfg(unix)]
#[test]
fn output_is_capped_while_the_process_is_drained() {
    let mut command = Command::new("sh");
    command.args([
        "-c",
        "head -c 600000 /dev/zero; head -c 600000 /dev/zero >&2",
    ]);
    let output = command_output_with_control(
        &mut command,
        &RenderProcessControl::bounded(Duration::from_secs(5), || false),
        "test render",
    )
    .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout.len(), OUTPUT_CAP_BYTES);
    assert_eq!(output.stderr.len(), OUTPUT_CAP_BYTES);
}

#[cfg(unix)]
#[test]
fn unread_stdin_cannot_bypass_the_owned_deadline() {
    let mut command = Command::new("sh");
    command.args(["-c", "sleep 60"]);
    let input = vec![b'x'; 512 * 1024];
    let started = std::time::Instant::now();
    let error = run_owned_command_with_input(
        &mut command,
        &input,
        &RenderProcessControl::bounded(Duration::from_millis(80), || false),
        "test unread stdin",
        None,
    )
    .unwrap_err();
    assert_eq!(error.code, error_codes::FFMPEG);
    assert_eq!(error.message, "operation timed out");
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[cfg(unix)]
#[test]
fn owned_stdin_command_streams_bounded_stderr_lines() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let progress = seen.clone();
    let observer: ProcessStderrLineObserver = Arc::new(move |line| {
        progress.lock().unwrap().push(line.to_string());
    });
    let mut command = Command::new("sh");
    command.args([
        "-c",
        "cat >/dev/null; printf '[instruments] PROGRESS 0.5 analysis\\n' >&2; printf ok",
    ]);
    let output = run_owned_command_with_input(
        &mut command,
        br#"{\"instrument\":\"test\"}"#,
        &RenderProcessControl::bounded(Duration::from_secs(5), || false),
        "test streamed stderr",
        Some(observer),
    )
    .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"ok");
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        ["[instruments] PROGRESS 0.5 analysis"]
    );
}

#[cfg(windows)]
fn wait_for_windows_pid(path: &std::path::Path) -> u32 {
    for _ in 0..100 {
        if let Ok(pid) = fs::read_to_string(path)
            .and_then(|text| text.trim().parse().map_err(std::io::Error::other))
        {
            return pid;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!(
        "immediate grandchild pid file was not written: {}",
        path.display()
    );
}

#[cfg(windows)]
fn assert_windows_process_gone(pid: u32) {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    for _ in 0..100 {
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return;
        }
        let mut exit_code = 0;
        let exited = unsafe { GetExitCodeProcess(process, &mut exit_code) } != 0
            && exit_code != STILL_ACTIVE as u32;
        unsafe { CloseHandle(process) };
        if exited {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("immediate grandchild {pid} escaped the render Job Object");
}

#[cfg(windows)]
#[test]
fn suspended_job_claim_contains_an_immediate_render_grandchild() {
    const PID_FILE: &str = "CUT_MEDIA_JOB_FIXTURE_PID_FILE";
    const DESCENDANT: &str = "CUT_MEDIA_JOB_FIXTURE_DESCENDANT";
    const TEST: &str =
        "ffmpeg::process::tests::suspended_job_claim_contains_an_immediate_render_grandchild";

    if std::env::var_os(DESCENDANT).is_some() {
        std::thread::sleep(Duration::from_secs(60));
        return;
    }
    if let Some(pid_file) = std::env::var_os(PID_FILE) {
        // Keep inherited output pipes open until the owning Job closes this live child.
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env(DESCENDANT, "1")
            .spawn()
            .unwrap();
        assert!(child.try_wait().unwrap().is_none());
        fs::write(pid_file, child.id().to_string()).unwrap();
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("immediate-grandchild.pid");
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", TEST, "--nocapture"])
        .env(PID_FILE, &pid_file);
    let started = std::time::Instant::now();
    let output = command_output_with_control(
        &mut command,
        &RenderProcessControl::bounded(Duration::from_secs(5), || false),
        "test render",
    )
    .unwrap_or_else(|error| {
        panic!(
            "render Job fixture failed after {:?}; descendant PID={:?}; original error={error:?}",
            started.elapsed(),
            fs::read_to_string(&pid_file)
        )
    });
    assert!(
        output.status.success(),
        "render Job fixture exited {:?} after {:?}; descendant PID={:?}; stdout={:?}; stderr={:?}",
        output.status,
        started.elapsed(),
        fs::read_to_string(&pid_file),
        output.stdout,
        output.stderr
    );
    let pid = wait_for_windows_pid(&pid_file);
    assert_windows_process_gone(pid);
    eprintln!(
        "render Job fixture: descendant PID={pid} was live before parent exit and is now gone; elapsed={:?}",
        started.elapsed()
    );
}

#[cfg(unix)]
#[test]
fn owned_stdout_observes_all_rows_beyond_retained_diagnostics() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let count = Arc::new(AtomicU64::new(0));
    let seen = count.clone();
    let mut command = Command::new("sh");
    command.args(["-c", "awk 'BEGIN { for (i=0; i<100000; i++) print \"frame|best_effort_timestamp=\" i; printf \"stream|time_base=1/24\" }'"]);
    let output = run_owned_command_with_stdout_lines(
        &mut command,
        &OwnedProcessControl::bounded(Duration::from_secs(5), || false),
        "test streamed stdout",
        Arc::new(move |line| {
            assert!(line.starts_with("frame|") || line == "stream|time_base=1/24");
            seen.fetch_add(1, Ordering::Relaxed);
        }),
    )
    .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout.len(), OUTPUT_CAP_BYTES);
    assert_eq!(count.load(Ordering::Relaxed), 100001);
}

#[cfg(unix)]
#[test]
fn stdout_observation_preserves_deadline_and_owned_tree_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("stdout-grandchild.pid");
    let mut command = tree_command(&pid_file);
    let error = run_owned_command_with_stdout_lines(
        &mut command,
        &OwnedProcessControl::bounded(Duration::from_millis(80), || false),
        "test streamed stdout deadline",
        Arc::new(|_| {}),
    )
    .unwrap_err();
    assert_eq!(error.message, "operation timed out");
    assert_gone(wait_for_pid(&pid_file));
}

#[test]
fn a_missing_media_tool_is_reported_as_missing_with_a_way_forward() {
    let dir = tempfile::tempdir().expect("temp dir");
    for stem in ["ffmpeg", "ffprobe"] {
        let mut command = Command::new(dir.path().join(stem));
        command.arg("-version");
        let error = run_bounded_command(&mut command, "probe media tool")
            .expect_err("a program that does not exist cannot start");
        assert_eq!(error.code, cut_core::error_codes::TOOL_MISSING, "{stem}");
        assert_eq!(error.message, format!("{stem} is not installed"));
        assert!(
            error.suggested_action.is_some(),
            "{stem} needs a way forward"
        );
    }
}

#[test]
fn another_missing_program_keeps_the_generic_spawn_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut command = Command::new(dir.path().join("not-a-media-tool"));
    let error = run_bounded_command(&mut command, "helper")
        .expect_err("a program that does not exist cannot start");
    assert_eq!(error.code, cut_core::error_codes::FFMPEG);
    assert_eq!(error.message, "helper failed");
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("Check the reported error and try the task again.")
    );
}

/// A command that prints a reason on stderr and exits with code 7 at once,
/// without ever reading its stdin.
fn exits_without_reading_stdin() -> Command {
    #[cfg(windows)]
    {
        let mut command = Command::new("cmd");
        command.args(["/c", "echo no-input-wanted 1>&2 & exit /b 7"]);
        command
    }
    #[cfg(not(windows))]
    {
        let mut command = Command::new("sh");
        command.args(["-c", "echo no-input-wanted >&2; exit 7"]);
        command
    }
}

#[test]
fn a_child_that_exits_before_reading_its_input_reports_its_own_status_and_stderr() {
    // The largest allowed request: more than a pipe buffer, so the write cannot
    // finish before the child is gone. Every run ends in a broken pipe.
    let input = vec![b'x'; 1024 * 1024];
    let mut command = exits_without_reading_stdin();
    let output = run_owned_command_with_input(
        &mut command,
        &input,
        &OwnedProcessControl::bounded(Duration::from_secs(10), || false),
        "test stdin that nobody reads",
        None,
    )
    .expect("a broken pipe must not replace the child's own exit status");
    assert_eq!(output.status.code(), Some(7));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no-input-wanted"));
}

/// A suspended render child is not an exited one (macOS waitid reports a stop
/// even when only exits are asked for).
#[cfg(unix)]
#[test]
fn a_stopped_child_is_not_ready_to_reap() {
    let mut command = Command::new("sleep");
    command.arg("30");
    let control = RenderProcessControl::bounded(Duration::from_secs(30), || false);
    let mut child = ManagedChild::spawn(&mut command, control, "stop test").unwrap();
    let pid = child.tree.group();
    unsafe { libc::kill(pid, libc::SIGSTOP) };
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        child.try_wait("stop test").unwrap(),
        None,
        "a stopped child is still running"
    );
    child.stop_and_reap("stop test").unwrap();
}

/// Multi-threaded render child starts must stay on `posix_spawn` rather than
/// falling back to `fork()`, which can abort in macOS `libSystem_atfork_child`
/// before `exec` runs.
#[cfg(unix)]
#[test]
fn multi_threaded_render_spawns_never_call_fork() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Barrier;

    const SUBPROCESS_ENV: &str = "SHELLX_CUT_MEDIA_FORK_PROBE";
    const THREADS: usize = 8;
    const SPAWNS_PER_THREAD: usize = 16;

    static FORK_PREPARE_CALLS: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn record_fork_prepare() {
        FORK_PREPARE_CALLS.fetch_add(1, Ordering::Relaxed);
    }

    if std::env::var_os(SUBPROCESS_ENV).is_none() {
        let output = Command::new(std::env::current_exe().expect("current test binary"))
            .args([
                "multi_threaded_render_spawns_never_call_fork",
                "--nocapture",
            ])
            .env(SUBPROCESS_ENV, "1")
            .output()
            .expect("re-exec fork probe");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "fork probe failed ({:?}):\nstdout:\n{stdout}\nstderr:\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    assert_eq!(
        unsafe { libc::pthread_atfork(Some(record_fork_prepare), None, None) },
        0,
        "register pthread_atfork prepare hook"
    );
    let barrier = Barrier::new(THREADS);
    std::thread::scope(|scope| {
        for _ in 0..THREADS {
            scope.spawn(|| {
                barrier.wait();
                // This limit only bounds a hang (a slow, loaded CI Mac needed more than 10 s);
                // the test proves that no spawn calls fork().
                let control = RenderProcessControl::bounded(Duration::from_secs(60), || false);
                let mut sleeper = Command::new("sleep");
                sleeper.arg("30");
                let mut active = ManagedChild::spawn(&mut sleeper, control.clone(), "pgid probe")
                    .expect("spawn sleep probe");
                let pid = active.tree.group();
                assert_eq!(unsafe { libc::getpgid(pid) }, pid);
                active
                    .stop_and_reap("pgid probe")
                    .expect("reap sleep probe");

                for _ in 0..SPAWNS_PER_THREAD {
                    let mut command = Command::new("true");
                    let output = command_output_with_control(&mut command, &control, "fork probe")
                        .expect("spawn bounded helper");
                    assert!(output.status.success());
                }
            });
        }
    });
    let forks = FORK_PREPARE_CALLS.load(Ordering::Acquire);
    assert_eq!(
        forks, 0,
        "multi-threaded media child spawns called fork() {forks} times"
    );
}

#[cfg(unix)]
#[test]
fn render_loop_timeout_with_cleanup_failure_keeps_cuts_own_cause_and_code() {
    struct ResetSeams;
    impl Drop for ResetSeams {
        fn drop(&mut self) {
            child::SKIP_STOP_FOR_TEST.with(|skip| skip.set(false));
            child::REAPER_START_FAILS.with(|fails| fails.set(false));
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("render-cleanup.pid");
    let pid_arg = pid_file.display().to_string();
    let error = std::thread::spawn(move || {
        child::SKIP_STOP_FOR_TEST.with(|skip| skip.set(true));
        child::REAPER_START_FAILS.with(|fails| fails.set(true));
        let _reset = ResetSeams;
        let mut command = Command::new("sh");
        command.args([
            "-c",
            "printf '%s' \"$$\" > \"$1\"; exec sleep 30",
            "sh",
            &pid_arg,
        ]);
        let control = RenderProcessControl::bounded(Duration::from_millis(20), || false);
        drive_with_control(&mut command, 0, &|_| {}, &control)
    })
    .join()
    .unwrap()
    .unwrap_err();

    if let Ok(text) = fs::read_to_string(&pid_file) {
        if let Ok(pid) = text.trim().parse::<libc::pid_t>() {
            unsafe {
                libc::kill(pid, libc::SIGKILL);
                libc::waitpid(pid, std::ptr::null_mut(), 0);
            }
        }
    }

    assert_eq!(error.code, error_codes::FFMPEG, "{error:?}");
    assert_eq!(
        error.cause, "ffmpeg render: the operation-wide deadline elapsed",
        "{error:?}"
    );
    assert!(
        !error.carries_outside_text() && error.marker.is_none(),
        "{error:?}"
    );
}
