//! Settings staged for a single recording. The take's existing coordinator owns
//! the shared clock, stream admission and actual Pause/Resume transitions.

use cut_core::{error_codes, CutError};
use record_capture::SessionPhase;
use record_recovery::ScreenEndCause;

mod selection;

pub(super) use selection::{
    CameraPresentation, ConfigurePausedArgs, PortalKind, ResumeArgs, ResumeMode, SettingsPatch,
    SourceSelection,
};

const CAMERA_UNAVAILABLE: &str =
    "Only a camera that is still part of this take can change. Start another recording to add a camera.";
const SCREEN_ENDED: &str =
    "This take's screen has ended. Start another recording to capture a screen.";

pub(super) const CAMERA_CANNOT_CONTINUE: &str = "The camera cannot continue this recording.";

#[derive(Debug)]
pub(super) enum PausedSettingsError {
    Revision(CutError),
    Refusal(CutError),
}

impl From<PausedSettingsError> for CutError {
    fn from(error: PausedSettingsError) -> Self {
        match error {
            PausedSettingsError::Revision(error) | PausedSettingsError::Refusal(error) => error,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ResumePlan {
    pub(super) revision: u64,
    pub(super) settings: SettingsPatch,
    pub(super) camera_presentation: record_recovery::RecordedCameraPresentation,
    pub(super) camera_only: bool,
    pub(super) ends_screen: bool,
    pub(super) screen_end_cause: ScreenEndCause,
    pub(super) confirmed_window_title: Option<String>,
}

impl ResumePlan {
    pub(super) fn records_settings_cut(&self) -> bool {
        self.camera_only || self.settings != SettingsPatch::default()
    }

    pub(super) fn settings_cut(&self, generation: u64) -> record_recovery::SettingsCut {
        use record_recovery::RecordedScreenChoice;
        let source = self.settings.source.as_ref().map(|source| match source {
            SourceSelection::Display { .. } => RecordedScreenChoice::Display,
            SourceSelection::Portal {
                portal_kind: PortalKind::Display,
            } => RecordedScreenChoice::Display,
            SourceSelection::Portal {
                portal_kind: PortalKind::Window,
            } => RecordedScreenChoice::Window,
            SourceSelection::Window { .. } => RecordedScreenChoice::Window,
            SourceSelection::Region { .. } | SourceSelection::RegionExact { .. } => {
                RecordedScreenChoice::Region
            }
        });
        let layout = self
            .settings
            .camera
            .as_ref()
            .and_then(|camera| camera.layout.as_ref());
        record_recovery::SettingsCut {
            generation,
            // ManifestOwner sets this from its already durable PauseStart.
            recorded_ms: 0,
            screen_source: source,
            screen_end: self.ends_screen.then_some(self.screen_end_cause),
            camera_presentation: (layout.is_some() || self.ends_screen)
                .then_some(self.camera_presentation),
            camera_layout: layout.and_then(selection::CameraLayout::recorded),
            camera_ended: self
                .settings
                .camera
                .as_ref()
                .is_some_and(|camera| !camera.enabled),
            microphone_enabled: self.settings.microphone.as_ref().map(|mic| mic.enabled),
            system_audio_enabled: self.settings.system_audio,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct EndedStreams {
    pub(super) screen: bool,
    pub(super) camera: bool,
}

#[derive(Debug)]
pub(super) struct PausedSettings {
    revision: u64,
    draft: SettingsPatch,
    // At most one plan may be reserved while its native owners prepare or
    // activate. The P2 request barrier matches the actual generation.
    activation: Option<(u64, ResumePlan)>,
    screen_ended: bool,
    pub(super) screen_end_ms: Option<u64>,
    pub(super) screen_end_cause: Option<ScreenEndCause>,
    pub(super) window_title: Option<String>,
    pub(super) screen_source: Option<SourceSelection>,
    camera_ended: bool,
    pub(super) camera_presentation: record_recovery::RecordedCameraPresentation,
    had_camera_at_start: bool,
    pub(super) camera_device: Option<String>,
    pub(super) microphone_enabled: Option<bool>,
    pub(super) active_microphone: Option<record_capture::MicrophoneSource>,
    pub(super) mic_choice: Option<(String, record_capture::MicrophoneSource)>,
    pub(super) system_audio_enabled: Option<bool>,
}

impl PausedSettings {
    pub(super) fn new(had_camera_at_start: bool) -> Self {
        Self {
            revision: 0,
            draft: SettingsPatch::default(),
            activation: None,
            screen_ended: false,
            screen_end_ms: None,
            screen_end_cause: None,
            window_title: None,
            screen_source: None,
            camera_ended: false,
            camera_presentation: record_recovery::RecordedCameraPresentation::Separate,
            had_camera_at_start,
            camera_device: None,
            microphone_enabled: None,
            active_microphone: None,
            mic_choice: None,
            system_audio_enabled: None,
        }
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn audio_selection(
        &self,
        microphone_at_start: bool,
        system_at_start: bool,
    ) -> (bool, bool) {
        (
            self.microphone_enabled.unwrap_or(microphone_at_start),
            self.system_audio_enabled.unwrap_or(system_at_start),
        )
    }

    pub(super) fn resume_window_title(&self, generation: u64) -> Option<&str> {
        if let Some((_, plan)) = self
            .activation
            .as_ref()
            .filter(|(active, plan)| *active == generation && plan.settings.source.is_some())
        {
            plan.confirmed_window_title.as_deref()
        } else {
            self.window_title.as_deref()
        }
    }

    pub(super) fn screen_ended(&self) -> bool {
        self.screen_ended
    }

    pub(super) fn camera_change_allowed(&self) -> bool {
        self.had_camera_at_start && !self.camera_ended
    }

    #[cfg(windows)]
    pub(super) fn camera_only_in_progress(&self) -> bool {
        self.screen_ended
            || self
                .activation
                .as_ref()
                .is_some_and(|(_, plan)| plan.camera_only)
    }

    #[cfg(windows)]
    pub(super) fn retire_failed_camera(&mut self) {
        self.camera_ended = true;
        self.draft.camera = None;
    }

    pub(super) fn stage(
        &mut self,
        phase: SessionPhase,
        expected_revision: Option<u64>,
        patch: SettingsPatch,
    ) -> Result<u64, CutError> {
        self.require_paused(phase, expected_revision)?;
        self.validate_patch(&patch)?;
        if patch == SettingsPatch::default() {
            return Ok(self.revision);
        }

        let revision = self.next_revision()?;
        if patch.source.is_some() {
            self.draft.source = patch.source;
        }
        if patch.camera.is_some() {
            self.draft.camera = patch.camera;
        }
        if let Some(microphone) = patch.microphone {
            if self
                .mic_choice
                .as_ref()
                .is_some_and(|(token, _)| microphone.device.as_ref() != Some(token))
            {
                self.mic_choice = None;
            }
            self.draft.microphone = Some(microphone);
        }
        if patch.system_audio.is_some() {
            self.draft.system_audio = patch.system_audio;
        }
        self.revision = revision;
        Ok(revision)
    }

    /// Take a snapshot before native preflight. Preflight uses the same source
    /// ownership checks as Start and has no authority to open the recording gate.
    pub(super) fn plan(
        &self,
        phase: SessionPhase,
        expected_revision: Option<u64>,
        mode: ResumeMode,
        camera_can_continue: bool,
    ) -> Result<ResumePlan, PausedSettingsError> {
        // A prior cut can advance the revision without leaving settings for this pause.
        let expected_revision = expected_revision
            .or_else(|| (self.draft == SettingsPatch::default()).then_some(self.revision));
        self.require_paused(phase, expected_revision)?;
        let mut settings = self.draft.clone();
        let camera_only = self.screen_ended || mode == ResumeMode::CameraOnly;
        if camera_only {
            if !self.camera_change_allowed()
                || !camera_can_continue
                || settings
                    .camera
                    .as_ref()
                    .is_some_and(|camera| !camera.enabled)
            {
                return Err(PausedSettingsError::Refusal(conflict(
                    CAMERA_CANNOT_CONTINUE,
                    "Choose another screen source, or Stop and save.",
                )));
            }
            settings.source = None;
        }
        let camera_presentation = settings
            .camera
            .as_ref()
            .and_then(|camera| camera.layout.as_ref())
            .map_or(self.camera_presentation, |layout| {
                layout.presentation.into()
            });
        Ok(ResumePlan {
            revision: self.revision,
            settings,
            camera_presentation,
            camera_only,
            ends_screen: !self.screen_ended && camera_only,
            screen_end_cause: ScreenEndCause::ChoseCameraOnly,
            confirmed_window_title: None,
        })
    }

    pub(super) fn check_reservation(
        &self,
        phase: SessionPhase,
        revision: u64,
    ) -> Result<(), CutError> {
        self.require_paused(phase, Some(revision))?;
        self.next_revision().map(|_| ())
    }

    /// Publish once under the same lock as generation issuance, after
    /// rechecking the leased plan's revision and active capture.
    pub(super) fn reserve(
        &mut self,
        phase: SessionPhase,
        generation: u64,
        plan: ResumePlan,
    ) -> Result<(), CutError> {
        self.require_paused(phase, Some(plan.revision))?;
        if generation == 0 {
            return Err(conflict(
                "The recorder could not confirm this Resume attempt.",
                "Read the recording status before trying again.",
            ));
        }
        // Reserve capacity for the next revision before any irreversible
        // native change or successful resumption can happen.
        self.next_revision()?;
        self.activation = Some((generation, plan));
        Ok(())
    }

    pub(super) fn refused(&mut self, generation: u64) -> bool {
        if self
            .activation
            .as_ref()
            .is_some_and(|(active, _)| *active == generation)
        {
            self.activation = None;
            true
        } else {
            false
        }
    }

    /// P2 calls this only after real activation and before replying. A stale
    /// generation or a terminal take cannot commit stream endpoints.
    pub(super) fn committed(
        &mut self,
        phase: SessionPhase,
        generation: u64,
    ) -> Option<EndedStreams> {
        if phase != SessionPhase::Recording
            || self.activation.as_ref().map(|(active, _)| *active) != Some(generation)
        {
            return None;
        }
        let (_, plan) = self.activation.take()?;
        let ended = EndedStreams {
            screen: plan.ends_screen,
            camera: self.camera_change_allowed()
                && plan
                    .settings
                    .camera
                    .as_ref()
                    .is_some_and(|camera| !camera.enabled),
        };
        if let Some(microphone) = plan.settings.microphone {
            self.microphone_enabled = Some(microphone.enabled);
        }
        if plan.settings.system_audio.is_some() {
            self.system_audio_enabled = plan.settings.system_audio;
        }
        if let Some(camera) = plan.settings.camera {
            self.camera_device = camera.device_id.filter(|_| camera.enabled);
        }
        if ended.screen {
            self.screen_end_cause = Some(plan.screen_end_cause);
        }
        if let Some(source) = plan.settings.source {
            self.window_title = plan.confirmed_window_title;
            self.screen_source = match source {
                SourceSelection::Display { .. } | SourceSelection::Window { .. } => Some(source),
                _ => None,
            };
        }
        self.screen_ended |= ended.screen;
        self.camera_ended |= ended.camera;
        self.camera_presentation = plan.camera_presentation;
        self.draft = SettingsPatch::default();
        self.mic_choice = None;
        self.revision += 1;
        Some(ended)
    }

    fn require_paused(
        &self,
        phase: SessionPhase,
        expected_revision: Option<u64>,
    ) -> Result<(), PausedSettingsError> {
        if expected_revision != Some(self.revision) {
            let reason = format!(
                "The settings changed before this request arrived; the current recording settings revision is {}.",
                self.revision
            );
            return Err(PausedSettingsError::Revision(conflict(
                &reason,
                "Read the current recording status, then use its settings revision or Stop and save.",
            )));
        }
        if phase != SessionPhase::Paused || self.activation.is_some() {
            return Err(PausedSettingsError::Refusal(conflict(
                "Recording settings can change only when the take is paused.",
                "Wait for the recorder to confirm the pause before changing the settings.",
            )));
        }
        Ok(())
    }

    fn next_revision(&self) -> Result<u64, CutError> {
        self.revision
            .checked_add(1)
            .filter(|revision| *revision <= 9_007_199_254_740_991)
            .ok_or_else(|| {
                conflict(
                    "This recording cannot accept another settings change.",
                    "Stop and save the recorded part.",
                )
            })
    }

    fn validate_patch(&self, patch: &SettingsPatch) -> Result<(), CutError> {
        if patch.source.is_some() && self.screen_ended {
            return Err(conflict(SCREEN_ENDED, "Stop and save this take first."));
        }
        if let Some(camera) = &patch.camera {
            if !self.camera_change_allowed() {
                return Err(conflict(
                    CAMERA_UNAVAILABLE,
                    "Stop and save this take first.",
                ));
            }
            if self.screen_ended && !camera.enabled {
                return Err(conflict(
                    "The camera is the only picture left in this recording.",
                    "Stop and save the recorded part.",
                ));
            }
            if self.screen_ended
                && camera.layout.as_ref().is_some_and(|layout| {
                    record_recovery::RecordedCameraPresentation::from(layout.presentation)
                        != self.camera_presentation
                })
            {
                return Err(conflict(
                    "The screen has ended. The camera stays in the video or on its own track, as chosen at that cut.",
                    "Keep the current camera presentation, or Stop and save the recorded part.",
                ));
            }
        }
        patch.validate_values()
    }
}

fn conflict(reason: &str, action: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "Cut could not use these paused recording settings.",
        reason,
    )
    .with_suggested_action(action)
}
