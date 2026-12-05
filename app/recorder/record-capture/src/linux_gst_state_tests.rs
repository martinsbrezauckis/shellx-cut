//! Native tests of the bounded state changes: a start or a stop that hangs
//! must end in a typed, readable failure within its deadline, leave the closed
//! fragments recoverable and the engine able to record again.
//!
//! The hang is injected into the state-change thread of the native file
//! (`sxc_linux_gst_test_set_state_delay`): the real `gst_element_set_state`
//! call runs after the delay, exactly as a stuck element would return late.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use record_core::RecordError;
use record_recovery::{read_manifest, CaptureStart, ManifestOwner};

use super::{capture_continuous, GstContinuousCapture, GstSource};
use crate::checkpoint::Checkpoints;
use crate::linux_gst_native::{
    sxc_linux_gst_test_set_state_delay, sxc_linux_gst_test_stranded_released,
};
use crate::linux_gst_state::{StateDeadlines, START_TIMED_OUT, STOP_TIMED_OUT};
use crate::CheckpointConfig;

/// The delay hook is process-wide: tests that use it run one at a time.
static HOOK: Mutex<()> = Mutex::new(());

struct DelayGuard;

impl DelayGuard {
    fn set(start_ms: u32, stop_ms: u32) -> Self {
        unsafe {
            sxc_linux_gst_test_set_state_delay(0, start_ms);
            sxc_linux_gst_test_set_state_delay(1, stop_ms);
        }
        Self
    }
}

impl Drop for DelayGuard {
    fn drop(&mut self) {
        unsafe {
            sxc_linux_gst_test_set_state_delay(0, 0);
            sxc_linux_gst_test_set_state_delay(1, 0);
        }
    }
}

fn take(
    dir: &Path,
    interval_ms: u64,
    stop: Arc<AtomicBool>,
    deadlines: StateDeadlines,
) -> Result<u64, RecordError> {
    ManifestOwner::begin(dir, CaptureStart::new("cap-state", interval_ms)).unwrap();
    let checkpoints = Checkpoints::open(Some(&CheckpointConfig {
        manifest_dir: dir.to_string_lossy().into_owned(),
        interval_ms,
    }))
    .unwrap();
    capture_continuous(GstContinuousCapture {
        clock: crate::CaptureClock::default(),
        source: GstSource::Synthetic {
            caps: "video/x-raw,framerate=30/1,width=320,height=180".into(),
            props: String::new(),
        },
        raw_path: dir.join("raw.mp4").to_str().unwrap(),
        out_dir: dir.to_str().unwrap(),
        duration_ms: u64::MAX / 4,
        start: Instant::now(),
        stop,
        checkpoints,
        readiness: None,
        active_preview: None,
        region: None,
        region_validity: None,
        deadlines,
    })
    .map(|outcome| outcome.ended_ms)
}

fn wait_for_released(before: i32, within: Duration) -> bool {
    let until = Instant::now() + within;
    while Instant::now() < until {
        if unsafe { sxc_linux_gst_test_stranded_released() } > before {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn stop_after(stop: &Arc<AtomicBool>, delay: Duration) {
    let stop = stop.clone();
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        stop.store(true, Ordering::Release);
    });
}

#[test]
#[ignore = "requires native Linux GStreamer x264/splitmuxsink/videotestsrc runtime"]
fn a_start_that_hangs_ends_at_its_deadline_and_the_engine_records_again() {
    let _serial = HOOK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let released_before = unsafe { sxc_linux_gst_test_stranded_released() };
    let dir = tempfile::tempdir().unwrap();
    let hung = {
        let _delay = DelayGuard::set(3_000, 0);
        let started = Instant::now();
        let error = take(
            dir.path(),
            15_000,
            Arc::new(AtomicBool::new(false)),
            StateDeadlines {
                start: Duration::from_millis(400),
                stop: Duration::from_secs(5),
            },
        )
        .expect_err("a hanging start must fail");
        assert!(
            started.elapsed() < Duration::from_millis(2_000),
            "Start waited {:?}",
            started.elapsed()
        );
        error
    };
    assert_eq!(hung.message, START_TIMED_OUT);
    assert!(
        hung.cause
            .contains("no picture started within 400 milliseconds"),
        "{}",
        hung.cause
    );
    assert!(
        wait_for_released(released_before, Duration::from_secs(10)),
        "the stranded pipeline must be released when its state change returns"
    );
    // The engine keeps working: the next take records normally.
    let again = tempfile::tempdir().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    stop_after(&stop, Duration::from_millis(1_200));
    let ended_ms = take(again.path(), 15_000, stop, StateDeadlines::default()).unwrap();
    assert!(ended_ms >= 800, "ended_ms={ended_ms}");
}

#[test]
#[ignore = "requires native Linux GStreamer x264/splitmuxsink/videotestsrc runtime"]
fn a_stop_during_a_hanging_start_returns_at_once_with_the_nothing_recorded_error() {
    let _serial = HOOK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let released_before = unsafe { sxc_linux_gst_test_stranded_released() };
    let dir = tempfile::tempdir().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    stop_after(&stop, Duration::from_millis(200));
    let _delay = DelayGuard::set(3_000, 0);
    let started = Instant::now();
    let error = take(
        dir.path(),
        15_000,
        stop,
        StateDeadlines {
            start: Duration::from_secs(30),
            stop: Duration::from_secs(5),
        },
    )
    .expect_err("a cancelled start must fail");
    assert!(
        started.elapsed() < Duration::from_millis(1_500),
        "the stop flag was not honoured: {:?}",
        started.elapsed()
    );
    assert!(
        error.cause.contains("before the first video frame"),
        "{}",
        error.cause
    );
    assert!(wait_for_released(released_before, Duration::from_secs(10)));
}

#[test]
#[ignore = "requires native Linux GStreamer x264/splitmuxsink/videotestsrc runtime"]
fn a_stop_that_hangs_fails_at_its_deadline_and_keeps_the_closed_fragments() {
    let _serial = HOOK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let released_before = unsafe { sxc_linux_gst_test_stranded_released() };
    let dir = tempfile::tempdir().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    stop_after(&stop, Duration::from_millis(2_300));
    let _delay = DelayGuard::set(0, 3_000);
    let error = take(
        dir.path(),
        600,
        stop,
        StateDeadlines {
            start: Duration::from_secs(10),
            stop: Duration::from_millis(400),
        },
    )
    .expect_err("a hanging stop must fail");
    assert_eq!(error.message, STOP_TIMED_OUT);
    assert!(
        error
            .cause
            .contains("did not finish within 400 milliseconds")
            && error.cause.contains("recovered"),
        "{}",
        error.cause
    );
    let kept = read_manifest(dir.path()).unwrap().checkpoints.len();
    assert!(
        kept >= 2,
        "closed fragments must stay published, got {kept}"
    );
    assert!(wait_for_released(released_before, Duration::from_secs(10)));
}
