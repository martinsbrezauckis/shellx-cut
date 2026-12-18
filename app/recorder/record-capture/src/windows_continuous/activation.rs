//! Settle native Resume only through the take-wide activation protocol.

use super::refresh::{RefreshCleanup, RefreshOutcome};
use super::*;
use crate::capture_clock::RESUME_SAVE_REFUSAL;

/// Keep the unused native owner with the exact picture awaiting admission.
/// Closing it can block for several frame periods. Run that close on the
/// capture thread only after the shared verdict and outside the callback lock.
pub(super) struct PendingResume {
    pub(super) edge: (u64, u64, Instant),
    pub(super) cleanup: Option<RefreshCleanup>,
}

impl PendingResume {
    pub(super) fn finish(mut self, notes: &mut Vec<String>) {
        if let Some(warning) = self.cleanup.take().and_then(|close| close()) {
            notes.push(warning);
        }
    }
}

impl Drop for PendingResume {
    fn drop(&mut self) {
        // A terminal capture error can exit the service loop between polls.
        if let Some(close) = self.cleanup.take() {
            let _ = close();
        }
    }
}

pub(super) fn resume_refusal(cause: &str) -> String {
    if cause == RESUME_SAVE_REFUSAL {
        return cause.to_owned();
    }
    format!(
        "Can't resume: {} The recording is still paused. Choose a screen source in recording settings, or stop to save what you recorded.",
        cause.trim().trim_end_matches('.').to_owned() + "."
    )
}

pub(super) fn revoke_readiness(
    cfg: &CaptureConfig,
    stop: &Arc<AtomicBool>,
    generation: u64,
    selected_window: bool,
) -> Result<()> {
    let cause = if selected_window {
        "The selected window closed while Resume was waiting for the other streams."
    } else {
        "The selected screen capture ended while Resume was waiting for the other streams."
    };
    refuse_readiness(cfg, stop, generation, cause)
}

pub(super) fn refuse_readiness(
    cfg: &CaptureConfig,
    stop: &Arc<AtomicBool>,
    generation: u64,
    cause: &str,
) -> Result<()> {
    let clock = cfg
        .clock
        .as_ref()
        .ok_or_else(|| error("The screen Resume clock is missing."))?
        .clone()
        .with_resume_activation_stream(crate::RecordingStream::ScreenVideo);
    clock
        .report_resume_activation_failure(generation, Instant::now(), resume_refusal(cause))
        .or_else(|cause| {
            if stop.load(Ordering::Acquire)
                || clock.pause_gate().is_some_and(crate::PauseGate::is_paused)
            {
                Ok(())
            } else {
                Err(cause)
            }
        })
        .map_err(|cause| error(&cause))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn report(
    cfg: &CaptureConfig,
    control: &mut LiveWgcControl,
    stop: &Arc<AtomicBool>,
    generation: u64,
    outcome: RefreshOutcome,
    first_frame_at: Option<Instant>,
    commit: impl FnOnce() -> Result<()>,
    withdraw: impl FnOnce() -> Result<()>,
) -> Result<Option<super::refresh::RefreshCleanup>> {
    let clock = cfg
        .clock
        .as_ref()
        .ok_or_else(|| error("The screen Resume clock is missing."))?
        .clone()
        .with_resume_activation_stream(crate::RecordingStream::ScreenVideo);
    let gate = clock
        .pause_gate()
        .ok_or_else(|| error("The screen Resume gate is missing."))?;
    if stop.load(Ordering::Acquire) || gate.screen_active_since().is_none() {
        return Ok(match outcome {
            RefreshOutcome::Complete(cleanup) => cleanup,
            RefreshOutcome::RetainedFailure(_) => None,
        });
    }
    let mut cleanup = None;
    let cause = match outcome {
        RefreshOutcome::Complete(close_unused) => {
            cleanup = close_unused;
            // Hold the real callback mutex through readiness publication. A
            // source-close cannot slip between this check and leaving the
            // activation guard and turn a refused Resume into terminal Stop.
            let mut commit = Some(commit);
            let finished = control.finish_resume_activation(&mut || {
                let at = first_frame_at
                    .ok_or_else(|| error("The resumed screen did not deliver a new picture."))?;
                clock
                    .commit_screen_resume_at(generation, at, || {
                        commit.take().expect("activation commits once")()
                            .map_err(|cause| cause.cause)
                    })
                    .map(|outcome| matches!(outcome, crate::ResumeCommit::Admitted(())))
                    .map_err(|cause| error(&cause))
            });
            match finished {
                Ok(true) => return Ok(cleanup),
                Ok(false) => {
                    // Stop won. The encoder already dropped the held picture
                    // under the callback lock; take the journal edge back
                    // outside it. A journal that cannot take the part back
                    // refuses all further writes.
                    let _ = withdraw();
                    return Ok(cleanup);
                }
                Err(cause) => cause.cause,
            }
        }
        RefreshOutcome::RetainedFailure(cause) => cause.to_owned(),
    };
    if stop.load(Ordering::Acquire) || gate.screen_active_since().is_none() {
        return Ok(cleanup);
    }
    // This closes every stream immediately. P2 then sends the REAL new Pause
    // command, which the ordinary W1 service seals and publishes. Keep both
    // original owners here; returning Err would run capture's terminal cleanup.
    clock
        .report_resume_activation_failure(generation, Instant::now(), resume_refusal(&cause))
        .or_else(|cause| {
            if stop.load(Ordering::Acquire) || gate.screen_active_since().is_none() {
                Ok(())
            } else {
                Err(cause)
            }
        })
        .map(|()| cleanup)
        .map_err(|cause| error(&cause))
}
