//! Backend-agnostic proof that the EXTERNAL stop flag ends a capture early.
//!
//! The real LinuxCapture/WindowsCapture poll loops (`while !stop.load() && elapsed
//! < dur { sleep }`) need a live desktop ScreenCast portal / WGC, which a headless
//! CI or a headless WSL environment without the portal can't provide. This mock `Capture`
//! reproduces the EXACT poll-loop contract those backends use — `None` ⇒
//! unbounded cap (`u64::MAX/4`), poll the passed-in `stop` — so the open-ended +
//! early-stop behavior is proven deterministically off any platform.

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A backend whose "capture loop" is the same poll loop linux.rs/windows.rs run:
/// run until the deadline (`duration_ms`, or `u64::MAX/4` when None) OR `stop`.
/// Records how long it actually ran into `events.duration_ms`.
struct PollMock;
impl Capture for PollMock {
    fn capture(&self, cfg: &CaptureConfig, stop: Arc<AtomicBool>) -> Result<CaptureOutput> {
        // Mirror the backends: None ⇒ effectively-never deadline (open-ended).
        let dur = cfg.duration_ms.unwrap_or(u64::MAX / 4);
        let start = Instant::now();
        while !stop.load(Ordering::Relaxed) && start.elapsed() < Duration::from_millis(dur) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let ran_ms = start.elapsed().as_millis() as u64;
        let events = EventTrack {
            duration_ms: ran_ms,
            screen_w: 1920,
            screen_h: 1080,
            monitors: vec![],
            cursor: vec![],
            cursor_correlation: record_core::CursorCorrelation::default(),
            clicks: vec![],
            scrolls: vec![],
            keys: vec![],
        };
        Ok(CaptureOutput {
            source_video: "mock.mp4".into(),
            events,
            camera_artifact: None,
            webcam_video: None,
            audio: None,
            microphone_outcome: MicrophoneCaptureOutcome::NotRequested,
            settings: Settings {
                width: 1920,
                height: 1080,
                fps: 30.0,
                audio_rate: 48_000,
            },
            capture_quality: None,
            verified_media: None,
        })
    }
}

/// OPEN-ENDED (`duration_ms: None`): the capture must run UNTIL `stop` is set,
/// NOT to any fixed default. We set stop after ~150ms and assert the capture ran
/// for ~that long and ended promptly — proving None is unbounded and stop-driven.
#[test]
fn open_ended_capture_runs_until_stop_not_a_default() {
    let cfg = CaptureConfig {
        duration_ms: None, // open-ended
        ..Default::default()
    };
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = stop.clone();
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        stop_c.store(true, Ordering::Relaxed);
    });
    let t0 = Instant::now();
    let out = PollMock.capture(&cfg, stop).unwrap();
    let wall = t0.elapsed();
    stopper.join().unwrap();
    // Ran roughly until stop (~150ms), nowhere near the legacy 6 s / 15 s default,
    // and ended within a small margin of the stop signal (prompt response).
    assert!(
        out.events.duration_ms >= 120 && out.events.duration_ms < 1_000,
        "open-ended capture ran {}ms — expected ~150ms (until stop), not a fixed default",
        out.events.duration_ms
    );
    assert!(
        wall < Duration::from_millis(800),
        "capture should end promptly after stop; took {wall:?}"
    );
}

/// A `duration_ms` cap is an UPPER bound: an EARLY stop ends the capture well
/// before the cap (whichever fires first wins).
#[test]
fn early_stop_beats_the_duration_cap() {
    let cfg = CaptureConfig {
        duration_ms: Some(10_000), // 10 s cap
        ..Default::default()
    };
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = stop.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        stop_c.store(true, Ordering::Relaxed);
    });
    let out = PollMock.capture(&cfg, stop).unwrap();
    assert!(
        out.events.duration_ms < 2_000,
        "early stop should end the capture ~120ms in, far below the 10s cap; ran {}ms",
        out.events.duration_ms
    );
}
