//! Take-owned settings draft and the native selection for one Resume generation.
use super::*;
use crate::screen_record::paused_settings::{
    PausedSettings, PausedSettingsError, ResumeArgs, ResumePlan, SettingsPatch,
};
use cut_core::{error_codes, CutError};
use record_capture::{NativeResumeSelection, ResumeSelectionRead};

#[cfg(target_os = "linux")]
#[derive(Debug)]
pub(super) struct PausedPortal {
    kind: crate::screen_record::paused_settings::PortalKind,
    grant: record_capture::ResumePortalSource,
}

#[cfg(target_os = "linux")]
pub(in crate::screen_record) struct PortalPickerClaim(CaptureSessionControl);

#[cfg(target_os = "linux")]
impl Drop for PortalPickerClaim {
    fn drop(&mut self) {
        self.0
            .state
            .paused_portal_picker
            .store(false, Ordering::Release);
    }
}

pub(in crate::screen_record) struct ResumeAdmission {
    pub(in crate::screen_record) camera_retirement: bool,
    pub(in crate::screen_record) camera_device: Option<String>,
    pub(in crate::screen_record) screen_source:
        Option<crate::screen_record::paused_settings::SourceSelection>,
    pub(in crate::screen_record) microphone_selected: bool,
    pub(in crate::screen_record) microphone_choice:
        Option<(String, record_capture::MicrophoneSource)>,
    pub(in crate::screen_record) microphone_enabled: bool,
    pub(in crate::screen_record) microphone: Option<record_capture::MicrophoneSource>,
    pub(in crate::screen_record) system_audio: bool,
}

pub(in crate::screen_record) struct ResumeCandidate {
    pub(in crate::screen_record) plan: ResumePlan,
    pub(in crate::screen_record) native: NativeResumeSelection,
}

impl CaptureSessionControl {
    /// Enable changed-source admission only when the installed native route
    /// actually consumes generation-bound settings.
    pub(in crate::screen_record) fn enable_paused_settings(
        &self,
        camera_device: Option<String>,
        start_settings: crate::screen_record::RecordedStartSettings,
        microphone: Option<record_capture::MicrophoneSource>,
        system_audio: bool,
    ) -> Result<(), CutError> {
        let mut timeline = self.timeline();
        if self.stop_requested()
            || timeline.coordinator.phase() != SessionPhase::Preparing
            || timeline.paused_settings.is_some()
        {
            return Err(conflict(
                "The recording settings must be initialized before Start.",
            ));
        }
        let mut settings = PausedSettings::new(camera_device.is_some());
        settings.camera_device = camera_device;
        settings.camera_presentation = start_settings.camera_presentation;
        settings.window_title = start_settings.window_title;
        settings.screen_source = start_settings.screen_source;
        settings.microphone_enabled = Some(microphone.is_some());
        settings.system_audio_enabled = Some(system_audio);
        settings.active_microphone = microphone;
        timeline.paused_settings = Some(settings);
        Ok(())
    }

    pub(in crate::screen_record) fn stage_recording_settings(
        &self,
        expected_revision: Option<u64>,
        patch: SettingsPatch,
    ) -> Result<u64, CutError> {
        let _request = self.state.pause_request.try_lock().map_err(|_| {
            conflict("Wait for the current Pause or Resume before changing recording settings.")
        })?;
        let mut timeline = self.timeline();
        if self.stop_requested() || timeline.coordinator.pause_gate().is_terminal() {
            return Err(conflict(
                "This recording is ending. The settings cannot change.",
            ));
        }
        #[cfg(target_os = "linux")]
        let clear_portal = patch.source.is_some();
        let phase = timeline.coordinator.phase();
        let settings = timeline.paused_settings.as_mut().ok_or_else(unsupported)?;
        let revision = settings.stage(phase, expected_revision, patch)?;
        #[cfg(target_os = "linux")]
        if clear_portal {
            timeline.paused_portal = None;
        }
        Ok(revision)
    }

    #[cfg(target_os = "linux")]
    pub(in crate::screen_record) fn claim_paused_portal_picker(
        &self,
        revision: u64,
    ) -> Result<PortalPickerClaim, CutError> {
        let _request = self
            .state
            .pause_request
            .try_lock()
            .map_err(|_| conflict("Wait for the current Pause or Resume to finish."))?;
        let timeline = self.timeline();
        timeline
            .paused_settings
            .as_ref()
            .ok_or_else(unsupported)?
            .check_reservation(timeline.coordinator.phase(), revision)?;
        if self.stop_requested() || timeline.coordinator.pause_gate().is_terminal() {
            return Err(conflict(
                "This recording is ending. The shared source cannot change.",
            ));
        }
        self.state
            .paused_portal_picker
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| conflict("Finish choosing a shared source first."))?;
        Ok(PortalPickerClaim(self.clone()))
    }

    #[cfg(target_os = "linux")]
    pub(in crate::screen_record) fn stage_portal_settings(
        &self,
        expected_revision: u64,
        patch: SettingsPatch,
        kind: crate::screen_record::paused_settings::PortalKind,
        grant: record_capture::LinuxPortalCaptureGrant,
    ) -> Result<u64, CutError> {
        let _request = self
            .state
            .pause_request
            .try_lock()
            .map_err(|_| conflict("Wait for the current Pause or Resume to finish."))?;
        let mut timeline = self.timeline();
        if self.stop_requested() || timeline.coordinator.pause_gate().is_terminal() {
            return Err(conflict(
                "This recording is ending. The shared source was not changed.",
            ));
        }
        let phase = timeline.coordinator.phase();
        let settings = timeline.paused_settings.as_mut().ok_or_else(unsupported)?;
        let revision = settings.stage(phase, Some(expected_revision), patch)?;
        timeline.paused_portal = Some(PausedPortal {
            kind,
            grant: record_capture::ResumePortalSource::new(grant),
        });
        Ok(revision)
    }

    #[cfg(target_os = "linux")]
    pub(in crate::screen_record) fn take_paused_portal(
        &self,
        revision: u64,
        kind: crate::screen_record::paused_settings::PortalKind,
    ) -> Result<record_capture::ResumePortalSource, CutError> {
        let mut timeline = self.timeline();
        let phase = timeline.coordinator.phase();
        let settings = timeline.paused_settings.as_ref().ok_or_else(unsupported)?;
        settings.check_reservation(phase, revision)?;
        if self.stop_requested()
            || timeline
                .paused_portal
                .as_ref()
                .is_none_or(|portal| portal.kind != kind)
        {
            return Err(conflict(
                "The shared screen selection is no longer available. Choose it again.",
            ));
        }
        Ok(timeline
            .paused_portal
            .take()
            .expect("validated portal")
            .grant)
    }

    pub(in crate::screen_record) fn planned_resume(
        &self,
        request: &ResumeArgs,
    ) -> Result<Option<ResumePlan>, PausedSettingsError> {
        let timeline = self.timeline();
        if let Some(settings) = timeline.paused_settings.as_ref() {
            let mut plan = settings.plan(
                timeline.coordinator.phase(),
                request.settings_revision,
                request.mode,
                self.camera_resume_available(&timeline),
            )?;
            if plan.ends_screen {
                let source = self.source_lifecycle_status();
                if source.state == record_capture::CaptureSourceLifecycleState::SourceLost
                    && settings.window_title.is_some()
                {
                    plan.screen_end_cause = record_recovery::ScreenEndCause::WindowClosed;
                } else if let Some(cause) = timeline
                    .pause
                    .resume_refusal
                    .as_ref()
                    .and_then(|failure| failure.screen_cause)
                {
                    plan.screen_end_cause = cause;
                }
            }
            return Ok(Some(plan));
        }
        if request.settings_revision.is_some() || request.mode != Default::default() {
            return Err(PausedSettingsError::Refusal(unsupported()));
        }
        Ok(None)
    }

    pub(in crate::screen_record) fn resume_admission(&self) -> ResumeAdmission {
        use record_capture::RecordingStream;
        let timeline = self.timeline();
        let selected = timeline.coordinator.selected_streams().streams();
        let microphone_selected = selected.contains(&RecordingStream::MicrophoneAudio);
        let system_audio = selected.contains(&RecordingStream::SystemAudio);
        let settings = timeline.paused_settings.as_ref();
        let (microphone_enabled, _) = settings
            .map_or((microphone_selected, system_audio), |settings| {
                settings.audio_selection(microphone_selected, system_audio)
            });
        ResumeAdmission {
            screen_source: settings.and_then(|settings| settings.screen_source.clone()),
            camera_device: settings.and_then(|settings| settings.camera_device.clone()),
            microphone_selected,
            microphone_choice: settings.and_then(|settings| settings.mic_choice.clone()),
            microphone_enabled,
            camera_retirement: timeline.pause.screen_activation
                && timeline
                    .pause
                    .handles
                    .contains_key(&RecordingStream::CameraVideo),
            microphone: timeline
                .paused_settings
                .as_ref()
                .and_then(|settings| settings.active_microphone.clone()),
            system_audio,
        }
    }

    pub(in crate::screen_record) fn remember_microphone_choice(
        &self,
        token: &str,
        source: record_capture::MicrophoneSource,
    ) {
        if let Some(settings) = self.timeline().paused_settings.as_mut() {
            settings.mic_choice = Some((token.to_owned(), source));
        }
    }

    pub(in crate::screen_record) fn remember_admitted_microphone(
        &self,
        source: record_capture::MicrophoneSource,
    ) {
        if let Some(settings) = self.timeline().paused_settings.as_mut() {
            settings.active_microphone = Some(source);
        }
    }

    pub(in crate::screen_record) fn is_paused_for_settings(&self) -> bool {
        let timeline = self.timeline();
        !self.stop_requested()
            && timeline.paused_settings.is_some()
            && timeline.coordinator.phase() == SessionPhase::Paused
            && !timeline.coordinator.pause_gate().is_terminal()
    }

    pub(in crate::screen_record) fn resume_selection(&self) -> Arc<ResumeSelectionRead> {
        let weak = Arc::downgrade(&self.state);
        Arc::new(move |generation| {
            let state = weak.upgrade()?;
            if state.stop.load(Ordering::Acquire) {
                return None;
            }
            let selection = state.resume_candidate.lock().ok()?;
            selection
                .as_ref()
                .filter(|(active, _, _)| *active == generation)
                .map(|(_, selection, _)| Arc::clone(selection))
        })
    }

    pub(super) fn resume_selection_pending(&self) -> bool {
        self.state
            .resume_candidate
            .lock()
            .map_or(true, |candidate| {
                candidate.as_ref().is_some_and(|(_, _, pending)| *pending)
            })
    }

    pub(super) fn publish_resume_selection(
        &self,
        generation: u64,
        candidate: Arc<NativeResumeSelection>,
    ) {
        *self
            .state
            .resume_candidate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((generation, candidate, true));
    }

    pub(in crate::screen_record) fn settle_resume_selection(
        &self,
        generation: u64,
        confirmed: bool,
    ) {
        let mut timeline = self.timeline();
        let phase = timeline.coordinator.phase();
        let stopped = self.stop_requested() || timeline.coordinator.pause_gate().is_terminal();
        let ended = timeline.paused_settings.as_mut().and_then(|settings| {
            if confirmed && !stopped {
                settings.committed(phase, generation)
            } else {
                settings.refused(generation);
                None
            }
        });
        if ended.is_some_and(|ended| ended.camera)
            && timeline.coordinator.retire_resumed_camera(generation)
        {
            timeline
                .pause
                .handles
                .remove(&record_capture::RecordingStream::CameraVideo);
            timeline.recording_scenes_camera_admitted = false;
        }
        if ended.is_some_and(|ended| ended.screen)
            && timeline
                .coordinator
                .retire_screen_after_camera_only(generation)
        {
            use record_capture::RecordingStream::{InputEvents, ScreenVideo};
            timeline.pause.handles.remove(&ScreenVideo);
            timeline.pause.handles.remove(&InputEvents);
            let gate = timeline.coordinator.pause_gate();
            let screen_end_ms = gate.last_recording_started_at().and_then(|at| {
                gate.compact_for_stream(record_capture::RecordingStream::CameraVideo, at)
            });
            if let Some(settings) = timeline.paused_settings.as_mut() {
                settings.screen_end_ms = screen_end_ms;
            }
        }
        let mut selection = self
            .state
            .resume_candidate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((active, _, pending)) = selection.as_mut() {
            if *active == generation {
                if confirmed && !stopped {
                    // The native publication worker can journal after the
                    // public acknowledgement. Retain its immutable facts.
                    *pending = false;
                } else {
                    *selection = None;
                }
            }
        }
    }

    pub(in crate::screen_record) fn refuse_settings_resume(
        &self,
        capture_id: &str,
        error: CutError,
        reason: &'static str,
        screen_cause: Option<record_recovery::ScreenEndCause>,
    ) -> Result<cut_core::VerbResult, CutError> {
        let generation = {
            let mut timeline = self.timeline();
            let status = timeline.coordinator.status();
            let generation = status
                .latest_generation
                .filter(|_| status.phase == SessionPhase::Paused);
            if let Some(generation) = generation {
                if !self.stop_requested() {
                    let mut failure =
                        super::resume_activation::ResumeRefusal::new(generation, reason);
                    failure.screen_cause = screen_cause;
                    timeline.pause.resume_refusal = Some(failure);
                }
            }
            generation
        };
        generation
            .and_then(|id| self.resume_refusal_reply(capture_id, Some(id), None))
            .ok_or(error)
    }
}

fn unsupported() -> CutError {
    conflict("This recording route cannot change its settings while paused.")
}

fn conflict(reason: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "Cut could not use these paused recording settings.",
        reason,
    )
    .with_suggested_action(
        "Read the current recording status. Stop and save if the recording cannot continue.",
    )
}
