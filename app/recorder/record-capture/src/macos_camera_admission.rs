//! One stable admission context for a gated native camera session.

use std::ffi::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::macos_camera_pause_clock::{
    admit_sample, sample_bracket, CompactEpoch, RunSnapshot, SampleBracket,
};
use crate::PauseGate;
use record_recovery::camera_timing::CameraTimingPin;

/// Native retains this Box address until shutdown or abort drains its serial
/// callback queue. Resume resets the run epoch while P1 is closed.
pub(crate) struct CameraAdmission {
    gate: PauseGate,
    run: Mutex<RunAdmission>,
}

#[derive(Default)]
struct RunAdmission {
    /// Binds the context to one exact P1 Start/ResumeReady edge. An old file
    /// callback cannot attach itself to a later run after its gate reopens.
    open_at: Option<Instant>,
    epoch: Option<CompactEpoch>,
    pending_camera_only: Option<(u64, Instant, u64, u64)>,
    timing: Option<RunTiming>,
}

struct RunTiming {
    capture_dir: PathBuf,
    capture_id: String,
    stage_path: PathBuf,
    run_leaf: String,
    published: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Reject,
    InvalidClock,
    AfterClosedEdge,
    CrossesClosedEdge { overhang_ns: u64 },
    FrameEndPending,
    ClosedWithoutEpoch,
    Accept { compact_ns: u64 },
}

fn interval_rejection(
    bracket: SampleBracket,
    observed_at: Instant,
    closed_at: Option<Instant>,
    duration_ns: u64,
) -> Option<Verdict> {
    if closed_at.is_some_and(|closed| bracket.earliest >= closed) {
        return Some(Verdict::AfterClosedEdge);
    }
    if duration_ns == 0 {
        return Some(Verdict::FrameEndPending);
    }
    let Some(end_at) = bracket
        .latest
        .checked_add(Duration::from_nanos(duration_ns))
    else {
        return Some(Verdict::InvalidClock);
    };
    if let Some(closed) = closed_at {
        if end_at > closed {
            let Some(overhang_ns) = u64::try_from(end_at.duration_since(closed).as_nanos()).ok()
            else {
                return Some(Verdict::InvalidClock);
            };
            return Some(Verdict::CrossesClosedEdge { overhang_ns });
        }
    }
    if end_at > observed_at {
        return Some(Verdict::FrameEndPending);
    }
    None
}

impl CameraAdmission {
    pub(crate) fn new(gate: PauseGate) -> Box<Self> {
        Box::new(Self {
            gate,
            run: Mutex::new(RunAdmission::default()),
        })
    }

    pub(crate) fn reset_run(&self) -> Result<(), &'static str> {
        if !self.gate.is_paused() {
            return Err("camera admission cannot reset while recording is open");
        }
        let mut run = self
            .run
            .lock()
            .map_err(|_| "camera admission lock is poisoned")?;
        *run = RunAdmission::default();
        Ok(())
    }

    pub(crate) fn set_run_timing(&self, capture_dir: &Path, capture_id: &str, stage: &Path) {
        let run_leaf = stage
            .file_name()
            .expect("reserved camera stage has a leaf")
            .to_string_lossy()
            .into_owned();
        let mut run = self
            .run
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        run.timing = Some(RunTiming {
            capture_dir: capture_dir.to_path_buf(),
            capture_id: capture_id.into(),
            stage_path: stage.to_path_buf(),
            run_leaf,
            published: false,
        });
    }

    fn decide(
        &self,
        sample_pts_ns: u64,
        clock_now_ns: u64,
        before_clock: Instant,
        observed_at: Instant,
        duration_ns: u64,
    ) -> Verdict {
        let Some(bracket) = sample_bracket(sample_pts_ns, clock_now_ns, before_clock, observed_at)
        else {
            return Verdict::InvalidClock;
        };
        // Camera-only Resume has no screen frame to open the shared gate. The
        // frozen cut position is available for a private first append, but
        // that append must succeed before publishing the gate-open edge.
        if let Some(generation) = self.gate.camera_only_activation_generation() {
            if interval_rejection(bracket, observed_at, None, duration_ns).is_none() {
                if let Some(compact) = self
                    .gate
                    .provisional_camera_only_compact_duration(bracket.earliest)
                    .and_then(|value| u64::try_from(value.as_nanos()).ok())
                {
                    let mut run = self
                        .run
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    run.pending_camera_only =
                        Some((generation, bracket.earliest, sample_pts_ns, compact));
                    return Verdict::Accept {
                        compact_ns: compact,
                    };
                }
            }
        }
        let mut run = self
            .run
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let first_open = self.gate.last_recording_started_at();
        let first_close = self.gate.closed_at();
        // This is the ONLY source of compact time. Even a delayed pre-Pause
        // sample is mapped from an epoch P1 published while this run was open.
        let compact_now = self.gate.compact_duration(observed_at);
        let second_open = self.gate.last_recording_started_at();
        let second_close = self.gate.closed_at();
        if first_open != second_open || (first_close.is_some() && compact_now.is_some()) {
            return Verdict::Reject; // phase changed while observing P1
        }
        let Some(open_at) = second_open else {
            // Stop can cancel startup before P1 ever opened. No image could
            // have entered this writer; let native close it without waiting
            // for a sample after an opening that will never occur.
            return Verdict::ClosedWithoutEpoch;
        };
        if run.open_at.is_some_and(|owned_open| owned_open != open_at) {
            return Verdict::Reject; // stale callback from another native file
        }
        if let Some(compact) = compact_now {
            // `compact_duration` was obtained under P1's snapshot lock while
            // open. A concurrent Close may now be visible; retain this valid
            // epoch for already captured pre-Close frames. Recheck exact edge.
            let epoch = CompactEpoch::observed_while_open(
                RunSnapshot {
                    last_open: open_at,
                    closed_at: None,
                },
                observed_at,
                compact,
            );
            if let Some(epoch) = epoch {
                run.open_at = Some(open_at);
                run.epoch = Some(epoch);
            }
        }
        // A brand-new writer must never bind to a *closed* previous interval.
        // If it missed the open period entirely, this is a truthful empty run.
        if run.open_at != Some(open_at) {
            // P1 may close a very short run before any callback observed it
            // open. No image could have been admitted to this run. Native
            // uses this distinct witness to close an empty prepared writer.
            return if second_close.is_some() {
                Verdict::ClosedWithoutEpoch
            } else {
                Verdict::Reject
            };
        }
        let snapshot = RunSnapshot {
            last_open: open_at,
            closed_at: second_close,
        };
        if bracket.earliest < open_at {
            return Verdict::Reject;
        }
        if let Some(verdict) = interval_rejection(bracket, observed_at, second_close, duration_ns) {
            return verdict;
        }
        let Some(compact_ns) = admit_sample(bracket.midpoint, snapshot, run.epoch) else {
            return Verdict::Reject;
        };
        Verdict::Accept { compact_ns }
    }

    fn accepted_native_sample(&self, sample_pts_ns: u64, compact_ns: u64) -> Result<(), String> {
        let mut run = self
            .run
            .lock()
            .map_err(|_| "camera admission lock is poisoned".to_owned())?;
        if run
            .pending_camera_only
            .as_ref()
            .is_some_and(|(_, _, expected_pts, expected_compact)| {
                sample_pts_ns != *expected_pts || compact_ns != *expected_compact
            })
        {
            return Err("camera append did not match the first resumed frame".into());
        }
        if let Some(timing) = run.timing.as_mut() {
            if !timing.published {
                CameraTimingPin::publish_first(
                    &timing.capture_dir,
                    &timing.capture_id,
                    &timing.run_leaf,
                    &timing.stage_path,
                    compact_ns,
                    0,
                    sample_pts_ns,
                )
                .map_err(|error| format!("camera timing could not be retained: {error}"))?;
                timing.published = true;
            }
        }
        let pending = run.pending_camera_only.take();
        drop(run);
        let Some((generation, captured_at, expected_pts, expected_compact)) = pending else {
            return Ok(());
        };
        if sample_pts_ns != expected_pts || compact_ns != expected_compact {
            return Err("camera append did not match the first resumed frame".into());
        }
        self.gate.note_camera_only_picture(generation, captured_at)
    }
}

#[path = "macos_camera_admission_ffi.rs"]
mod ffi;
pub(crate) use ffi::{accepted_camera_sample, admit_camera_sample, NativeAdmission};
