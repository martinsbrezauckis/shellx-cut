use crate::contract::ManifestError;
use crate::journal::Entry;
use crate::manifest::ManifestOwner;
use crate::pause::{PauseSpans, MAX_PAUSE_SPANS};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordedScreenChoice {
    Display,
    Window,
    Region,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenEndCause {
    WindowClosed,
    DisplayUnavailable,
    ScreenRestartUnavailable,
    ChoseCameraOnly,
}

impl ScreenEndCause {
    pub fn detail(self) -> &'static str {
        match self {
            Self::WindowClosed => "the selected window closed",
            Self::DisplayUnavailable => "the selected display became unavailable",
            Self::ScreenRestartUnavailable => "the selected screen source could not restart",
            Self::ChoseCameraOnly => "continued with camera only",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordedCameraPresentation {
    Separate,
    Baked,
}

const LAYOUT_UNITS: u32 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordedCameraShape {
    Circle,
    RoundedRect,
}

/// The exact admitted picture layout, in millionths of the corresponding axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordedCameraLayout {
    x: u32,
    y: u32,
    size: u32,
    shape: RecordedCameraShape,
}

impl RecordedCameraLayout {
    pub fn from_normalized(x: f64, y: f64, size: f64, shape: RecordedCameraShape) -> Option<Self> {
        if [x, y, size]
            .into_iter()
            .any(|value| !(0.0..=1.0).contains(&value))
            || size == 0.0
        {
            return None;
        }
        let quantize = |value: f64| (value * f64::from(LAYOUT_UNITS)).round() as u32;
        Some(Self {
            x: quantize(x),
            y: quantize(y),
            size: quantize(size).max(1),
            shape,
        })
    }

    pub fn normalized(self) -> (f64, f64, f64, RecordedCameraShape) {
        let fraction = |value| f64::from(value) / f64::from(LAYOUT_UNITS);
        (
            fraction(self.x),
            fraction(self.y),
            fraction(self.size),
            self.shape,
        )
    }

    fn valid(self) -> bool {
        self.x <= LAYOUT_UNITS && self.y <= LAYOUT_UNITS && (1..=LAYOUT_UNITS).contains(&self.size)
    }
}

/// Path-free compact facts from an accepted settings change in one capture.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsCut {
    pub generation: u64,
    pub recorded_ms: u64,
    pub screen_source: Option<RecordedScreenChoice>,
    pub screen_end: Option<ScreenEndCause>,
    pub camera_presentation: Option<RecordedCameraPresentation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_layout: Option<RecordedCameraLayout>,
    pub camera_ended: bool,
    pub microphone_enabled: Option<bool>,
    pub system_audio_enabled: Option<bool>,
}

impl SettingsCut {
    fn validate(&self, cuts: &[Self], pauses: &PauseSpans) -> Result<(), ManifestError> {
        let span = pauses
            .spans()
            .last()
            .ok_or_else(|| ManifestError::Invalid("settings cut has no sealed pause".into()))?;
        if self.generation == 0
            || self.recorded_ms != pauses.compact(span.start_ms)
            || cuts.len() >= MAX_PAUSE_SPANS
            || cuts.last().is_some_and(|last| {
                self.generation <= last.generation || self.recorded_ms < last.recorded_ms
            })
            || (self.screen_source.is_some() && self.screen_end.is_some())
            || ((self.screen_source.is_some() || self.screen_end.is_some())
                && cuts.iter().any(|cut| cut.screen_end.is_some()))
            || ((self.camera_presentation.is_some() || self.camera_ended)
                && cuts.iter().any(|cut| cut.camera_ended))
            || (self.camera_presentation.is_some() && self.camera_ended)
            || self
                .camera_layout
                .is_some_and(|layout| !layout.valid() || self.camera_presentation.is_none())
        {
            return Err(ManifestError::Invalid(
                "settings cut conflicts with the confirmed pause or an ended recording stream"
                    .into(),
            ));
        }
        Ok(())
    }
}

pub(crate) fn prepare_pause_end(
    pauses: &PauseSpans,
    cuts: &[SettingsCut],
    at_ms: u64,
    cut: Option<&SettingsCut>,
) -> Result<PauseSpans, ManifestError> {
    let mut next = pauses.clone();
    next.close_open(at_ms)?;
    if let Some(cut) = cut {
        cut.validate(cuts, &next)?;
    }
    Ok(next)
}

pub(crate) fn valid_camera_resume(
    cuts: &[SettingsCut],
    current: Option<&SettingsCut>,
    generation: u64,
) -> bool {
    current.is_some_and(|cut| cut.generation == generation)
        && cuts
            .iter()
            .chain(current)
            .any(|cut| cut.screen_end.is_some())
        && !cuts.iter().chain(current).any(|cut| cut.camera_ended)
}

impl ManifestOwner {
    /// Close a confirmed pause with optional admitted settings facts in the
    /// same journal entry. Callers must have actual native activation evidence.
    pub fn pause_end_with_settings(
        &mut self,
        at_ms: u64,
        settings_cut: Option<SettingsCut>,
    ) -> Result<(), ManifestError> {
        self.commit_pause_end(at_ms, settings_cut, None)
    }

    /// The new camera writer is private until this exact generation owns
    /// the durable cut. The retired screen has no new checkpoint to open.
    pub fn resume_camera_segment(
        &mut self,
        at_ms: u64,
        generation: u64,
        settings_cut: Option<SettingsCut>,
    ) -> Result<(), ManifestError> {
        if !valid_camera_resume(
            &self.manifest.settings_cuts,
            settings_cut.as_ref(),
            generation,
        ) {
            return Err(ManifestError::Invalid(
                "invalid camera-only reservation".into(),
            ));
        }
        self.commit_pause_end(at_ms, settings_cut, Some(generation))
    }

    fn commit_pause_end(
        &mut self,
        at_ms: u64,
        mut settings_cut: Option<SettingsCut>,
        resumed_camera_generation: Option<u64>,
    ) -> Result<(), ManifestError> {
        self.ensure_writable()?;
        if self.manifest.receipt.is_some() {
            return Err(ManifestError::Invalid("capture already completed".into()));
        }
        let next = self.prepare_settings_cut(at_ms, &mut settings_cut)?;
        self.append(&Entry::PauseEnd {
            at_ms,
            resumed_sequence: None,
            resumed_camera_generation,
            settings_cut: settings_cut.clone(),
        })?;
        self.manifest.pauses = next;
        self.manifest.settings_cuts.extend(settings_cut);
        Ok(())
    }

    pub(crate) fn prepare_settings_cut(
        &self,
        at_ms: u64,
        settings_cut: &mut Option<SettingsCut>,
    ) -> Result<PauseSpans, ManifestError> {
        if let Some(cut) = settings_cut {
            let at =
                self.manifest.pauses.open_start_ms().ok_or_else(|| {
                    ManifestError::Invalid("settings cut has no open pause".into())
                })?;
            cut.recorded_ms = self.manifest.pauses.compact(at);
        }
        prepare_pause_end(
            &self.manifest.pauses,
            &self.manifest.settings_cuts,
            at_ms,
            settings_cut.as_ref(),
        )
    }
}
