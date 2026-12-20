//! Public pause/resume driven by the ordinary take's per-stream registry.

use super::capture_session_control::{CaptureSessionControl, PauseCommand, ResumeCandidate};
use super::paused_settings::{PausedSettingsError, ResumeArgs};
use super::{capture_registry, paused_settings_admission, recording_controls};
use crate::dispatch::parse_args;
use cut_core::{error_codes, CutError, VerbResult};
use record_capture::{SessionPhase, StreamBoundary, StreamBoundaryKind};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const ACK_TIMEOUT: Duration = Duration::from_secs(35);
// Reopen may take 5 s before a 120 s ScreenCast picker and 35 s activation.
const PORTAL_RESUME_MAX: Duration = Duration::from_secs(165);

pub(super) async fn pause(args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Args {
        capture_id: String,
    }
    let args: Args = parse_args(args)?;
    let control = lookup(&args.capture_id)?;
    let command = control.begin_pause_command(StreamBoundaryKind::Pause)?;
    let at = Instant::now();
    let boundary = control.request_pause_boundary(StreamBoundaryKind::Pause, at)?;
    wait(control, args.capture_id, boundary, at, command).await
}

pub(super) async fn resume(
    state: &crate::state::AppState,
    args: Value,
) -> Result<VerbResult, CutError> {
    issue_resume(Some(state), args).await
}

async fn issue_resume(
    state: Option<&crate::state::AppState>,
    args: Value,
) -> Result<VerbResult, CutError> {
    let args: ResumeArgs = parse_args(args)?;
    let control = lookup(&args.capture_id)?;
    let command = control.begin_pause_command(StreamBoundaryKind::Resume)?;
    let (at, boundary) = {
        let _project_transition = match state {
            Some(state) => Some(state.project_transition.lock().await),
            None => None,
        };
        let plan = match control.planned_resume(&args) {
            Ok(plan) => plan,
            Err(PausedSettingsError::Revision(error)) => return Err(error),
            Err(PausedSettingsError::Refusal(error)) => {
                let reason = match args.mode {
                    super::paused_settings::ResumeMode::CameraOnly => {
                        super::paused_settings::CAMERA_CANNOT_CONTINUE
                    }
                    _ => "The paused recording settings could not be applied.",
                };
                return control.refuse_settings_resume(&args.capture_id, error, reason, None);
            }
        };
        let candidate = match plan {
            Some(mut plan)
                if state.is_some() || plan.records_settings_cut() || plan.camera_only =>
            {
                let state = state.ok_or_else(|| {
                    conflict("The recording project must be open before changing settings.")
                })?;
                let current =
                    paused_settings_admission::current_project_control(state, &args.capture_id)
                        .await?;
                if !control.same_reservation(&current) {
                    return Err(recording_controls::no_recording());
                }
                let admission = control.resume_admission();
                match paused_settings_admission::admit(
                    state,
                    &args.capture_id,
                    &control,
                    &mut plan,
                    admission,
                )
                .await
                {
                    Ok(native) => Some(ResumeCandidate { plan, native }),
                    Err(failure) => {
                        return control.refuse_settings_resume(
                            &args.capture_id,
                            paused_settings_admission::unavailable(failure.reason),
                            failure.reason,
                            failure.screen_cause,
                        );
                    }
                }
            }
            // Legacy ordinary Resume uses precisely the existing native path.
            _ => None,
        };
        let at = Instant::now();
        let boundary =
            match control.request_configured_boundary(StreamBoundaryKind::Resume, at, candidate) {
                Ok(boundary) => boundary,
                Err(error) => {
                    return control
                        .resume_refusal_reply(&args.capture_id, None, Some(&error))
                        .ok_or(error)
                }
            };
        (at, boundary)
    };
    wait(control, args.capture_id, boundary, at, command).await
}

fn lookup(capture_id: &str) -> Result<CaptureSessionControl, CutError> {
    super::recovery::validate_capture_id(capture_id)?;
    capture_registry::active_capture_control(capture_id)
        .ok_or_else(recording_controls::no_recording)
}

async fn wait(
    control: CaptureSessionControl,
    capture_id: String,
    boundary: StreamBoundary,
    at: Instant,
    command: PauseCommand,
) -> Result<VerbResult, CutError> {
    // Dropping the transport waiter cannot cancel its native driver.
    tokio::spawn(async move {
        let _command = command;
        let (kind, generation) = (boundary.kind, boundary.generation);
        let result = drive(&control, capture_id, boundary, at).await;
        if kind == StreamBoundaryKind::Resume {
            control
                .settle_resume_selection(generation, result.as_ref().is_ok_and(|reply| reply.ok));
        }
        result
    })
    .await
    .map_err(|_| conflict("Pause or resume could not finish. Stop to save the recording."))?
}

async fn drive(
    control: &CaptureSessionControl,
    capture_id: String,
    boundary: StreamBoundary,
    at: Instant,
) -> Result<VerbResult, CutError> {
    let kind = boundary.kind;
    let ack_timeout = control.driver_wait(ACK_TIMEOUT);
    let mut deadline = at + ack_timeout;
    let mut awaiting_timeout_pause = false;
    loop {
        let now = Instant::now();
        if kind == StreamBoundaryKind::Resume {
            control.recover_failed_resume_activation()?;
        }
        let polled = control.poll_pause_boundary(now);
        let gate = control.pause_gate();
        if control.stop_requested() || gate.is_terminal() {
            return Err(conflict(
                "This recording is ending. Pause and resume are unavailable.",
            ));
        }
        if kind == StreamBoundaryKind::Resume {
            if let Some(reply) =
                control.resume_refusal_reply(&capture_id, Some(boundary.generation), None)
            {
                return Ok(reply);
            }
        }
        let status = polled?;
        let native_pending = kind == StreamBoundaryKind::Resume
            && gate.resume_activation_status().is_some_and(|activation| {
                activation.generation == boundary.generation
                    && (activation.failure.is_some() || !activation.awaiting_streams.is_empty())
            });
        let expected = match kind {
            StreamBoundaryKind::Pause => SessionPhase::Paused,
            StreamBoundaryKind::Resume => SessionPhase::Recording,
        };
        if status.phase == expected
            && status.latest_generation == Some(boundary.generation)
            && !native_pending
            && !gate.is_terminal()
        {
            return Ok(VerbResult::ok(json!({
                "capture_id": capture_id, "enabled": true,
                "action": if kind == StreamBoundaryKind::Pause { "pause" } else { "resume" },
                "state": if kind == StreamBoundaryKind::Pause { "paused" } else { "recording" },
                "reason": null, "logical_media_time_ms": status.logical_elapsed_ms,
                "generation": boundary.generation,
                "selected_streams": status.selected_streams.streams(), "awaiting_streams": [],
            })));
        }
        let ordinary_pending = status.latest_generation == Some(boundary.generation)
            && status.pending_boundary.is_some();
        if !(ordinary_pending
            || native_pending
            || kind == StreamBoundaryKind::Resume
                && control.resume_recovery_pending(Some(boundary.generation)))
        {
            return Err(conflict("This pause or resume did not complete. Read the recording status before trying again."));
        }
        if now >= deadline {
            // ScreenCast consent is a person-operated dialog with its own
            // finite portal deadline. Preserve the ordinary 35 s deadline
            // for every other silent recording stream.
            if kind == StreamBoundaryKind::Resume
                && cfg!(target_os = "linux")
                && now < at + PORTAL_RESUME_MAX
            {
                if gate.portal_consent_pending(boundary.generation) {
                    deadline = (now + ack_timeout).min(at + PORTAL_RESUME_MAX);
                    continue;
                }
                if let Some(approved) = gate.portal_consent_approved_at(boundary.generation) {
                    if now < approved + ack_timeout {
                        deadline = (approved + ack_timeout).min(at + PORTAL_RESUME_MAX);
                        continue;
                    }
                }
            }
            // A "pause ended" write still on its way to the drive decides this
            // Resume itself. Answering "failed" now would let capture open
            // afterwards. Stop ends this wait above.
            if kind == StreamBoundaryKind::Resume && gate.resume_commit_in_flight() {
                deadline = now + ack_timeout;
                continue;
            }
            if kind == StreamBoundaryKind::Resume {
                if awaiting_timeout_pause {
                    return Err(conflict(
                        "Capture is closed, but a recording stream has not confirmed the pause.",
                    ));
                }
                control.expire_resume_activation(boundary.generation, now)?;
                deadline = now + ack_timeout;
                awaiting_timeout_pause = true;
                continue;
            }
            // No successful answer without every selected stream. Stop is
            // independent of this wait and ends a take with an unsealed stream.
            let _ = control.terminalize();
            return Err(conflict(
                "A recording stream did not confirm pause in time. The recording is stopping to save what was recorded.",
            ));
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub(super) fn conflict(reason: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "Cut could not change the pause state.",
        reason,
    )
    .with_suggested_action(
        "Check the recording status before trying again. Stop saves what was recorded.",
    )
}
