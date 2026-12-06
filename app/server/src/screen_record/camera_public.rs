//! Passive public camera capability and explicit-start admission.
//!
//! Doctor may enumerate and inspect permission state, but it never opens a
//! device or asks for permission. A selected `camera_id` reaches the native
//! owner only through `screen_record.start`, which is the user's explicit
//! **Use camera** action.

use cut_core::{error_codes, CutError};
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use record_capture::{CameraDevice, CameraReadiness};
use serde_json::{json, Value};

pub(super) const fn supported() -> bool {
    cfg!(any(windows, target_os = "macos", target_os = "linux"))
}

pub(super) fn capability() -> Value {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        match record_capture::private_camera_owner::devices() {
            Ok(devices) => {
                let rows = devices
                    .iter()
                    .map(|device| device_projection(device, readiness(&device.id)))
                    .collect::<Vec<_>>();
                json!({
                    "supported": supported(),
                    "devices": rows,
                    "detail": if devices.is_empty() {
                        "No camera is currently connected."
                    } else if cfg!(target_os = "linux") {
                        "Choose a camera, then start recording. Cut opens and checks the selected device only at Start."
                    } else {
                        "Choose a camera, then start recording. Permission is requested only when needed."
                    },
                })
            }
            Err(_) => json!({
                "supported": supported(),
                "devices": [],
                "detail": "Camera discovery is unavailable. Check camera access and try again.",
            }),
        }
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    json!({
        "supported": supported(),
        "devices": [],
        "detail": "Camera recording is unavailable in this build.",
    })
}

pub(super) fn admit_selected(device_id: &str) -> Result<(), CutError> {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        let device_id = device_id.trim();
        let devices = record_capture::private_camera_owner::devices().map_err(record_error)?;
        let device = devices
            .iter()
            .find(|device| device.id == device_id)
            .ok_or_else(|| {
                CutError::new(
                    error_codes::INVALID_ARGS,
                    "the selected camera is no longer available",
                    "the camera id is absent from the current device list",
                ).with_suggested_action("Refresh the Recorder camera list and pass a listed camera id to screen_record.start.")
            })?;
        match readiness(&device.id) {
            CameraReadiness::Ready { .. } | CameraReadiness::PermissionRequired { .. } => Ok(()),
            state => Err(readiness_error(device, &state)),
        }
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = device_id;
        Err(CutError::new(
            error_codes::UNIMPLEMENTED,
            "camera recording is unavailable on this platform",
            "this build cannot record a camera on this platform",
        ).with_suggested_action("Start screen_record.start without camera, or use a build that supports camera recording on this platform."))
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn readiness(device_id: &str) -> CameraReadiness {
    record_capture::private_camera_owner::readiness(device_id)
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn device_projection(device: &CameraDevice, readiness: CameraReadiness) -> Value {
    let (state, detail) = readiness_parts(&readiness);
    let mut row = json!({
        "id": device.id,
        "label": device.label,
        "state": state,
        "detail": detail,
    });
    let offer_privacy_settings = (cfg!(target_os = "macos")
        && matches!(readiness, CameraReadiness::PermissionRequired { .. }))
        || (cfg!(any(windows, target_os = "macos"))
            && matches!(readiness, CameraReadiness::PermissionDenied { .. }));
    if offer_privacy_settings {
        row["action"] = json!("open_privacy_settings");
    }
    row
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn readiness_error(_device: &CameraDevice, readiness: &CameraReadiness) -> CutError {
    let (cause, action) = match readiness {
        CameraReadiness::PermissionDenied { .. } => (
            "Camera access is off.",
            "Allow Camera access in system privacy settings, then retry.",
        ),
        CameraReadiness::PermissionRequired { .. } => (
            "Camera access is needed before recording.",
            "Allow Camera access in system privacy settings, then retry.",
        ),
        CameraReadiness::Busy { .. } => (
            "The camera is already in use.",
            "Close the other app or recording that is using the camera, then retry.",
        ),
        CameraReadiness::NoFrame { .. } => (
            "The selected camera has not delivered a picture.",
            "Reconnect or reselect the camera, then retry.",
        ),
        CameraReadiness::Missing { .. }
        | CameraReadiness::Enumerated { .. }
        | CameraReadiness::Ready { .. } => (
            "The selected camera could not be found.",
            "Reconnect or reselect the camera, then retry.",
        ),
    };
    CutError::new(
        error_codes::INVALID_ARGS,
        "The selected camera is unavailable.",
        cause,
    )
    .with_suggested_action(action)
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn readiness_parts(readiness: &CameraReadiness) -> (&'static str, &'static str) {
    match readiness {
        CameraReadiness::Missing { .. } => ("missing", "The selected camera is unavailable."),
        CameraReadiness::Enumerated { .. } => ("enumerated", "The selected camera is available."),
        // Linux and Windows defer opening an enumerated device until Start.
        // On macOS this state comes from the native authorization check.
        CameraReadiness::PermissionRequired { .. } => (
            "permission_required",
            if cfg!(target_os = "macos") {
                "Camera access is needed to continue."
            } else {
                "Start recording to open and check this camera."
            },
        ),
        CameraReadiness::PermissionDenied { .. } => {
            ("permission_denied", "Camera access was denied.")
        }
        CameraReadiness::Busy { .. } => ("busy", "The selected camera is in use."),
        CameraReadiness::NoFrame { .. } => (
            "no_frame",
            "The selected camera has not delivered a picture.",
        ),
        CameraReadiness::Ready { .. } => ("ready", "The selected camera is ready."),
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn record_error(error: record_core::RecordError) -> CutError {
    super::record_err(error)
}

#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;

    #[test]
    fn unopened_camera_projects_platform_guidance_and_action() {
        let device = CameraDevice {
            id: "camera-test".into(),
            label: "Test camera".into(),
        };
        let row = device_projection(
            &device,
            CameraReadiness::PermissionRequired {
                device: device.clone(),
                detail: "Native readiness detail".into(),
            },
        );

        assert_eq!(row["state"], "permission_required");
        #[cfg(target_os = "macos")]
        {
            assert_eq!(row["detail"], "Camera access is needed to continue.");
            assert_eq!(row["action"], "open_privacy_settings");
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert_eq!(
                row["detail"],
                "Start recording to open and check this camera."
            );
            assert!(row.get("action").is_none());
        }
    }

    #[test]
    fn camera_readiness_error_carries_measured_cause_and_matching_action() {
        let device = CameraDevice {
            id: "camera-test".into(),
            label: "Test camera".into(),
        };
        let cases = [
            (
                CameraReadiness::PermissionDenied {
                    device: device.clone(),
                    detail: "native permission denied /private/cam".into(),
                },
                "Camera access is off.",
                "privacy settings",
            ),
            (
                CameraReadiness::Busy {
                    detail: "native busy handle".into(),
                },
                "The camera is already in use.",
                "other app",
            ),
            (
                CameraReadiness::Missing {
                    detail: "native missing".into(),
                },
                "The selected camera could not be found.",
                "reconnect",
            ),
            (
                CameraReadiness::NoFrame {
                    device: device.clone(),
                    detail: "native no frame".into(),
                },
                "The selected camera has not delivered a picture.",
                "reconnect",
            ),
        ];
        for (readiness, expected_cause, action_fragment) in cases {
            let err = readiness_error(&device, &readiness);
            assert_eq!(err.message, "The selected camera is unavailable.");
            assert_ne!(err.cause, err.message);
            assert_eq!(err.cause, expected_cause);
            assert!(
                err.suggested_action
                    .as_deref()
                    .is_some_and(|a| a.to_lowercase().contains(action_fragment)),
                "{err:?}"
            );
            assert!(!serde_json::to_string(&err).unwrap().contains("/private/"));
        }
    }
}
