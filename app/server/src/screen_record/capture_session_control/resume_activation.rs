//! Settle native Resume activation and, on failure, seal a real Pause.

use super::{
    pause::{boundary_delivery_reason, refusal},
    *,
};
use cut_core::{error_codes, CutError, VerbResult};
use record_capture::{
    BoundaryRequestResult, PauseHandle, RecordingStream, StreamBoundary, StreamBoundaryKind,
};
use record_recovery::ScreenEndCause;
use serde_json::{json, Value};

pub(super) const ACTIVATION_TIMEOUT: &str = "A recording source did not resume in time.";
const SUGGESTED_ACTION: &str = "Choose another source while paused, or Stop and save.";
const CAMERA_SUGGESTED_ACTION: &str =
    "Choose another source while paused, continue with camera only, or Stop and save.";

#[derive(Debug)]
pub(super) struct ResumeRefusal {
    generation: u64,
    pub(super) reason: String,
    cause: &'static str,
    pub(super) screen_cause: Option<ScreenEndCause>,
}

impl ResumeRefusal {
    pub(super) fn new(generation: u64, cause: &'static str) -> Self {
        Self {
            generation,
            reason: format!("Can't resume: {cause} The recording is still paused."),
            cause,
            screen_cause: None,
        }
    }

    pub(super) fn for_stream(
        generation: u64,
        stream: RecordingStream,
        window_title: Option<&str>,
        worker_reason: &str,
    ) -> Self {
        let (cause, screen_cause) = match stream {
            RecordingStream::ScreenVideo if selected_window_closed(window_title, worker_reason) => (
                "The selected window closed.",
                Some(ScreenEndCause::WindowClosed),
            ),
            RecordingStream::ScreenVideo if worker_reason == record_capture::RESUME_SAVE_REFUSAL => (
                "The resumed recording could not be saved. Check the recording folder and try again.",
                Some(ScreenEndCause::ScreenRestartUnavailable),
            ),
            RecordingStream::ScreenVideo => (
                "The selected screen source could not restart.",
                Some(ScreenEndCause::ScreenRestartUnavailable),
            ),
            RecordingStream::CameraVideo => ("The camera could not resume.", None),
            RecordingStream::MicrophoneAudio => ("The microphone could not resume.", None),
            RecordingStream::SystemAudio => ("System sound could not resume.", None),
            RecordingStream::InputEvents => {
                ("Pointer and keyboard recording could not resume.", None)
            }
        };
        let mut failure = Self::new(generation, cause);
        failure.screen_cause = screen_cause;
        failure
    }

    pub(super) fn error(&self) -> CutError {
        CutError::new(error_codes::CONFLICT, &self.reason, self.cause)
            .with_suggested_action(SUGGESTED_ACTION)
    }

    pub(super) fn json(&self, camera_available: bool) -> Value {
        let mut allowed_choices = vec!["retry"];
        if camera_available {
            allowed_choices.push("camera_only");
        }
        allowed_choices.push("stop");
        json!({"reason": self.reason, "cause": self.cause, "allowed_choices": allowed_choices})
    }
}

fn selected_window_closed(window_title: Option<&str>, worker_reason: &str) -> bool {
    // The native reason is used only to recognize a known source event.
    window_title.is_some()
        && matches!(worker_reason,
            "Can't resume: The selected window closed while Resume was waiting for the other streams. The recording is still paused. Choose a screen source in recording settings, or stop to save what you recorded."
            | "Can't resume: The selected window was closed. Choose a screen source while paused, or stop to save the recording. The recording is still paused. Choose a screen source in recording settings, or stop to save what you recorded."
        )
}

impl CaptureSessionControl {
    pub(crate) fn bind_camera_resume_viability(
        &self,
        viability: Arc<AtomicBool>,
    ) -> Result<(), CutError> {
        let mut timeline = self.timeline();
        if self.stop_requested()
            || timeline.pause.camera_resume_viability.is_some()
            || !timeline
                .pause
                .handles
                .contains_key(&RecordingStream::CameraVideo)
        {
            return Err(refusal(
                "Camera continuation is unavailable for this recording.",
            ));
        }
        timeline.pause.camera_resume_viability = Some(viability);
        Ok(())
    }

    pub(super) fn camera_resume_available(&self, timeline: &CaptureSceneTimeline) -> bool {
        !self.stop_requested()
            && timeline
                .pause
                .camera_resume_viability
                .as_ref()
                .is_some_and(|camera| camera.load(Ordering::Acquire))
    }

    pub(super) fn camera_only_choice_available(&self, timeline: &CaptureSceneTimeline) -> bool {
        self.camera_resume_available(timeline)
            && timeline
                .paused_settings
                .as_ref()
                .is_none_or(|settings| timeline.pause.screen_activation && !settings.screen_ended())
    }

    pub(crate) fn resume_refusal_reply(
        &self,
        capture_id: &str,
        generation: Option<u64>,
        delivery_error: Option<&CutError>,
    ) -> Option<VerbResult> {
        let timeline = self.timeline();
        if self.stop_requested() || timeline.coordinator.phase() != SessionPhase::Paused {
            return None;
        }
        let failure = timeline.pause.resume_refusal.as_ref()?;
        if generation.is_some_and(|generation| failure.generation != generation)
            || delivery_error.is_some_and(|error| error.cause != failure.cause)
        {
            return None;
        }
        let camera_available = self.camera_only_choice_available(&timeline);
        let mut error = failure.error();
        if camera_available {
            error = error.with_suggested_action(CAMERA_SUGGESTED_ACTION);
        }
        let mut reply = VerbResult::err(error);
        reply.result = Some(json!({
            "capture_id": capture_id, "action": "resume", "state": "paused",
            "generation": failure.generation, "resume_refusal": failure.json(camera_available),
        }));
        Some(reply)
    }

    /// The worker closed the gate before this poll. Persist its cause and issue
    /// its real boundary once under the coordinator lock, then contact workers.
    pub(crate) fn recover_failed_resume_activation(&self) -> Result<(), CutError> {
        let gate = self.pause_gate();
        let Some(failure) = gate
            .resume_activation_status()
            .and_then(|status| status.failure)
        else {
            return Ok(());
        };
        let (command, handles) = {
            let mut timeline = self.timeline();
            let status = timeline.coordinator.status_at(failure.failed_at);
            if self.stop_requested()
                || gate.is_terminal()
                || status.phase.is_terminal()
                || status.latest_generation != Some(failure.generation)
            {
                return Ok(());
            }
            let title = timeline
                .paused_settings
                .as_ref()
                .and_then(|settings| settings.resume_window_title(failure.generation));
            timeline.pause.resume_refusal = Some(ResumeRefusal::for_stream(
                failure.generation,
                failure.stream,
                title,
                &failure.cause,
            ));
            let command = timeline
                .coordinator
                .pause_after_resume_activation_failure()
                .map_err(refusal)?;
            (
                command,
                timeline.pause.handles.values().cloned().collect::<Vec<_>>(),
            )
        };
        if let Some(command) = command {
            self.send_recovery_pause(command.boundary, command.failure.failed_at, handles)?;
        }
        Ok(())
    }

    pub(crate) fn expire_resume_activation(
        &self,
        generation: u64,
        at: Instant,
    ) -> Result<(), CutError> {
        if self.cancel_resume_boundary(generation, at) {
            return Ok(());
        }
        let (boundary, handles) = {
            let mut timeline = self.timeline();
            if self.stop_requested()
                || timeline.coordinator.phase() != SessionPhase::Recording
                || timeline.coordinator.status_at(at).latest_generation != Some(generation)
            {
                return Ok(());
            }
            if !timeline
                .coordinator
                .pause_gate_closer()
                .close_for_resume_timeout_at(generation, at)
            {
                return Ok(());
            }
            let BoundaryRequestResult::Issued(boundary) = timeline.coordinator.request_pause_at(at)
            else {
                return Err(refusal("Capture is closed, but the recording streams could not be told to pause. Stop to save what was recorded."));
            };
            timeline.pause.resume_refusal =
                Some(ResumeRefusal::new(generation, ACTIVATION_TIMEOUT));
            (
                boundary,
                timeline.pause.handles.values().cloned().collect::<Vec<_>>(),
            )
        };
        self.send_recovery_pause(boundary, at, handles)
    }

    /// How long the pause/resume driver waits for a silent recording source
    /// before it acts.
    pub(crate) fn driver_wait(&self, default: std::time::Duration) -> std::time::Duration {
        #[cfg(test)]
        if let Some(wait) = self.state.resume_wait_for_test.get() {
            return *wait;
        }
        default
    }

    /// Lets a test reach the driver's deadline without waiting for it.
    #[cfg(test)]
    #[allow(dead_code)] // called by the private test suite only
    pub(crate) fn shorten_driver_wait_for_test(&self, wait: std::time::Duration) {
        let _ = self.state.resume_wait_for_test.set(wait);
    }

    pub(crate) fn resume_recovery_pending(&self, generation: Option<u64>) -> bool {
        let timeline = self.timeline();
        timeline.coordinator.phase() == SessionPhase::Pausing
            && timeline
                .pause
                .resume_refusal
                .as_ref()
                .is_some_and(|failure| {
                    generation.is_none_or(|generation| failure.generation == generation)
                })
    }

    fn send_recovery_pause(
        &self,
        boundary: StreamBoundary,
        at: Instant,
        handles: Vec<Arc<dyn PauseHandle>>,
    ) -> Result<(), CutError> {
        let mut delivery_failure = None;
        for handle in handles {
            if self.stop_requested() || self.pause_gate().is_terminal() {
                return Err(refusal(
                    "This recording is ending. Pause and resume are unavailable.",
                ));
            }
            if handle.request_boundary(&boundary, at).is_err() {
                delivery_failure.get_or_insert(handle.stream());
            }
        }
        if let Some(stream) = delivery_failure {
            // Capture is already closed. Never forge a seal or Stop on behalf
            // of the caller. Other streams still received their Pause.
            return Err(CutError::new(
                error_codes::CONFLICT,
                "Resume failed. Capture is closed, but a recording stream could not confirm the pause.",
                boundary_delivery_reason(StreamBoundaryKind::Pause, stream),
            ).with_suggested_action("Read screen_record.status, or Stop to save what was recorded."));
        }
        Ok(())
    }
}
