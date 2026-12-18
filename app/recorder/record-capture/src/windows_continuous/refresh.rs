//! Replace an empty resumed WGC writer without destroying the viable owner.

use super::*;
use crate::PauseGate;

pub(super) const RESTART_FAILURE: &str =
    "Screen capture could not restart. Check the selected screen source and try again.";

pub(super) type RefreshCleanup = Box<dyn FnOnce() -> Option<String>>;

pub(super) enum RefreshOutcome {
    Complete(Option<RefreshCleanup>),
    RetainedFailure(&'static str),
}

pub(super) struct PreparedRefresh {
    // Native owner drops before its private output path.
    control: LiveWgcControl,
    stage: PrivateStagingGuard,
    timing: WgcTimingRecorder,
}

impl PreparedRefresh {
    pub(super) fn is_ready(&self) -> bool {
        live(&self.control)
    }
}

/// A provisional session owns only its private effects and output until promoted.
pub(super) fn prepare_refresh(
    cfg: &CaptureConfig,
    resume_ms: u64,
    selection: Option<&crate::ResumeScreenSelection>,
    start_control: &mut impl FnMut(
        &Path,
        u64,
        bool,
        Option<&crate::ResumeScreenSelection>,
        Option<SharedPrivateStaging>,
    ) -> Result<(LiveWgcControl, WgcTimingRecorder)>,
) -> std::result::Result<PreparedRefresh, &'static str> {
    let stage = PrivateStagingGuard::new(
        PrivateStaging::create_windows_wgc(&PathBuf::from(&cfg.out_dir)).map_err(|_| {
            "The resumed screen writer could not be created. Check the recording folder and try again."
        })?,
    );
    let stage_path = stage.path().ok_or(RESTART_FAILURE)?;
    let (control, timing) =
        start_control(&stage_path, resume_ms, true, selection, Some(stage.share()))
            .map_err(|_| RESTART_FAILURE)?;
    Ok(PreparedRefresh {
        control,
        stage,
        timing,
    })
}

/// Let the existing capture loop poll an unchanged source for up to two
/// 30 fps periods. Starting another native session can block the owner while
/// the original callback already holds a picture and sound is still gated.
/// Use the private opening, never the poll time, as the start of this budget.
pub(super) fn resume_opening(
    gate: &PauseGate,
    control: &LiveWgcControl,
    active: &Option<ActiveWriter>,
    force_replacement: bool,
) -> Option<Instant> {
    let opened = gate.screen_active_since()?;
    if force_replacement {
        return Some(opened);
    }
    if !live(control) {
        // Leave the original close or halt visible to the refusal path.
        return None;
    }
    let empty = active
        .as_ref()
        .is_some_and(|writer| writer.timing.accepted_frames() == 0);
    if empty && opened.elapsed() < Duration::from_millis(67) {
        return None;
    }
    Some(opened)
}

/// Start once after the gate opens so even a static source yields a fresh frame.
/// Startup failure retains the original owner for the shared recovery Pause.
#[allow(clippy::too_many_arguments)]
pub(super) fn activate_after_resume(
    cfg: &CaptureConfig,
    stop: &Arc<AtomicBool>,
    gate: &PauseGate,
    control: &mut LiveWgcControl,
    active: &mut Option<ActiveWriter>,
    opened: Instant,
    resume_ms: u64,
    selection: Option<&crate::ResumeScreenSelection>,
    force_replacement: bool,
    start_control: &mut impl FnMut(
        &Path,
        u64,
        bool,
        Option<&crate::ResumeScreenSelection>,
        Option<SharedPrivateStaging>,
    ) -> Result<(LiveWgcControl, WgcTimingRecorder)>,
) -> Result<RefreshOutcome> {
    if stop.load(Ordering::Acquire)
        || gate.screen_active_since().is_none()
        || (!force_replacement && original_ready(control, active))
    {
        return Ok(RefreshOutcome::Complete(None));
    }
    let prepared = match prepare_refresh(cfg, resume_ms, selection, start_control) {
        Ok(prepared) => prepared,
        Err(cause) => return Ok(retained_failure(control, active, cause, force_replacement)),
    };
    // This observes one startup, never retries it. A native session that never
    // supplies a picture cannot complete the user's pending Resume command.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if stop.load(Ordering::Acquire) || gate.screen_active_since().is_none() {
            return Ok(RefreshOutcome::Complete(None));
        }
        if !force_replacement && original_ready(control, active) {
            return Ok(unused_refresh(prepared));
        }
        if !prepared.is_ready() {
            return Ok(retained_failure(
                control,
                active,
                "The selected screen capture closed while restarting.",
                force_replacement,
            ));
        }
        if prepared.timing.accepted_frames() > 0 {
            break;
        }
        if Instant::now() >= deadline {
            return Ok(retained_failure(
                control,
                active,
                "The selected screen capture restarted but did not deliver a new picture.",
                force_replacement,
            ));
        }
        thread::sleep(Duration::from_millis(2));
    }
    refresh_empty_after_resume(
        stop,
        gate,
        control,
        active,
        opened,
        resume_ms,
        prepared,
        force_replacement,
    )
}

fn live(control: &LiveWgcControl) -> bool {
    !control.source_closed.load(Ordering::Acquire)
        && !control.capture_halted.load(Ordering::Acquire)
}

fn original_ready(control: &LiveWgcControl, active: &Option<ActiveWriter>) -> bool {
    live(control)
        && active
            .as_ref()
            .is_some_and(|writer| writer.timing.accepted_frames() > 0)
}

fn retained_failure(
    control: &LiveWgcControl,
    active: &Option<ActiveWriter>,
    cause: &'static str,
    force_replacement: bool,
) -> RefreshOutcome {
    if !force_replacement && original_ready(control, active) {
        RefreshOutcome::Complete(None)
    } else {
        RefreshOutcome::RetainedFailure(cause)
    }
}

/// Transfer ownership only after the candidate admitted a real post-open frame.
#[allow(clippy::too_many_arguments)]
pub(super) fn refresh_empty_after_resume(
    stop: &Arc<AtomicBool>,
    gate: &PauseGate,
    control: &mut LiveWgcControl,
    active: &mut Option<ActiveWriter>,
    opened: Instant,
    resume_ms: u64,
    mut prepared: PreparedRefresh,
    force_replacement: bool,
) -> Result<RefreshOutcome> {
    if stop.load(Ordering::Acquire) || gate.screen_active_since().is_none() {
        return Ok(RefreshOutcome::Complete(None));
    }
    let current = active
        .as_ref()
        .ok_or_else(|| error("The resumed screen writer is missing."))?;
    if current.timing.accepted_frames() != 0 {
        if force_replacement {
            return Ok(RefreshOutcome::RetainedFailure(
                "The prior screen source wrote a frame during replacement. The take remains paused.",
            ));
        }
        return Ok(unused_refresh(prepared));
    }
    let retired = control
        .take_empty_writer
        .as_mut()
        .ok_or_else(|| error("The screen recorder cannot refresh its paused picture."))?(
        opened
    )?;
    let Some(retired) = retired else {
        // A genuine post-Resume frame entered the original writer while the
        // candidate was starting. Keep that writer; discard only the candidate.
        if force_replacement {
            return Ok(RefreshOutcome::RetainedFailure(
                "The prior screen source wrote a frame during replacement. The take remains paused.",
            ));
        }
        return Ok(unused_refresh(prepared));
    };
    // Promotion checks the candidate under its callback mutex BEFORE invoking
    // this retirement. If that check fails, the original effects are untouched.
    if prepared
        .control
        .promote_with(&mut || control.retire_effects())
        .is_err()
    {
        let restored = control
            .insert_writer
            .as_mut()
            .ok_or_else(|| error("The original screen writer cannot be restored."))?(
            WriterSwap {
                encoder: retired.encoder,
                timing: retired.timing,
            },
        );
        if let Err(failure) = restored {
            let (_, unused) = *failure;
            drop(unused);
            return Err(error(RESTART_FAILURE));
        }
        let _ = prepared.control.close_at(Instant::now());
        drop(prepared);
        return Ok(RefreshOutcome::RetainedFailure(RESTART_FAILURE));
    }
    // Commit both owners before closing the retired empty encoder. A failure
    // closing an unused owner must never destroy the newly viable recording.
    let PreparedRefresh {
        control: candidate,
        stage,
        timing,
    } = prepared;
    let mut previous_control = std::mem::replace(control, candidate);
    let previous_active = active.replace(ActiveWriter {
        stage: WriterStage::Private(stage),
        timing,
        reserved_start_ms: resume_ms,
    });
    Ok(RefreshOutcome::Complete(Some(Box::new(move || {
        let finished = retired.encoder.finish();
        retired
            .timing
            .encoder_finished(Instant::now(), finished.is_ok());
        retired
            .timing
            .writer_sealed(Instant::now(), finished.is_ok());
        let closed = previous_control.close_at(opened);
        drop(previous_control);
        drop(previous_active);
        (finished.is_err() || closed.is_err())
            .then(|| "The replaced screen writer could not close cleanly.".into())
    }))))
}

fn unused_refresh(mut prepared: PreparedRefresh) -> RefreshOutcome {
    // No new private pictures while another stream is still preparing.
    prepared.control.suspend_picture(true);
    RefreshOutcome::Complete(Some(Box::new(move || {
        prepared.control.close_at(Instant::now()).err().map(|_| {
            "The unused screen refresh could not close cleanly (native capture close error).".into()
        })
    })))
}
