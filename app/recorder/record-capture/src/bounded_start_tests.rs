use super::run_bounded;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Stand-in for a native writer: records when it is released.
struct Owned(Arc<AtomicBool>);
impl Drop for Owned {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[test]
fn a_stalled_step_is_given_up_on_within_the_limit() {
    let (release, wait) = mpsc::channel::<()>();
    let started = Instant::now();
    let out = run_bounded(Duration::from_millis(100), move || {
        let _ = wait.recv(); // the stand-in never returns until released
        Ok::<(), String>(())
    });
    assert!(out.is_none(), "a stalled step must report no result");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the wait is bounded"
    );
    drop(release);
}

#[test]
fn a_value_that_arrives_after_the_caller_gave_up_is_released() {
    let released = Arc::new(AtomicBool::new(false));
    let (release, wait) = mpsc::channel::<()>();
    let flag = released.clone();
    let out = run_bounded(Duration::from_millis(50), move || {
        let _ = wait.recv();
        Ok::<Owned, String>(Owned(flag))
    });
    assert!(out.is_none());
    assert!(!released.load(Ordering::SeqCst), "still stalled");
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !released.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        released.load(Ordering::SeqCst),
        "the late writer is dropped, not leaked"
    );
}

#[test]
fn a_step_that_finishes_in_time_returns_its_value() {
    let out = run_bounded(Duration::from_secs(5), || Ok::<u32, String>(7));
    assert_eq!(out, Some(Ok(7)));
}

#[test]
fn a_step_error_passes_through() {
    let out = run_bounded(Duration::from_secs(5), || Err::<u32, String>("no".into()));
    assert_eq!(out, Some(Err("no".to_string())));
}
