use super::*;
#[cfg(any(unix, windows))]
use std::fs;
use std::time::Duration;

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
async fn wait_for_pid(path: &std::path::Path) -> i32 {
    for _ in 0..100 {
        if let Ok(contents) = fs::read_to_string(path) {
            if let Ok(pid) = contents.trim().parse() {
                return pid;
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("grandchild pid file was not written: {}", path.display());
}

#[cfg(unix)]
async fn assert_gone(pid: i32) {
    for _ in 0..100 {
        let result = unsafe { libc::kill(pid, 0) };
        if result == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("grandchild {pid} survived owned-process cleanup");
}

#[cfg(unix)]
#[tokio::test]
async fn exited_leader_reserves_group_until_hard_stop() {
    let mut command = Command::new("true");
    tree::configure(&mut command).unwrap();
    let mut child = command.spawn().unwrap();
    let pid = child.id().unwrap() as i32;
    let mut tree = ProcessTree::establish(&child).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while !tree.exit_ready(&child).unwrap() {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "leader was reaped early");
    tree.hard_stop().unwrap();
    assert!(child.wait().await.unwrap().success());
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_stops_and_reaps_a_child_tree() {
    let temp = tempfile::tempdir().unwrap();
    let pid_file = temp.path().join("grandchild.pid");
    let cancellation = JobCancellation::test_active();
    let control = ProcessControl::with_cancellation(Duration::from_secs(5), cancellation.clone());
    let mut command = tree_command(&pid_file);
    let task = tokio::spawn(async move { run_owned(&mut command, None, &control).await });
    let pid = wait_for_pid(&pid_file).await;

    cancellation.request_cancel_with(JobCancellationReason::CancelledByUser);
    let error = task.await.unwrap().unwrap_err();
    assert_eq!(
        error.termination(),
        Some(ProcessTermination::Cancelled(
            JobCancellationReason::CancelledByUser
        ))
    );
    assert_gone(pid).await;
}

#[cfg(unix)]
#[tokio::test]
async fn job_cancel_waits_for_the_owned_tree_before_reporting_terminal() {
    let temp = tempfile::tempdir().unwrap();
    let pid_file = temp.path().join("job-grandchild.pid");
    let jobs = crate::jobs::JobManager::new(crate::events::EventBus::new());
    let job = jobs.create("process-test");
    let job_id = job.job_id.clone();
    let mut command = tree_command(&pid_file);
    jobs.spawn(&job_id, async move {
        let _ = run_owned(
            &mut command,
            None,
            &ProcessControl::for_operation(Duration::from_secs(5)),
        )
        .await;
    });
    let pid = wait_for_pid(&pid_file).await;

    // A slow owned tree can outlast one cancellation call; retry pending replies
    // as the API advises, but still require a terminal answer within 30 seconds.
    let cancelled = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            match jobs.abort(&job_id).await {
                Ok(cancelled) => break cancelled,
                Err(error) if error.code == "job_cancel_pending" => {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                Err(error) => panic!("unexpected cancellation error: {error:?}"),
            }
        }
    })
    .await
    .expect("cancellation did not finish within 30 seconds");
    assert!(cancelled);
    assert_gone(pid).await;
    let record = jobs.get(&job_id).unwrap();
    assert_eq!(record.outcome, Some(crate::jobs::JobOutcome::Cancelled));
    assert_eq!(
        record.outcome_reason,
        Some(crate::jobs::JobOutcomeReason::UserCancelled)
    );
}

#[tokio::test]
async fn pending_job_cancel_does_not_publish_a_terminal_outcome() {
    use std::sync::Arc;
    use tokio::sync::Notify;

    let jobs = crate::jobs::JobManager::new(crate::events::EventBus::new());
    jobs.set_drain_timeout_for_test(Duration::from_millis(500));
    let job = jobs.create("process-test");
    let job_id = job.job_id.clone();
    let started = Arc::new(Notify::new());
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let signal = started.clone();
    jobs.spawn(&job_id, async move {
        let _ = crate::dispatch::run_blocking("test.blocking_worker", move || {
            signal.notify_one();
            release_rx.recv().expect("test releases worker");
            Ok(())
        })
        .await;
    });
    started.notified().await;

    let error = jobs.abort(&job_id).await.unwrap_err();
    assert_eq!(error.code, "job_cancel_pending");
    let record = jobs.get(&job_id).unwrap();
    assert_eq!(record.state, crate::jobs::JobState::Queued);
    assert_eq!(record.outcome, None);

    release_tx.send(()).unwrap();
    assert!(jobs.abort(&job_id).await.unwrap());
    let record = jobs.get(&job_id).unwrap();
    assert_eq!(record.outcome, Some(crate::jobs::JobOutcome::Cancelled));
}

#[cfg(unix)]
#[tokio::test]
async fn deadline_stops_and_reaps_a_child_tree() {
    let temp = tempfile::tempdir().unwrap();
    let pid_file = temp.path().join("grandchild.pid");
    let control = ProcessControl::with_cancellation(
        Duration::from_millis(80),
        JobCancellation::test_active(),
    );
    let mut command = tree_command(&pid_file);
    let task = tokio::spawn(async move { run_owned(&mut command, None, &control).await });
    let pid = wait_for_pid(&pid_file).await;

    let error = task.await.unwrap().unwrap_err();
    assert_eq!(
        error.termination(),
        Some(ProcessTermination::DeadlineExceeded)
    );
    assert_gone(pid).await;
}

#[cfg(unix)]
#[tokio::test]
async fn deadline_interrupts_a_blocked_stdin_write_and_reaps() {
    let mut command = Command::new("sh");
    command.args(["-c", "sleep 60"]);
    let started = tokio::time::Instant::now();
    let payload = vec![b'x'; 4 * 1024 * 1024];
    let error = run_owned(
        &mut command,
        Some(&payload),
        &ProcessControl::with_cancellation(
            Duration::from_millis(80),
            JobCancellation::test_active(),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.termination(),
        Some(ProcessTermination::DeadlineExceeded)
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "blocked stdin write ignored the operation deadline"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn leader_exit_cannot_leave_an_owned_grandchild_holding_pipes_open() {
    let temp = tempfile::tempdir().unwrap();
    let pid_file = temp.path().join("grandchild.pid");
    let mut command = Command::new("sh");
    command.args([
        "-c",
        "sleep 60 & child=$!; printf '%s' \"$child\" > \"$1\"; exit 0",
        "sh",
        &pid_file.display().to_string(),
    ]);
    let output = run_owned(
        &mut command,
        None,
        &ProcessControl::with_cancellation(Duration::from_secs(5), JobCancellation::test_active()),
    )
    .await
    .unwrap();
    let pid = wait_for_pid(&pid_file).await;
    assert!(output.status.success());
    assert_gone(pid).await;
}

#[cfg(unix)]
#[tokio::test]
async fn tree_stop_failure_still_kills_and_reaps_the_direct_child() {
    let mut command = Command::new("sh");
    command.args(["-c", "sleep 60"]);
    tree::configure(&mut command).unwrap();
    let mut child = command.spawn().unwrap();
    let mut tree = ProcessTree::failing_for_test(&child).unwrap();

    let error = cleanup::stop_and_wait(&mut child, &mut tree)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("tree stop failed"));
    assert!(child.try_wait().unwrap().is_some(), "child was not reaped");
}

#[cfg(windows)]
async fn wait_for_windows_pid(path: &std::path::Path) -> u32 {
    for _ in 0..100 {
        if let Ok(contents) = fs::read_to_string(path) {
            if let Ok(pid) = contents.trim().parse() {
                return pid;
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!(
        "immediate grandchild pid file was not written: {}",
        path.display()
    );
}

#[cfg(windows)]
async fn assert_windows_process_gone(pid: u32) {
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
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("immediate grandchild {pid} escaped the Windows Job Object");
}

#[cfg(windows)]
#[tokio::test]
async fn suspended_job_claim_contains_an_immediate_grandchild() {
    if let Some(path) = std::env::var_os("CUT_SERVER_IMMEDIATE_GRANDCHILD_PID_FILE") {
        let mut grandchild = Command::new("cmd.exe");
        grandchild
            .args(["/C", "ping -n 60 127.0.0.1 >NUL"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(false);
        let grandchild = grandchild.spawn().expect("start immediate grandchild");
        fs::write(path, grandchild.id().unwrap().to_string())
            .expect("write immediate grandchild PID");
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let pid_file = temp.path().join("immediate-grandchild.pid");
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args([
        "--exact",
        "jobs::process::tests::suspended_job_claim_contains_an_immediate_grandchild",
        "--nocapture",
    ]);
    command.env("CUT_SERVER_IMMEDIATE_GRANDCHILD_PID_FILE", &pid_file);
    let output = run_owned(
        &mut command,
        None,
        &ProcessControl::with_cancellation(Duration::from_secs(5), JobCancellation::test_active()),
    )
    .await
    .unwrap();
    let pid = wait_for_windows_pid(&pid_file).await;
    assert!(output.status.success());
    assert_windows_process_gone(pid).await;
}

#[tokio::test]
async fn caps_retained_diagnostics_while_draining_pipes() {
    #[cfg(windows)]
    if std::env::var_os("CUT_SERVER_DIAGNOSTICS_FIXTURE").is_some() {
        use std::io::Write;

        // Write the same payload in bulk, without PowerShell startup or console conversion.
        let payload = vec![b'0'; 600000];
        let mut stdout = std::io::stdout().lock();
        stdout.write_all(&payload).unwrap();
        stdout.flush().unwrap();
        let mut stderr = std::io::stderr().lock();
        stderr.write_all(&payload).unwrap();
        stderr.flush().unwrap();
        return;
    }

    #[cfg(unix)]
    let mut command = {
        let mut command = Command::new("sh");
        command.args([
            "-c",
            "head -c 600000 /dev/zero; head -c 600000 /dev/zero >&2",
        ]);
        command
    };
    #[cfg(windows)]
    let mut command = {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args([
            "--exact",
            "jobs::process::tests::caps_retained_diagnostics_while_draining_pipes",
            "--nocapture",
        ]);
        command.env("CUT_SERVER_DIAGNOSTICS_FIXTURE", "1");
        command
    };
    #[cfg(not(any(unix, windows)))]
    return;

    let started = std::time::Instant::now();
    let output = run_owned(
        &mut command,
        None,
        &ProcessControl::with_cancellation(Duration::from_secs(5), JobCancellation::test_active()),
    )
    .await
    .unwrap_or_else(|error| {
        panic!(
            "diagnostics fixture failed after {:?}; original error={error:?}",
            started.elapsed()
        )
    });
    assert!(output.status.success());
    assert_eq!(output.stdout.len(), OUTPUT_CAP_BYTES);
    assert_eq!(output.stderr.len(), OUTPUT_CAP_BYTES);
    assert!(output.stdout_truncated);
    assert!(output.stderr_truncated);
    eprintln!(
        "diagnostics fixture retained stdout={} stderr={}, both truncated, successful exit; elapsed={:?}",
        output.stdout.len(),
        output.stderr.len(),
        started.elapsed()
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

#[tokio::test]
async fn a_child_that_exits_before_reading_its_input_reports_its_own_status_and_stderr() {
    // Far more than any pipe buffer (Windows pipes grow), so the write cannot finish
    // before the child is gone.
    let input = vec![b'x'; 16 * 1024 * 1024];
    let mut command = exits_without_reading_stdin();
    let output = run_owned(
        &mut command,
        Some(&input),
        &ProcessControl::with_cancellation(Duration::from_secs(10), JobCancellation::test_active()),
    )
    .await
    .expect("a broken pipe must not replace the child's own exit status");
    assert_eq!(output.status.code(), Some(7));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no-input-wanted"));
}

/// Multi-threaded job child starts must stay on `posix_spawn` rather than
/// falling back to `fork()`, which can abort in macOS `libSystem_atfork_child`
/// before `exec` runs.
#[cfg(unix)]
#[test]
fn multi_threaded_job_spawns_never_call_fork() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::sync::Barrier;
    use tokio::task::JoinSet;

    const SUBPROCESS_ENV: &str = "SHELLX_CUT_JOBS_FORK_PROBE";
    const TASKS: usize = 8;
    const SPAWNS_PER_TASK: usize = 16;

    static FORK_PREPARE_CALLS: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn record_fork_prepare() {
        FORK_PREPARE_CALLS.fetch_add(1, Ordering::Relaxed);
    }

    if std::env::var_os(SUBPROCESS_ENV).is_none() {
        let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args(["multi_threaded_job_spawns_never_call_fork", "--nocapture"])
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
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(TASKS)
        .enable_all()
        .build()
        .expect("build multi-thread runtime");
    runtime.block_on(async {
        let barrier = Arc::new(Barrier::new(TASKS));
        let mut set = JoinSet::new();
        for _ in 0..TASKS {
            let barrier = Arc::clone(&barrier);
            set.spawn(async move {
                barrier.wait().await;
                let mut sleeper = Command::new("sleep");
                sleeper.arg("30");
                tree::configure(&mut sleeper).expect("configure sleeper");
                let mut child = sleeper.spawn().expect("spawn sleep probe");
                let pid = child.id().expect("sleep pid") as i32;
                let mut pgid_tree = ProcessTree::establish(&child).expect("establish tree");
                assert_eq!(unsafe { libc::getpgid(pid) }, pid);
                pgid_tree.hard_stop().expect("stop sleep probe");
                let _ = child.wait().await;

                // This deadline only bounds a hang; the assertion is that no spawn calls fork.
                let control = ProcessControl::with_cancellation(
                    Duration::from_secs(60),
                    JobCancellation::test_active(),
                );
                for _ in 0..SPAWNS_PER_TASK {
                    let mut command = Command::new("true");
                    let output = run_owned(&mut command, None, &control)
                        .await
                        .expect("spawn bounded job helper");
                    assert!(output.status.success());
                }
            });
        }
        while let Some(joined) = set.join_next().await {
            joined.expect("worker task");
        }
    });
    let forks = FORK_PREPARE_CALLS.load(Ordering::Acquire);
    assert_eq!(
        forks, 0,
        "multi-threaded job spawns called fork() {forks} times"
    );
}

#[cfg(unix)]
#[path = "process_media_pipe_tests.rs"]
mod media_pipe;
