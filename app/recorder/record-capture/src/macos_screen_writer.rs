//! Continuous screen-sample delivery, independent of checkpoint finalization.

use std::ffi::{c_char, c_void, CStr, CString};
use std::path::Path;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use screencapturekit::cm::CMSampleBuffer;
use screencapturekit::dispatch_queue::{DispatchQoS, DispatchQueue};

use crate::macos_segment_frames::FrameWindow;
use crate::PauseGate;

mod pause;
mod rotation;
mod startup;

const ERROR_CAPACITY: usize = 1024;

pub(crate) fn private_stage(
    checkpoint: &crate::CheckpointConfig,
) -> std::io::Result<record_recovery::PrivateStaging> {
    record_recovery::PrivateStaging::create(
        Path::new(&checkpoint.manifest_dir),
        "screen-writer",
        "segment.mp4",
    )
}

pub(crate) struct NativeSegment(NonNull<c_void>, u32);

// The native owner serializes AVAssetWriter work on its own queue. Its public
// admission and finish operations are additionally serialized by ScreenWriter.
unsafe impl Send for NativeSegment {}

impl NativeSegment {
    pub(crate) fn new(path: &Path, width: u32, height: u32, fps: u32) -> Result<Self, String> {
        let path = CString::new(path.as_os_str().as_encoded_bytes())
            .map_err(|_| "screen movie path contains NUL".to_string())?;
        let mut error = [0; ERROR_CAPACITY];
        let raw = unsafe {
            sxc_screen_writer_create(
                path.as_ptr(),
                width,
                height,
                fps,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        NonNull::new(raw)
            .map(|raw| Self(raw, fps))
            .ok_or_else(|| message(&error))
    }

    fn append(&self, sample: &CMSampleBuffer) -> Result<(), String> {
        let mut error = [0; ERROR_CAPACITY];
        let status = unsafe {
            sxc_screen_writer_append(
                self.0.as_ptr(),
                sample.as_ptr(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        (status == 0).then_some(()).ok_or_else(|| message(&error))
    }

    pub(crate) fn finish(&self, end_pts_ns: i64) -> Result<(), String> {
        let mut error = [0; ERROR_CAPACITY];
        let status = unsafe {
            sxc_screen_writer_finish(self.0.as_ptr(), end_pts_ns, error.as_mut_ptr(), error.len())
        };
        (status == 0).then_some(()).ok_or_else(|| message(&error))
    }

    #[cfg(test)]
    fn stats(&self) -> (i64, i64, u64) {
        let (mut first, mut last, mut count) = (0, 0, 0);
        assert_eq!(
            unsafe { sxc_screen_writer_stats(self.0.as_ptr(), &mut first, &mut last, &mut count) },
            0
        );
        (first, last, count)
    }
}

impl Drop for NativeSegment {
    fn drop(&mut self) {
        unsafe { sxc_screen_writer_destroy(self.0.as_ptr()) }
    }
}

#[derive(Clone)]
pub(crate) struct ScreenWriter(Arc<Mutex<State>>, Arc<DispatchQueue>);

struct State {
    current: Option<NativeSegment>,
    origin_ns: i64,
    origin_instant: Instant,
    origin_bound: bool,
    first_pts_ns: Option<i64>,
    last_pts_ns: Option<i64>,
    latest_admitted_pts_ns: Option<i64>,
    last_boundary_pts_ns: Option<i64>,
    last_duration_ns: i64,
    nominal_duration_ns: i64,
    stop_pts_ns: Option<i64>,
    resume_floor_ns: Option<i64>,
    seed_floor_ns: Option<i64>,
    remaining_limit_ns: Option<i64>,
    pause_gate: Option<PauseGate>,
    pending_startup: Vec<CMSampleBuffer>,
    pending_startup_bytes: usize,
    rotation_cut_ns: Option<i64>,
    rotation_handoff: Vec<CMSampleBuffer>,
    rotation_handoff_bytes: usize,
    last_arrival: Instant,
    frames: u64,
    failure: Option<String>,
}

pub(crate) struct Boundary {
    pub(crate) pts_ns: i64,
    pub(crate) elapsed_ms: u64,
    pub(crate) window: FrameWindow,
}

impl ScreenWriter {
    /// Configure an active-time limit before the capture stream begins.
    pub(crate) fn set_recording_limit_ms(&self, duration_ms: Option<u64>) {
        self.lock().remaining_limit_ns =
            duration_ms.map(|ms| i64::try_from(ms.saturating_mul(1_000_000)).unwrap_or(i64::MAX));
    }

    /// Deadline on the capture clock. A pending Resume has no active deadline
    /// until the screen publishes its first new picture.
    pub(crate) fn recording_deadline(&self) -> Option<Instant> {
        let state = self.lock();
        let ns = u64::try_from(state.remaining_limit_ns?).ok()?;
        state
            .limit_anchor()?
            .checked_add(std::time::Duration::from_nanos(ns))
    }

    pub(crate) fn new(segment: NativeSegment) -> Self {
        Self::with_pause_gate(segment, None)
    }

    pub(crate) fn with_pause_gate(segment: NativeSegment, pause_gate: Option<PauseGate>) -> Self {
        let nominal_duration_ns = 1_000_000_000 / i64::from(segment.1);
        let origin_instant = Instant::now();
        Self(
            Arc::new(Mutex::new(State {
                current: Some(segment),
                origin_ns: clock_now_ns(),
                origin_instant,
                origin_bound: false,
                first_pts_ns: None,
                last_pts_ns: None,
                latest_admitted_pts_ns: None,
                last_boundary_pts_ns: None,
                last_duration_ns: 0,
                nominal_duration_ns,
                stop_pts_ns: None,
                resume_floor_ns: None,
                seed_floor_ns: None,
                remaining_limit_ns: None,
                pause_gate,
                pending_startup: Vec::new(),
                pending_startup_bytes: 0,
                rotation_cut_ns: None,
                rotation_handoff: Vec::new(),
                rotation_handoff_bytes: 0,
                last_arrival: Instant::now(),
                frames: 0,
                failure: None,
            })),
            Arc::new(DispatchQueue::new(
                "cut.screen.samples",
                DispatchQoS::UserInteractive,
            )),
        )
    }

    pub(crate) fn delivery_queue(&self) -> &DispatchQueue {
        &self.1
    }

    /// Queue barrier after Stop, or while the stream stays live after Pause
    /// closes admission. The latter drains callbacks captured before the press.
    pub(crate) fn drain(&self) -> Result<(), String> {
        let mut error = [0; ERROR_CAPACITY];
        let result = unsafe {
            sxc_screen_writer_drain_queue(self.1.as_ptr(), error.as_mut_ptr(), error.len())
        };
        (result == 0).then_some(()).ok_or_else(|| message(&error))
    }

    pub(crate) fn set_origin(&self, origin: Instant) {
        let mut state = self.lock();
        if state.origin_bound {
            return;
        }
        state.origin_instant = origin;
        state.origin_ns = clock_now_ns()
            .saturating_sub(i64::try_from(origin.elapsed().as_nanos()).unwrap_or(i64::MAX));
        state.origin_bound = true;
    }

    /// Return true only when this picture was accepted by the native writer.
    /// Startup retention and rollover handoff do not acknowledge this sample.
    pub(crate) fn append(&self, sample: &CMSampleBuffer) -> bool {
        let mut state = self.lock();
        if state.failure.is_some() {
            return false;
        }
        let pts = unsafe { sxc_screen_writer_sample_pts_ns(sample.as_ptr()) };
        if !state.accepts_sample(pts) {
            state.retain_startup(sample);
            return false;
        }
        state.flush_startup();
        if state.rotation_cut_ns.is_some_and(|cut| pts >= cut) {
            state.queue_rotation_handoff(sample);
            return false;
        }
        state.append_sample(sample)
    }

    pub(crate) fn request_stop(&self) {
        let mut state = self.lock();
        state.clear_startup();
        let now = clock_now_ns();
        state.stop_pts_ns = Some(state.stop_pts_ns.map_or(now, |existing| existing.min(now)));
    }

    /// Input after a display geometry failure cannot use the old surface.
    /// Retain only events before the last frame admitted under verified mode.
    pub(crate) fn latest_admitted_ms(&self) -> Option<u64> {
        let state = self.lock();
        state
            .latest_admitted_pts_ns
            .map(|pts| state.elapsed_ms(pts))
    }

    pub(crate) fn first_picture_at(&self) -> Option<Instant> {
        let state = self.lock();
        state.sample_instant(state.first_pts_ns?)
    }

    pub(crate) fn window(&self) -> Result<FrameWindow, String> {
        let mut state = self.lock();
        state.flush_startup();
        state.check()?;
        Ok(state.window())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl State {
    fn check(&self) -> Result<(), String> {
        self.failure
            .as_ref()
            .map_or(Ok(()), |error| Err(error.clone()))
    }

    fn elapsed_ms(&self, pts_ns: i64) -> u64 {
        pts_ns.saturating_sub(self.origin_ns).max(0) as u64 / 1_000_000
    }

    fn window(&self) -> FrameWindow {
        FrameWindow {
            frames: self.frames,
            first_ms: self.first_pts_ns.map(|pts| self.elapsed_ms(pts)),
        }
    }
}

pub(crate) fn clock_now_ns() -> i64 {
    unsafe { sxc_screen_writer_clock_now_ns() }
}

fn message(error: &[c_char]) -> String {
    unsafe { CStr::from_ptr(error.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

extern "C" {
    fn sxc_screen_writer_create(
        path: *const c_char,
        width: u32,
        height: u32,
        fps: u32,
        error: *mut c_char,
        capacity: usize,
    ) -> *mut c_void;
    fn sxc_screen_writer_append(
        ctx: *mut c_void,
        sample: *mut c_void,
        error: *mut c_char,
        capacity: usize,
    ) -> i32;
    fn sxc_screen_writer_finish(
        ctx: *mut c_void,
        end_pts_ns: i64,
        error: *mut c_char,
        capacity: usize,
    ) -> i32;
    fn sxc_screen_writer_destroy(ctx: *mut c_void);
    fn sxc_screen_writer_drain_queue(
        queue: *const c_void,
        error: *mut c_char,
        capacity: usize,
    ) -> i32;
    fn sxc_screen_writer_clock_now_ns() -> i64;
    fn sxc_screen_writer_sample_pts_ns(sample: *mut c_void) -> i64;
    #[cfg(test)]
    fn sxc_screen_writer_stats(
        ctx: *mut c_void,
        first: *mut i64,
        last: *mut i64,
        count: *mut u64,
    ) -> i32;
}

#[cfg(test)]
#[path = "macos_screen_writer_tests.rs"]
mod tests;
