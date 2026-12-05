//! Bounded finalization for closed macOS camera files in one paused take.
//!
//! Native completion seals a file before PauseSealed. Decoding, timing proof,
//! hashing and no-replace publication then run on one worker, never on the
//! camera command thread. Every queued stage is retained if finalization fails.

use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};

use record_core::{
    error_codes, CameraArtifact, CameraClockRange, CameraTerminalState, RecordError, Result,
};

use crate::macos_camera_finalization::MacCameraStage;
use crate::macos_camera_movie_timing::{NativeMovieTiming, VerifiedMovieTiming};

const MAX_RUNS: u32 = 16;
const NANOS_PER_MILLISECOND: u64 = 1_000_000;

/// One native writer that has actually completed. No image buffers cross this
/// channel; its stage still names the closed, unpublished file.
pub(super) struct ClosedRun {
    pub(super) stage: MacCameraStage,
    pub(super) timing: NativeMovieTiming,
    pub(super) first_compact_ns: u64,
    pub(super) last_compact_end_ns: u64,
    pub(super) capture_id: String,
    pub(super) index: u32,
}

/// A single worker owns up to 16 closed file jobs. Terminal Stop joins it and
/// takes every artifact at once; no partial list is misreported as complete.
pub(super) struct CameraRunFinalizer {
    sender: Option<SyncSender<ClosedRun>>,
    worker: Option<JoinHandle<Result<Vec<CameraArtifact>>>>,
    submitted: u32,
}

impl CameraRunFinalizer {
    pub(super) fn start_at(offset: u32) -> Result<Self> {
        if offset >= MAX_RUNS {
            return Err(error(
                "start macOS camera finalizer",
                "camera run limit reached",
            ));
        }
        let (sender, receiver) = mpsc::sync_channel::<ClosedRun>(MAX_RUNS as usize);
        let worker = thread::Builder::new()
            .name("cut-macos-camera-finalize".into())
            .spawn(move || {
                let mut artifacts = Vec::new();
                let mut capture_id: Option<String> = None;
                for (expected, run) in receiver.into_iter().enumerate() {
                    if run.index != offset + expected as u32 || run.index >= MAX_RUNS {
                        return Err(error(
                            "finalize macOS camera runs",
                            "closed camera run indices are not contiguous or exceed 16",
                        ));
                    }
                    if capture_id.as_ref().is_some_and(|id| id != &run.capture_id) {
                        return Err(error(
                            "finalize macOS camera runs",
                            "closed camera files belong to different takes",
                        ));
                    }
                    capture_id.get_or_insert_with(|| run.capture_id.clone());
                    artifacts.push(finalize_one(run)?);
                }
                Ok(artifacts)
            })
            .map_err(|cause| error("start macOS camera finalizer", &cause.to_string()))?;
        Ok(Self {
            sender: Some(sender),
            worker: Some(worker),
            submitted: offset,
        })
    }

    /// Native didFinish/finishWriting has completed before this call. Retain
    /// the potentially nonempty stage BEFORE any send can fail or worker panic.
    pub(super) fn submit(&mut self, mut run: ClosedRun) -> Result<()> {
        run.stage.retain_on_failure();
        if self.submitted >= MAX_RUNS || run.index != self.submitted {
            return Err(error(
                "queue macOS camera run",
                "camera recording has reached 16 runs or the file index is out of order",
            ));
        }
        let sender = self.sender.as_ref().ok_or_else(|| {
            error(
                "queue macOS camera run",
                "camera finalization has already ended",
            )
        })?;
        match sender.try_send(run) {
            Ok(()) => {
                self.submitted += 1;
                Ok(())
            }
            Err(TrySendError::Full(_run)) => Err(error(
                "queue macOS camera run",
                "camera verification has not caught up with this recording",
            )),
            Err(TrySendError::Disconnected(_run)) => Err(error(
                "queue macOS camera run",
                "camera verification worker ended before the file was accepted",
            )),
        }
        // In either error case `_run` drops with retain_on_failure already set;
        // the complete MP4 remains available to the recovery owner.
    }

    /// Call only after native shutdown drained its callbacks and submitted the
    /// last nonempty file. A join error keeps every stage/publication on disk.
    pub(super) fn finish(mut self) -> Result<Vec<CameraArtifact>> {
        self.sender.take();
        self.worker
            .take()
            .ok_or_else(|| error("finish macOS camera runs", "camera worker is missing"))?
            .join()
            .map_err(|_| {
                error(
                    "finish macOS camera runs",
                    "camera verification worker panicked",
                )
            })?
    }
}

impl Drop for CameraRunFinalizer {
    fn drop(&mut self) {
        // A failed native command may destroy this owner before ordinary Stop.
        // Closing the queue and joining preserves stage ownership until all
        // queued verification has settled; its errors remain in the files.
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn finalize_one(mut run: ClosedRun) -> Result<CameraArtifact> {
    let first_compact_ns = run.first_compact_ns;
    let first_ms = first_compact_ns / NANOS_PER_MILLISECOND;
    let last_compact_end_ns = run.last_compact_end_ns;
    let timing = run.timing;
    run.stage.expect_accepted_frames(timing.callback_count);
    let (seal, range) = run.stage.finalize(timing, |verified| {
        compact_range(
            first_ms,
            first_compact_ns,
            last_compact_end_ns,
            timing,
            verified,
        )
    })?;
    CameraArtifact::new(
        run.capture_id,
        seal.artifact_id().to_owned(),
        seal.video().to_owned(),
        range,
        seal.media().clone(),
        CameraTerminalState::Complete,
    )
    .map_err(|cause| {
        error(
            "finalize macOS camera run",
            &format!("sealed camera interval is invalid: {cause}"),
        )
    })
}

fn compact_range(
    first_ms: u64,
    first_compact_ns: u64,
    last_compact_end_ns: u64,
    native: NativeMovieTiming,
    verified: VerifiedMovieTiming,
) -> Result<CameraClockRange> {
    if last_compact_end_ns <= first_compact_ns {
        return Err(error(
            "place macOS camera run",
            "accepted camera samples have no compact recording interval",
        ));
    }
    let duration_ns = verified
        .duration_ms
        .checked_mul(NANOS_PER_MILLISECOND)
        .ok_or_else(|| error("place macOS camera run", "movie duration overflowed"))?;
    let verified_end_ns = first_compact_ns
        .checked_add(duration_ns)
        .ok_or_else(|| error("place macOS camera run", "compact movie end overflowed"))?;
    // The writer's actual first/last accepted sample PTS and duration, P1's
    // mapped compact endpoint, and the independently decoded movie duration
    // must all name the same interval. FFprobe reports whole milliseconds, so
    // tolerate that rounding only; a full missing frame is never hidden here.
    if native.start_pts_ns == 0
        || verified.start_pts_ns != native.start_pts_ns
        || native.last_duration_ns == 0
    {
        return Err(error(
            "place macOS camera run",
            "writer did not prove its first and final accepted camera samples",
        ));
    }
    let native_end_ns = native
        .last_pts_ns
        .checked_add(native.last_duration_ns)
        .ok_or_else(|| error("place macOS camera run", "native sample end overflowed"))?;
    let native_duration_ns = native_end_ns
        .checked_sub(native.start_pts_ns)
        .filter(|duration| *duration != 0)
        .ok_or_else(|| {
            error(
                "place macOS camera run",
                "native sample interval is invalid",
            )
        })?;
    let compact_duration_ns = last_compact_end_ns - first_compact_ns;
    if native_duration_ns.abs_diff(compact_duration_ns) > NANOS_PER_MILLISECOND
        || verified_end_ns.abs_diff(last_compact_end_ns) > NANOS_PER_MILLISECOND
    {
        return Err(error(
            "place macOS camera run",
            "encoded movie endpoint disagrees with accepted compact camera samples",
        ));
    }
    let end_ms = first_ms
        .checked_add(verified.duration_ms)
        .ok_or_else(|| error("place macOS camera run", "compact camera offset overflowed"))?;
    if end_ms <= first_ms {
        return Err(error(
            "place macOS camera run",
            "camera movie has no nonempty compact interval",
        ));
    }
    Ok(CameraClockRange {
        first_frame_offset_ms: first_ms,
        end_frame_offset_ms: end_ms,
    })
}

fn error(message: &str, cause: &str) -> RecordError {
    RecordError::new(error_codes::CAPTURE, message, cause).with_action(
        "Keep the original camera files and recover this take, then retry with a new recording.",
    )
}
