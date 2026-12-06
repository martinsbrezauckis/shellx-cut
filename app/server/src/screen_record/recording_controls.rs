//! Pause is part of every take; a disposable rehearsal cannot pause.

use super::monitor_start_admission::Target;
use cut_core::{error_codes, CutError};
use serde_json::{json, Value};

pub(super) const NO_RECORDING_REASON: &str =
    "Pause works while a recording is running. Start one first.";
pub(super) const REHEARSAL_REASON: &str =
    "A rehearsal is only a few seconds long and cannot be paused.";

#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum PauseMode {
    Enabled,
}

#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PauseStart {
    pub(super) mode: PauseMode,
}

pub(super) fn paused_settings_supported() -> bool {
    #[cfg(target_os = "linux")]
    {
        record_capture::linux_paused_selection_supported()
    }
    #[cfg(not(target_os = "linux"))]
    {
        cfg!(any(windows, target_os = "macos"))
    }
}

pub(super) fn capability() -> Value {
    json!({
        "supported": true,
        "settings_supported": paused_settings_supported(),
        "layouts": ["screen", "camera_own_track", "camera_in_picture"],
        "streams": ["screen_video", "microphone_audio", "system_audio", "camera_video", "input_events"],
        "requires": [], "incompatible": [],
        "rehearsal": { "supported": false, "reason": REHEARSAL_REASON },
        "recovery": "Pause spans remove paused time from the recorded streams.",
        "detail": "Pause and resume act on every stream of the recording together. The camera stays switched on while paused, but nothing it sees is kept."
    })
}

pub(super) fn no_recording() -> CutError {
    CutError::new(
        error_codes::NOT_FOUND,
        "There is no active recording.",
        "The requested recording is no longer active.",
    )
    .with_suggested_action("Start a new recording before using Pause.")
}

pub(super) fn idle_status() -> Value {
    json!({"enabled": false, "state": "idle", "reason": NO_RECORDING_REASON, "logical_media_time_ms": 0})
}

pub(super) fn status(capture_id: &str, ending: bool) -> Value {
    let mut status = super::capture_registry::active_capture_control(capture_id)
        .map(|control| control.pause_status_at(std::time::Instant::now()))
        .unwrap_or_else(idle_status);
    if ending {
        status["enabled"] = json!(false);
        status["state"] = json!("unavailable");
        status["reason"] = json!("This recording is ending. Pause and resume are unavailable.");
    }
    status
}

/// The legacy argument is parsed for compatibility, but selects no route and
/// excludes no setting. Normal source/quality admission remains authoritative.
#[allow(clippy::too_many_arguments)]
pub(super) fn admit_public_start(
    requested: Option<PauseStart>,
    _fps: f64,
    _quality_requested: bool,
    _keys: bool,
    _target: &Target,
    _has_window: bool,
    _has_camera: bool,
    _has_scenes: bool,
) -> Result<bool, CutError> {
    if let Some(requested) = requested {
        let PauseMode::Enabled = requested.mode;
    }
    Ok(true)
}
