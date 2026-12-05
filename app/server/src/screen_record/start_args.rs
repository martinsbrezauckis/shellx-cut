//! Ordinary Start options shared by every capture target.
use super::*;
#[derive(serde::Deserialize)]
pub(super) struct Args {
    pub(super) duration_ms: Option<u64>,
    pub(super) fps: Option<f64>,
    pub(super) quality: Option<record_core::CaptureQualityRequest>,
    #[serde(default)]
    pub(super) audio: bool,
    #[serde(default)]
    pub(super) system_audio: bool,
    pub(super) studio: Option<Value>,
    #[serde(default)]
    pub(super) keys: bool,
    pub(super) monitor: Option<u32>,
    pub(super) monitor_id: Option<String>,
    pub(super) window: Option<String>,
    pub(super) camera_id: Option<String>,
    pub(super) camera_presentation: Option<super::paused_settings::CameraPresentation>,
    pub(super) scenes: Option<record_capture::RecordingSceneConfig>,
    pub(super) pause: Option<recording_controls::PauseStart>,
    #[serde(default, deserialize_with = "super::region_target::deserialize_region")]
    pub(super) region: Option<super::region_target::RegionRequest>,
    pub(super) expected_project_identity: Option<Value>,
}
