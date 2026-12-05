//! Public projection of the same coordinator that owns the worker gate.

use super::*;
use cut_core::CutError;
use record_capture::StreamBoundaryKind;
use serde_json::{json, Value};

/// Owns the public command from take lookup through the native driver's result.
pub(in crate::screen_record) struct PauseCommand(CaptureSessionControl);

impl Drop for PauseCommand {
    fn drop(&mut self) {
        *self.0.pause_command() = None;
    }
}

impl CaptureSessionControl {
    fn pause_command(&self) -> std::sync::MutexGuard<'_, Option<StreamBoundaryKind>> {
        self.state
            .pause_command
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(in crate::screen_record) fn begin_pause_command(
        &self,
        kind: StreamBoundaryKind,
    ) -> Result<PauseCommand, CutError> {
        // This lock is independent of the timeline so Pause can still close
        // capture immediately while the timeline is writing a receipt.
        let mut pending = self.pause_command();
        if pending.is_some() {
            return Err(super::pause::refusal(
                "Pause or resume is still in progress. Wait for it to finish.",
            ));
        }
        *pending = Some(kind);
        Ok(PauseCommand(self.clone()))
    }

    pub(crate) fn pause_status_at(&self, at: Instant) -> Value {
        // A bounded Resume caller can leave before a late recovery seal.
        // Status may collect those actual replies without starting another edge.
        if self.resume_recovery_pending(None) && !self.stop_requested() {
            let _ = self.poll_pause_boundary(at);
        }
        let timeline = self.timeline();
        let gate = timeline.coordinator.pause_gate();
        let status = timeline.coordinator.status_at(at);
        let activation = gate.resume_activation_status();
        let awaiting_native_activation = activation.as_ref().is_some_and(|activation| {
            status.phase == SessionPhase::Recording
                && status.latest_generation == Some(activation.generation)
                && !activation.awaiting_streams.is_empty()
        });
        let settings_commit_pending =
            status.phase == SessionPhase::Recording && self.resume_selection_pending();
        let (enabled, state, reason) =
            if self.stop_requested() || gate.is_terminal() || status.phase.is_terminal() {
                (
                    false,
                    "unavailable",
                    Some("This recording is ending. Pause and resume are unavailable."),
                )
            } else if !timeline.pause.enabled {
                (
                    false,
                    "unavailable",
                    Some(super::super::recording_controls::REHEARSAL_REASON),
                )
            } else if status.phase == SessionPhase::Preparing {
                (
                    false,
                    "idle",
                    Some("The recording is still starting. Wait for its first frame."),
                )
            } else {
                let state = match status.phase {
                    SessionPhase::Preparing => "idle",
                    SessionPhase::Recording
                        if awaiting_native_activation || settings_commit_pending =>
                    {
                        "resuming"
                    }
                    SessionPhase::Recording => "recording",
                    SessionPhase::Pausing => "pausing",
                    SessionPhase::Paused => "paused",
                    SessionPhase::Resuming => "resuming",
                    SessionPhase::Stopped => "unavailable",
                };
                let pending = matches!(state, "paused" | "recording")
                    .then(|| *self.pause_command())
                    .flatten();
                let (state, reason) = if let Some(kind) = pending {
                    let state = match kind {
                        StreamBoundaryKind::Pause => "pausing",
                        StreamBoundaryKind::Resume => "resuming",
                    };
                    (
                        state,
                        Some("Pause or resume is still in progress. Wait for it to finish."),
                    )
                } else {
                    let reason = match (state, timeline.pause.resume_refusal.as_ref()) {
                        ("paused", Some(refusal)) => Some(refusal.reason.as_str()),
                        ("pausing", Some(_)) => Some(
                            "Resume failed. Waiting for the recording streams to finish pausing.",
                        ),
                        _ => timeline.pause.refusal.as_deref(),
                    };
                    (state, reason)
                };
                (true, state, reason)
            };
        let awaiting_streams = if awaiting_native_activation {
            activation
                .map(|activation| activation.awaiting_streams)
                .unwrap_or_default()
        } else {
            status
                .pending_boundary
                .map(|pending| pending.awaiting_streams)
                .unwrap_or_default()
        };
        let mut result = json!({
            "enabled": enabled, "state": state, "reason": reason,
            "logical_media_time_ms": status.logical_elapsed_ms,
            "selected_streams": status.selected_streams.streams(),
            "awaiting_streams": awaiting_streams, "generation": status.latest_generation,
        });
        if let Some(settings) = timeline.paused_settings.as_ref() {
            result["settings"] = json!({
                "revision": settings.revision(),
                "camera_change_allowed": settings.camera_change_allowed(),
                "camera_only_available": self.camera_only_choice_available(&timeline),
                "screen_ended": settings.screen_ended(),
                "camera_presentation": settings.screen_ended().then_some(settings.camera_presentation),
                "screen_end": settings.screen_end_ms.zip(settings.screen_end_cause).map(|(at_ms, cause)| json!({
                    "recorded_ms": at_ms, "cause": cause,
                    "detail": format!("Screen ended at {}.{:03} s. Reason: {}.", at_ms / 1000, at_ms % 1000, cause.detail()),
                })),
                "portal_choice_available": cfg!(target_os = "linux"),
            });
        }
        if state == "paused" {
            if let Some(refusal) = timeline.pause.resume_refusal.as_ref() {
                result["resume_refusal"] =
                    refusal.json(self.camera_only_choice_available(&timeline));
            }
        }
        result
    }
}
