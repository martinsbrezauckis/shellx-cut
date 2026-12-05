//! Per-stream native command registry on the take's existing coordinator.

use super::*;
use cut_core::{error_codes, CutError};
use record_capture::{
    AcknowledgementResult, BoundaryRequestResult, CaptureSourceLifecycleState, PauseGate,
    PauseHandle, PauseStreamCoordinatorStatus, RecordingStream, StreamAcknowledgement,
    StreamBoundary, StreamBoundaryKind,
};
use std::collections::BTreeMap;

const SOURCE_LOST_RESUME: &str =
    "The recording source is unavailable. The take stays paused; Stop saves what was recorded.";

#[derive(Default)]
pub(super) struct PauseControlRegistry {
    pub(super) enabled: bool,
    pub(super) handles: BTreeMap<RecordingStream, Arc<dyn PauseHandle>>,
    pub(super) screen_activation: bool,
    pub(super) camera_resume_viability: Option<Arc<AtomicBool>>,
    pub(super) resume_refusal: Option<super::resume_activation::ResumeRefusal>,
    pub(super) refusal: Option<String>,
}

impl std::fmt::Debug for PauseControlRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PauseControlRegistry")
            .field("enabled", &self.enabled)
            .field("streams", &self.handles.keys())
            .finish()
    }
}

pub(super) fn refusal(reason: impl Into<String>) -> CutError {
    let reason = reason.into();
    CutError::new(error_codes::CONFLICT, &reason, &reason).with_suggested_action(
        "Read screen_record.status. Resume when paused, or Stop to save the recording.",
    )
}

pub(super) fn boundary_delivery_reason(
    kind: StreamBoundaryKind,
    stream: RecordingStream,
) -> &'static str {
    use RecordingStream::*;
    match (kind, stream) {
        (StreamBoundaryKind::Pause, ScreenVideo) => "Pause could not reach the screen.",
        (StreamBoundaryKind::Pause, CameraVideo) => "Pause could not reach the camera.",
        (StreamBoundaryKind::Pause, MicrophoneAudio) => "Pause could not reach the microphone.",
        (StreamBoundaryKind::Pause, SystemAudio) => "Pause could not reach system sound.",
        (StreamBoundaryKind::Pause, InputEvents) => {
            "Pause could not reach pointer and keyboard recording."
        }
        (StreamBoundaryKind::Resume, ScreenVideo) => "Resume could not reach the screen.",
        (StreamBoundaryKind::Resume, CameraVideo) => "Resume could not reach the camera.",
        (StreamBoundaryKind::Resume, MicrophoneAudio) => "Resume could not reach the microphone.",
        (StreamBoundaryKind::Resume, SystemAudio) => "Resume could not reach system sound.",
        (StreamBoundaryKind::Resume, InputEvents) => {
            "Resume could not reach pointer and keyboard recording."
        }
    }
}

impl CaptureSessionControl {
    /// Call once before handing the shared clock to any native worker. A
    /// rehearsal never enables this registry. Camera is part of the same take.
    pub(crate) fn enable_pause(&self, camera: bool) -> Result<(), CutError> {
        let mut timeline = self.timeline();
        if timeline.coordinator.phase() != SessionPhase::Preparing
            || timeline.backend_clock.is_some()
            || self.stop_requested()
            || timeline.pause.enabled
        {
            return Err(refusal(
                "Pause controls must be prepared before recording starts.",
            ));
        }
        let selected = timeline.coordinator.selected_streams().streams();
        let streams = SelectedCaptureStreams::new(
            selected.contains(&RecordingStream::MicrophoneAudio),
            selected.contains(&RecordingStream::SystemAudio),
            camera,
            selected.contains(&RecordingStream::InputEvents),
        );
        let budget = timeline.coordinator.status().remaining_active_duration_ms;
        timeline.coordinator =
            PauseStreamCoordinator::new(streams, budget.map(Duration::from_millis));
        self.state
            .pause_gate
            .set(timeline.coordinator.pause_gate())
            .map_err(|_| refusal("Pause controls were already prepared."))?;
        self.state
            .pause_closer
            .set(timeline.coordinator.pause_gate_closer())
            .map_err(|_| refusal("Pause controls were already prepared."))?;
        timeline.pause.enabled = true;
        Ok(())
    }

    pub(crate) fn pause_gate(&self) -> PauseGate {
        self.state
            .pause_gate
            .get()
            .cloned()
            .unwrap_or_else(|| self.timeline().coordinator.pause_gate())
    }

    pub(crate) fn request_pause_boundary(
        &self,
        kind: StreamBoundaryKind,
        at: Instant,
    ) -> Result<StreamBoundary, CutError> {
        self.request_configured_boundary(kind, at, None)
    }

    pub(in crate::screen_record) fn request_configured_boundary(
        &self,
        kind: StreamBoundaryKind,
        at: Instant,
        candidate: Option<ResumeCandidate>,
    ) -> Result<StreamBoundary, CutError> {
        let _request =
            self.state.pause_request.try_lock().map_err(|_| {
                refusal("Pause or resume is still in progress. Wait for it to finish.")
            })?;
        if self.stop_requested() {
            return Err(refusal(
                "This recording is ending. Pause and resume are unavailable.",
            ));
        }
        #[cfg(target_os = "linux")]
        if self.state.paused_portal_picker.load(Ordering::Acquire) {
            return Err(refusal(
                "Finish choosing the shared source, or press Escape, then Resume.",
            ));
        }
        if self.resume_selection_pending() {
            return Err(refusal("Wait for the current Resume to finish."));
        }
        if kind == StreamBoundaryKind::Resume
            && candidate.as_ref().is_none_or(|new| {
                matches!(
                    new.native.screen,
                    record_capture::ResumeScreenSelection::Keep
                )
            })
            && !self.timeline().pause.screen_activation
            && self.state.source_lifecycle.status().state == CaptureSourceLifecycleState::SourceLost
        {
            return Err(refusal(SOURCE_LOST_RESUME));
        }
        let Some(closer) = self.state.pause_closer.get() else {
            return Err(refusal(super::super::recording_controls::REHEARSAL_REASON));
        };
        if !self.state.pause_ready.load(Ordering::Acquire) {
            return Err(refusal(
                "Pause controls are still getting ready. Wait a moment and try again.",
            ));
        }
        // An open gate can still be waiting for actual native activation.
        // Leave that transition to the Resume driver until it can settle.
        if kind == StreamBoundaryKind::Pause
            && self
                .pause_gate()
                .resume_activation_status()
                .is_some_and(|status| !status.awaiting_streams.is_empty())
        {
            return Err(refusal(
                "Pause or resume is still in progress. Wait for it to finish.",
            ));
        }
        // This closure precedes the timeline lock, which may be held by scene
        // journal fsync. Only the coordinator can reopen this same gate.
        let fast_closed = kind == StreamBoundaryKind::Pause && closer.close_for_pause_at(at);
        if fast_closed {
            self.state.audio_meters.clear_windows();
        }
        let result = self.request_pause_boundary_inner(kind, at, candidate);
        if fast_closed && result.is_err() {
            let _ = self.terminalize();
        }
        result
    }

    fn request_pause_boundary_inner(
        &self,
        kind: StreamBoundaryKind,
        at: Instant,
        candidate: Option<ResumeCandidate>,
    ) -> Result<StreamBoundary, CutError> {
        // A cancelled or refused resume may leave actual late replies in the
        // worker mailboxes. Drain one per worker while stable; the coordinator
        // rejects their old generation before any new command is issued.
        let stable = matches!(
            self.timeline().coordinator.phase(),
            SessionPhase::Recording | SessionPhase::Paused
        );
        if stable {
            self.poll_pause_boundary(at)?;
        }
        let (boundary, handles) = {
            let mut timeline = self.timeline();
            if self.stop_requested() || timeline.coordinator.phase().is_terminal() {
                return Err(refusal(
                    "This recording is ending. Pause and resume are unavailable.",
                ));
            }
            if !timeline.pause.enabled {
                return Err(refusal(super::super::recording_controls::REHEARSAL_REASON));
            }
            if timeline
                .coordinator
                .selected_streams()
                .streams()
                .iter()
                .any(|stream| !timeline.pause.handles.contains_key(stream))
            {
                return Err(refusal(
                    "Pause controls are still getting ready. Wait a moment and try again.",
                ));
            }
            if let Some(candidate) = candidate.as_ref() {
                let settings = timeline
                    .paused_settings
                    .as_ref()
                    .ok_or_else(|| refusal("Recording settings are unavailable."))?;
                settings
                    .check_reservation(timeline.coordinator.phase(), candidate.plan.revision)?;
            }
            if kind == StreamBoundaryKind::Resume {
                if let Some(settings) = timeline.paused_settings.as_ref() {
                    let streams = timeline.coordinator.selected_streams().streams();
                    let (mut microphone, mut system) = settings.audio_selection(
                        streams.contains(&RecordingStream::MicrophoneAudio),
                        streams.contains(&RecordingStream::SystemAudio),
                    );
                    if let Some(candidate) = candidate.as_ref() {
                        if let Some(change) = candidate.plan.settings.microphone.as_ref() {
                            microphone = change.enabled;
                        }
                        if let Some(change) = candidate.plan.settings.system_audio {
                            system = change;
                        }
                    }
                    if !timeline.coordinator.stage_resume_audio(microphone, system) {
                        return Err(refusal(
                            "A selected sound stream is unavailable for this Resume.",
                        ));
                    }
                }
            }
            let requested = match kind {
                StreamBoundaryKind::Pause => timeline.coordinator.request_pause_at(at),
                StreamBoundaryKind::Resume
                    if candidate
                        .as_ref()
                        .is_some_and(|candidate| candidate.plan.camera_only) =>
                {
                    timeline.coordinator.request_camera_only_resume_at(at)
                }
                StreamBoundaryKind::Resume
                    if candidate.as_ref().is_some_and(|candidate| {
                        matches!(
                            candidate.native.camera,
                            record_capture::ResumeDeviceChange::End
                                | record_capture::ResumeDeviceChange::Replace(_)
                        )
                    }) =>
                {
                    timeline
                        .coordinator
                        .request_resume_with_camera_retirement_at(at)
                }
                StreamBoundaryKind::Resume => timeline.coordinator.request_resume_at(at),
            };
            let BoundaryRequestResult::Issued(boundary) = requested else {
                return Err(refusal(match timeline.coordinator.phase() {
                    SessionPhase::Preparing => {
                        "The recording is still starting. Wait for its first frame."
                    }
                    SessionPhase::Paused => {
                        "This recording is already paused. Resume to continue recording."
                    }
                    SessionPhase::Recording => {
                        "This recording is already recording. Pause it before resuming."
                    }
                    _ => "Pause or resume is still in progress. Wait for it to finish.",
                }));
            };
            if let Some(mut candidate) = candidate {
                candidate.native.settings_cut = candidate
                    .plan
                    .records_settings_cut()
                    .then(|| candidate.plan.settings_cut(boundary.generation));
                let reserved = timeline
                    .paused_settings
                    .as_mut()
                    .expect("validated settings")
                    .reserve(SessionPhase::Paused, boundary.generation, candidate.plan);
                if let Err(error) = reserved {
                    timeline.coordinator.cancel_resume_at(at);
                    return Err(error);
                }
                self.publish_resume_selection(boundary.generation, Arc::new(candidate.native));
            }
            timeline.pause.refusal = None;
            timeline.pause.resume_refusal = None;
            let handles = timeline
                .pause
                .handles
                .values()
                .filter(|handle| boundary.streams().contains(&handle.stream()))
                .cloned()
                .collect::<Vec<_>>();
            (boundary, handles)
        };
        // Never hold the owner/scene lock while calling a worker. The trait
        // only enqueues work; the native operation runs on its own thread.
        for handle in handles {
            if self.stop_requested() {
                return Err(refusal(
                    "This recording is ending. Pause and resume are unavailable.",
                ));
            }
            if handle.request_boundary(&boundary, at).is_err() {
                let reason = boundary_delivery_reason(kind, handle.stream());
                let mut timeline = self.timeline();
                timeline.pause.refusal = Some(reason.into());
                if kind == StreamBoundaryKind::Resume {
                    // Delivery failure is the coordinator's cancellation;
                    // only a native worker can produce an acknowledgement.
                    if timeline.coordinator.cancel_resume_at(at) {
                        let failure = super::resume_activation::ResumeRefusal::new(
                            boundary.generation,
                            reason,
                        );
                        let error = failure.error();
                        timeline.pause.resume_refusal = Some(failure);
                        drop(timeline);
                        self.settle_resume_selection(boundary.generation, false);
                        return Err(error);
                    }
                }
                drop(timeline);
                if kind == StreamBoundaryKind::Pause {
                    let _ = self.terminalize();
                }
                return Err(refusal(reason));
            }
        }
        Ok(boundary)
    }

    pub(crate) fn cancel_resume_boundary(&self, generation: u64, at: Instant) -> bool {
        let mut timeline = self.timeline();
        if self.stop_requested()
            || timeline.coordinator.status().latest_generation != Some(generation)
        {
            return false;
        }
        let cancelled = timeline.coordinator.cancel_resume_at(at);
        if cancelled {
            timeline.pause.resume_refusal = Some(super::resume_activation::ResumeRefusal::new(
                generation,
                super::resume_activation::ACTIVATION_TIMEOUT,
            ));
        }
        cancelled
    }

    pub(crate) fn poll_pause_boundary(
        &self,
        at: Instant,
    ) -> Result<PauseStreamCoordinatorStatus, CutError> {
        if self.state.source_lifecycle.status().state == CaptureSourceLifecycleState::SourceLost {
            let mut timeline = self.timeline();
            if timeline.coordinator.phase() == SessionPhase::Resuming
                && !timeline.pause.screen_activation
            {
                timeline.coordinator.cancel_resume_at(at);
                timeline.pause.refusal = Some(SOURCE_LOST_RESUME.into());
                return Err(refusal(SOURCE_LOST_RESUME));
            }
        }
        let handles = self
            .timeline()
            .pause
            .handles
            .values()
            .cloned()
            .collect::<Vec<_>>();
        // One reply per selected worker per poll keeps even a faulty producer
        // bounded. Identity is checked before the coordinator sees its reply.
        for handle in handles {
            let Some(reply) = handle.poll_acknowledgement() else {
                continue;
            };
            let stream = match reply {
                StreamAcknowledgement::PauseSealed { stream, .. }
                | StreamAcknowledgement::ResumeReady { stream, .. }
                | StreamAcknowledgement::ResumeRefused { stream, .. } => stream,
            };
            if stream != handle.stream() {
                // Never accept another stream's reply. A failed Resume is
                // already closed and stays available for explicit Stop.
                if !self.resume_recovery_pending(None) {
                    let _ = self.terminalize();
                }
                return Err(refusal(
                    "A recording stream returned another stream's pause reply.",
                ));
            }
            let mut timeline = self.timeline();
            if self.stop_requested() {
                timeline.coordinator.stop_at(at);
                continue;
            }
            if timeline.coordinator.phase() == SessionPhase::Resuming
                && !timeline.pause.screen_activation
                && self.state.source_lifecycle.status().state
                    == CaptureSourceLifecycleState::SourceLost
            {
                timeline.coordinator.cancel_resume_at(at);
                timeline.pause.refusal = Some(SOURCE_LOST_RESUME.into());
                return Err(refusal(SOURCE_LOST_RESUME));
            }
            match timeline.coordinator.acknowledge_at(reply, at) {
                AcknowledgementResult::Accepted { .. } => {}
                AcknowledgementResult::ResumeRefused(native) => {
                    let worker_reason = handle.resume_refusal_reason(native.generation);
                    let title = timeline
                        .paused_settings
                        .as_ref()
                        .and_then(|settings| settings.resume_window_title(native.generation));
                    let failure = super::resume_activation::ResumeRefusal::for_stream(
                        native.generation,
                        stream,
                        title,
                        worker_reason.as_deref().unwrap_or_default(),
                    );
                    let error = failure.error();
                    timeline.pause.resume_refusal = Some(failure);
                    return Err(error);
                }
                AcknowledgementResult::Rejected(_) => {
                    // Late/duplicate/wrong-generation replies cannot open the
                    // gate or replace a later transition. Keep awaiting truth.
                }
            }
        }
        Ok(self.timeline().coordinator.status_at(at))
    }
}
