use cut_core::{error_codes, CutError};
use serde::{Deserialize, Deserializer};

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::screen_record) struct SettingsPatch {
    #[serde(default, deserialize_with = "supplied")]
    pub(in crate::screen_record) source: Option<SourceSelection>,
    #[serde(default, deserialize_with = "supplied")]
    pub(in crate::screen_record) camera: Option<CameraSelection>,
    #[serde(default, deserialize_with = "supplied")]
    pub(in crate::screen_record) microphone: Option<MicrophoneSelection>,
    #[serde(default, deserialize_with = "supplied")]
    pub(in crate::screen_record) system_audio: Option<bool>,
}

fn supplied<'de, D, T>(value: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(value).map(Some)
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::screen_record) enum SourceSelection {
    Portal {
        portal_kind: PortalKind,
    },
    Display {
        monitor_id: String,
    },
    Window {
        window: String,
    },
    Region {
        selection_id: String,
    },
    RegionExact {
        monitor_id: String,
        geometry_id: String,
        rect: RegionRect,
        preview_generation: Option<u64>,
        preview_lease_nonce: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::screen_record) enum PortalKind {
    Display,
    Window,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::screen_record) struct RegionRect {
    pub(in crate::screen_record) left: u32,
    pub(in crate::screen_record) top: u32,
    pub(in crate::screen_record) width: u32,
    pub(in crate::screen_record) height: u32,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::screen_record) struct CameraSelection {
    pub(in crate::screen_record) enabled: bool,
    pub(in crate::screen_record) device_id: Option<String>,
    pub(in crate::screen_record) layout: Option<CameraLayout>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::screen_record) struct CameraLayout {
    pub(in crate::screen_record) presentation: CameraPresentation,
    pub(in crate::screen_record) x: f64,
    pub(in crate::screen_record) y: f64,
    pub(in crate::screen_record) size: f64,
    pub(in crate::screen_record) shape: CameraShape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::screen_record) enum CameraPresentation {
    Separate,
    Baked,
}

impl From<CameraPresentation> for record_recovery::RecordedCameraPresentation {
    fn from(value: CameraPresentation) -> Self {
        match value {
            CameraPresentation::Separate => Self::Separate,
            CameraPresentation::Baked => Self::Baked,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::screen_record) enum CameraShape {
    Circle,
    RoundedRect,
}

impl CameraLayout {
    pub(super) fn recorded(&self) -> Option<record_recovery::RecordedCameraLayout> {
        use record_recovery::{RecordedCameraLayout, RecordedCameraShape};
        let shape = match self.shape {
            CameraShape::Circle => RecordedCameraShape::Circle,
            CameraShape::RoundedRect => RecordedCameraShape::RoundedRect,
        };
        RecordedCameraLayout::from_normalized(self.x, self.y, self.size, shape)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::screen_record) struct MicrophoneSelection {
    pub(in crate::screen_record) enabled: bool,
    pub(in crate::screen_record) device: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::screen_record) enum ResumeMode {
    #[default]
    Retry,
    CameraOnly,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::screen_record) struct ConfigurePausedArgs {
    pub(in crate::screen_record) capture_id: String,
    // The paused take supplies the current revision when refusing an omitted one.
    pub(in crate::screen_record) settings_revision: Option<u64>,
    pub(in crate::screen_record) settings: SettingsPatch,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::screen_record) struct ResumeArgs {
    pub(in crate::screen_record) capture_id: String,
    pub(in crate::screen_record) settings_revision: Option<u64>,
    #[serde(default)]
    pub(in crate::screen_record) mode: ResumeMode,
}

const MAX_SELECTOR_BYTES: usize = 1_024;

impl SettingsPatch {
    pub(in crate::screen_record) fn validate_values(&self) -> Result<(), CutError> {
        if let Some(source) = &self.source {
            match source {
                SourceSelection::Portal { .. } => {}
                SourceSelection::Display { monitor_id } => validate_selector(monitor_id)?,
                SourceSelection::Window { window } => validate_selector(window)?,
                SourceSelection::Region { selection_id } => validate_selector(selection_id)?,
                SourceSelection::RegionExact {
                    monitor_id,
                    geometry_id,
                    preview_generation,
                    preview_lease_nonce,
                    ..
                } => {
                    validate_selector(monitor_id)?;
                    validate_selector(geometry_id)?;
                    if preview_generation.is_some() != preview_lease_nonce.is_some() {
                        return Err(invalid(
                            "The preview generation and lease must be supplied together.",
                        ));
                    }
                    if preview_generation == &Some(0) {
                        return Err(invalid("The recording area preview generation is invalid."));
                    }
                    if let Some(nonce) = preview_lease_nonce {
                        validate_selector(nonce)?;
                    }
                    // The shared Start admission checks exact bounds and topology.
                }
            }
        }
        if let Some(camera) = &self.camera {
            match (&camera.device_id, &camera.layout, camera.enabled) {
                (Some(device), Some(layout), true) => {
                    validate_selector(device)?;
                    if ![layout.x, layout.y, layout.size]
                        .into_iter()
                        .all(|value| (0.0..=1.0).contains(&value))
                        || layout.size == 0.0
                    {
                        return Err(invalid(
                            "The camera layout is outside the recording picture.",
                        ));
                    }
                }
                (None, None, false) => {}
                _ => {
                    return Err(invalid(
                        "An enabled camera requires both a device and a layout, and a disabled camera cannot keep them.",
                    ))
                }
            }
        }
        if let Some(device) = self
            .microphone
            .as_ref()
            .and_then(|mic| mic.device.as_deref())
        {
            validate_selector(device)?;
        }
        Ok(())
    }
}

fn validate_selector(id: &str) -> Result<(), CutError> {
    if id.is_empty()
        || id.len() > MAX_SELECTOR_BYTES
        || id.trim() != id
        || id.chars().any(char::is_control)
    {
        return Err(invalid("The recording source choice is invalid."));
    }
    Ok(())
}

fn invalid(reason: &str) -> CutError {
    CutError::new(
        error_codes::INVALID_ARGS,
        "Cut could not use the selected recording source.",
        reason,
    )
    .with_suggested_action("Choose a current source in Record, then try again.")
}
