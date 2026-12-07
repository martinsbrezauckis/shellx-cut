use super::*;
use std::time::Duration;

struct KillOnDrop(Option<libc::pid_t>);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            // Also runs on assertion failure. Check ownership without reaping
            // first, so a completed/reaped fixture cannot signal a reused PID.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let owned = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if owned == 0 {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
}

#[test]
fn stopped_child_reap_is_bounded_and_background_reaper_collects_it() {
    let mut command = Command::new("/bin/sleep");
    command.arg("30");
    let control = RenderProcessControl::bounded(Duration::from_secs(60), || false);
    let mut child = ManagedChild::spawn(&mut command, control, "reap fixture").unwrap();
    let pid = child.child.as_ref().unwrap().id() as libc::pid_t;
    let mut cleanup = KillOnDrop(Some(pid));
    child.skip_stop = true;

    let started = Instant::now();
    let error = child.stop_and_reap("reap fixture").unwrap_err();
    let elapsed = started.elapsed();
    assert!(
        elapsed >= REAP_GRACE,
        "returned before the reap grace: {elapsed:?}"
    );
    assert!(
        elapsed < STOP_GRACE * 2 + REAP_GRACE + Duration::from_secs(3),
        "cleanup blocked for {elapsed:?}"
    );
    assert!(error
        .to_string()
        .contains("did not finish exiting after it was stopped"));
    assert!(error.to_string().contains(&pid.to_string()));
    assert!(!child.reaped);
    assert!(child.child.is_none());
    // The seam suppressed both tree signals and the direct-child kill.
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0);

    let started = Instant::now();
    assert!(child.stop_and_reap("repeat cleanup").is_err());
    assert!(child.try_wait("repeat wait").is_err());
    drop(child);
    assert!(started.elapsed() < Duration::from_secs(1));

    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        // WNOWAIT observes without stealing the background thread's reap.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result == -1 {
            assert_eq!(
                io::Error::last_os_error().raw_os_error(),
                Some(libc::ECHILD)
            );
            cleanup.0 = None;
            break;
        }
        assert!(
            Instant::now() < until,
            "background reaper did not collect pid {pid}"
        );
        thread::sleep(PROCESS_POLL);
    }
}

#[test]
fn normally_stopped_child_is_reaped_without_handoff() {
    let mut command = Command::new("/bin/sleep");
    command.arg("30");
    let control = RenderProcessControl::bounded(Duration::from_secs(60), || false);
    let mut child = ManagedChild::spawn(&mut command, control, "normal stop fixture").unwrap();
    child.stop_and_reap("normal stop fixture").unwrap();
    assert!(child.reaped);
    assert!(child.tree_closed);
    assert!(child.child.as_mut().unwrap().try_wait().unwrap().is_some());
}

#[test]
fn failed_reaper_start_keeps_the_stopped_child_owned() {
    let mut command = Command::new("/bin/sleep");
    command.arg("30");
    let control = RenderProcessControl::bounded(Duration::from_secs(60), || false);
    let mut child = ManagedChild::spawn(&mut command, control, "reaper start fixture").unwrap();
    let pid = child.child.as_ref().unwrap().id() as libc::pid_t;
    let mut cleanup = KillOnDrop(Some(pid));
    child.skip_stop = true;

    REAPER_START_FAILS.with(|fails| fails.set(true));
    let error = child.stop_and_reap("reaper start fixture").unwrap_err();
    REAPER_START_FAILS.with(|fails| fails.set(false));
    assert!(error.to_string().contains("start child reaper"), "{error}");
    // The owner still holds the child: nothing was handed to a thread that
    // never started, so a later cleanup can still reap it.
    assert!(child.child.is_some(), "child owner was lost");
    assert!(!child.reaped);

    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    child.stop_and_reap("reaper start retry").unwrap();
    assert!(child.reaped);
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    assert_eq!(result, -1, "pid {pid} was not reaped");
    assert_eq!(
        io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
    cleanup.0 = None;
}

#[test]
fn wait_timeout_with_cleanup_failure_keeps_cuts_own_cause_and_code() {
    struct ResetReaper;
    impl Drop for ResetReaper {
        fn drop(&mut self) {
            REAPER_START_FAILS.with(|fails| fails.set(false));
        }
    }

    let mut command = Command::new("/bin/sleep");
    command.arg("30");
    let control = RenderProcessControl::bounded(Duration::from_millis(10), || false);
    let mut child = ManagedChild::spawn(&mut command, control, "wait cleanup fixture").unwrap();
    let pid = child.child.as_ref().unwrap().id() as libc::pid_t;
    let mut cleanup = KillOnDrop(Some(pid));
    child.skip_stop = true;

    thread::sleep(Duration::from_millis(20));
    REAPER_START_FAILS.with(|fails| fails.set(true));
    let _reset = ResetReaper;
    let error = child.wait("wait cleanup fixture").unwrap_err();
    drop(_reset);

    assert_eq!(error.code, error_codes::FFMPEG, "{error:?}");
    // The cleanup error goes to the engine log; Cut's timeout cause is
    // untouched and carries no outside words, so no provenance flag is set.
    assert_eq!(
        error.cause, "wait cleanup fixture: the operation-wide deadline elapsed",
        "{error:?}"
    );
    assert!(
        !error.carries_outside_text() && error.marker.is_none(),
        "{error:?}"
    );

    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    child.stop_and_reap("wait cleanup retry").unwrap();
    cleanup.0 = None;
}
