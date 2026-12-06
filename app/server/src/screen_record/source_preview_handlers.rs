//! Public-safe projections for the process-local native source-preview owner.

use base64::Engine as _;
use cut_core::{error_codes, CutError, VerbResult};
use record_capture::source_preview::{
    SourcePreviewFrame, SourcePreviewRequest, SourcePreviewStatus, MAX_SOURCE_PREVIEW_FRAME_BYTES,
};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{region_geometry_source, region_selection, region_start_admission, source_preview};
use crate::dispatch::parse_args;
use crate::state::AppState;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartArgs {
    source: Value,
    #[serde(default)]
    region_selection: bool,
    paused_capture_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegionPreviewSource {
    #[serde(rename = "kind")]
    _kind: RegionPreviewKind,
    region: super::region_target::RegionRequest,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum RegionPreviewKind {
    Region,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct EmptyArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectedLeaseArgs {
    expected_generation: u64,
    expected_lease_nonce: String,
}

pub(crate) fn capability_handler(args: Value) -> Result<VerbResult, CutError> {
    let _: EmptyArgs = parse_args(args)?;
    let mut capability = json!(source_preview::capability());
    let mode = if capability["state"] == "available" {
        region_selection_mode()
    } else {
        "unavailable"
    };
    capability["region_selection"] = json!(mode);
    Ok(VerbResult::ok(capability))
}

fn region_selection_mode() -> &'static str {
    #[cfg(target_os = "linux")]
    return "portal_frame";
    #[cfg(target_os = "macos")]
    if super::macos_region_bridge::picker_configured() {
        return "native_picker";
    }
    #[cfg(windows)]
    if super::windows_region_bridge::picker_configured() {
        return "native_picker";
    }
    #[cfg(not(target_os = "linux"))]
    "unavailable"
}

pub(crate) async fn start_handler(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    let args: StartArgs = parse_args(args)?;
    let native_region = args.source.get("kind").and_then(Value::as_str) == Some("region");
    let _transition = if native_region || args.paused_capture_id.is_some() {
        Some(state.project_transition.lock().await)
    } else {
        None
    };
    if let Some(capture_id) = args.paused_capture_id.as_deref() {
        if !args.region_selection && !native_region {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "You can choose an area for a paused recording only in Region preview.",
                "paused_capture_id is accepted only for a Region preview (`region_selection: true` or a `region` source).",
            )
            .with_suggested_action(
                "Start a Region preview with the active capture ID by passing `region_selection: true` or a `region` source.",
            ));
        }
        let control =
            super::paused_settings_admission::current_project_control(state, capture_id).await?;
        if !control.is_paused_for_settings() {
            return Err(CutError::new(
                error_codes::CONFLICT,
                "This recording is no longer paused.",
                "The selected recording is not paused for settings changes.",
            )
            .with_suggested_action(
                "Pause it again, then choose the area by starting a Region preview with the active capture ID and `region_selection: true` or a `region` source.",
            ));
        }
    }
    let status = if args.region_selection {
        source_preview::start_region_selection(
            SourcePreviewRequest {
                source: parse_args(args.source)?,
                camera_id: None,
            },
            args.paused_capture_id.as_deref(),
        )?
    } else if native_region {
        if cfg!(target_os = "linux") {
            return Err(region_start_admission::live_region_required());
        }
        // The same transition owner protects project binding and Start's
        // atomic ticket consumption from racing this preview admission.
        let source: RegionPreviewSource = parse_args(args.source)?;
        let target = region_start_admission::preview_target_from_request(
            state,
            &source.region,
            region_geometry_source::fresh_displays,
        )
        .await?;
        let deadline = match &source.region {
            super::region_target::RegionRequest::Selection(selection) => Some(
                region_selection::deadline(&selection.selection_id)
                    .map_err(|_| region_start_admission::stale_selection())?,
            ),
            super::region_target::RegionRequest::Exact(_) => None,
        };
        source_preview::start_region(
            SourcePreviewRequest {
                source: record_capture::source_preview::SourcePreviewSource::Monitor {
                    monitor_id: target.monitor_id,
                },
                camera_id: None,
            },
            target.crop,
            source.region,
            deadline,
            args.paused_capture_id.as_deref(),
        )?
    } else {
        let source = parse_args(args.source)?;
        source_preview::start(SourcePreviewRequest {
            source,
            camera_id: None,
        })?
    };
    Ok(action_result("start", status))
}

pub(crate) async fn status_handler(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    let _: EmptyArgs = parse_args(args)?;
    with_current_region(state, || {
        let snapshot = source_preview::snapshot()?;
        Ok(VerbResult::ok(status_value(
            snapshot.status,
            snapshot.unavailable_reason.as_deref(),
            snapshot.lease_nonce.as_deref(),
        )))
    })
    .await
}

pub(crate) async fn frame_handler(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    let _: EmptyArgs = parse_args(args)?;
    with_current_region(state, || {
        let snapshot = source_preview::snapshot()?;
        Ok(VerbResult::ok(json!({
            "status": status_value(snapshot.status.clone(), snapshot.unavailable_reason.as_deref(), snapshot.lease_nonce.as_deref()),
            "frame": frame_value(snapshot.status, snapshot.frame)?,
            "region_selection": snapshot.region_selection,
        })))
    })
    .await
}

pub(crate) fn pause_handler(args: Value) -> Result<VerbResult, CutError> {
    let (generation, nonce) = expected_lease(args)?;
    Ok(action_result(
        "pause",
        source_preview::pause(generation, nonce)?,
    ))
}

pub(crate) async fn resume_handler(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    let (generation, nonce) = expected_lease(args)?;
    with_current_region(state, || {
        Ok(action_result(
            "resume",
            source_preview::resume(generation, nonce)?,
        ))
    })
    .await
}

async fn with_current_region<T>(
    state: &AppState,
    operation: impl FnOnce() -> Result<T, CutError>,
) -> Result<T, CutError> {
    let _transition = state.project_transition.lock().await;
    if let Some(region_request) = source_preview::region_request() {
        if let Err(error) = region_start_admission::preview_target_from_request(
            state,
            &region_request,
            region_geometry_source::fresh_displays,
        )
        .await
        {
            source_preview::invalidate_if_request(&region_request)?;
            return Err(error);
        }
    }
    operation()
}

pub(crate) fn hide_handler(args: Value) -> Result<VerbResult, CutError> {
    let (generation, nonce) = expected_lease(args)?;
    Ok(action_result(
        "hide",
        source_preview::hide(generation, nonce)?,
    ))
}

pub(crate) fn stop_handler(args: Value) -> Result<VerbResult, CutError> {
    let (generation, nonce) = expected_lease(args)?;
    Ok(action_result(
        "stop",
        source_preview::stop(generation, nonce)?,
    ))
}

fn expected_lease(args: Value) -> Result<(u64, String), CutError> {
    let args: ExpectedLeaseArgs = parse_args(args)?;
    if args.expected_generation == 0 {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "expected_generation must be a positive preview generation",
            "the supplied generation is zero",
        ).with_suggested_action("Call screen_record.preview_status and pass its current generation as expected_generation."));
    }
    if args.expected_lease_nonce.len() != 32
        || !args
            .expected_lease_nonce
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "expected_lease_nonce must be the opaque 128-bit preview lease nonce",
            "the supplied preview nonce is not a 32-character lowercase hex value",
        ).with_suggested_action("Pass the exact lease_nonce returned by screen_record.preview_start or screen_record.preview_status."));
    }
    Ok((args.expected_generation, args.expected_lease_nonce))
}

fn action_result(action: &str, result: source_preview::PreviewAction) -> VerbResult {
    VerbResult::ok(
        json!({ "action": action, "status": status_value(result.status, None, result.lease_nonce.as_deref()) }),
    )
}

/// Public projection deliberately omits source identities and all private regions.
fn status_value(
    status: SourcePreviewStatus,
    unavailable_reason: Option<&str>,
    lease_nonce: Option<&str>,
) -> Value {
    let mut value = json!({
        "state": status.state,
        "recursion": status.recursion,
        "has_frame": status.has_frame,
        "generation": status.generation,
    });
    if matches!(
        status.state,
        record_capture::source_preview::SourcePreviewState::Unavailable
            | record_capture::source_preview::SourcePreviewState::PermissionDenied
            | record_capture::source_preview::SourcePreviewState::SourceLost
    ) {
        if let Some(reason) = unavailable_reason {
            value["unavailable_reason"] = Value::String(reason.into());
        }
        use record_capture::source_preview::SourcePreviewState;
        let (cause, action) = if unavailable_reason
            == Some(source_preview::UNRESOLVED_RELEASE_REASON)
        {
            (
                "native_preview_release_unresolved",
                "Restart ShellX Cut (or the Cut server) before previewing or recording.",
            )
        } else {
            match status.state {
                SourcePreviewState::PermissionDenied => ("screen_share_denied", "Grant screen sharing permission, then choose the source again."),
                SourcePreviewState::SourceLost => ("screen_preview_source_lost", "Choose the source again in Record, or call screen_record.preview_start."),
                _ => ("screen_preview_unavailable", "Choose the source again in Record, or call screen_record.preview_start. If it is still unavailable, restart ShellX Cut."),
            }
        };
        value["cause"] = Value::String(cause.into());
        value["suggested_action"] = Value::String(action.into());
    }
    if status.generation.is_some() {
        if let Some(lease_nonce) = lease_nonce {
            value["lease_nonce"] = Value::String(lease_nonce.into());
        }
    }
    value
}

fn frame_value(
    status: SourcePreviewStatus,
    frame: Option<SourcePreviewFrame>,
) -> Result<Value, CutError> {
    let Some(frame) = frame else {
        return Ok(Value::Null);
    };
    let generation = status.generation.ok_or_else(|| {
        CutError::new(
            error_codes::CONFLICT,
            "the preview image is no longer current",
            "the preview owner released or replaced the source before the frame could be returned",
        )
        .with_suggested_action(
            "Call screen_record.preview_status, then request the preview image again.",
        )
    })?;
    let bytes = frame.encoded();
    if bytes.is_empty() || bytes.len() > MAX_SOURCE_PREVIEW_FRAME_BYTES {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "the preview image cannot be displayed",
            "the preview image is empty or exceeds 4 MiB",
        )
        .with_suggested_action(
            "Restart the preview; if this happens again, report this message to support.",
        ));
    }
    if bytes.len() < 2 || &bytes[..2] != b"BM" {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "the preview image cannot be displayed",
            "the preview image is not a valid BMP file",
        )
        .with_suggested_action(
            "Restart the preview; if this happens again, report this message to support.",
        ));
    }
    Ok(json!({
        "mime": "image/bmp",
        "bytes": bytes.len(),
        "generation": generation,
        "captured_at_ms": frame.captured_at_ms(),
        "base64": base64::engine::general_purpose::STANDARD.encode(bytes),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use record_capture::source_preview::{SourcePreviewRecursion, SourcePreviewState};

    fn status(generation: Option<u64>) -> SourcePreviewStatus {
        SourcePreviewStatus {
            state: SourcePreviewState::Ready,
            recursion: SourcePreviewRecursion::None,
            request: None,
            generation,
            has_frame: true,
        }
    }

    fn unavailable_status() -> SourcePreviewStatus {
        SourcePreviewStatus {
            state: SourcePreviewState::Unavailable,
            recursion: SourcePreviewRecursion::None,
            request: None,
            generation: None,
            has_frame: false,
        }
    }

    #[test]
    fn public_status_omits_the_private_source_identity() {
        let mut private_status = status(Some(3));
        private_status.request = Some(SourcePreviewRequest {
            source: record_capture::source_preview::SourcePreviewSource::Monitor {
                monitor_id: "region_cap_private_target_marker".into(),
            },
            camera_id: None,
        });
        let value = status_value(
            private_status,
            None,
            Some("00112233445566778899aabbccddeeff"),
        );
        assert_eq!(value["generation"], 3);
        assert_eq!(value["lease_nonce"], "00112233445566778899aabbccddeeff");
        assert!(value.get("request").is_none());
        assert!(value.get("monitor_id").is_none());
        assert!(!value.to_string().contains("region_cap_"));
    }

    #[test]
    fn frame_projection_is_bounded_bmp_base64_with_its_generation() {
        let frame = SourcePreviewFrame::new(42, vec![b'B', b'M', 1]).unwrap();
        let value = frame_value(status(Some(9)), Some(frame)).unwrap();
        assert_eq!(value["mime"], "image/bmp");
        assert_eq!(value["bytes"], 3);
        assert_eq!(value["generation"], 9);
        assert_eq!(value["captured_at_ms"], 42);
        assert_eq!(value["base64"], "Qk0B");
        assert!(!value.to_string().contains("region_cap_"));
    }

    #[test]
    fn frame_without_a_matching_generation_fails_closed() {
        let frame = SourcePreviewFrame::new(42, vec![1]).unwrap();
        let error = frame_value(status(None), Some(frame)).unwrap_err();
        assert_eq!(error.code, error_codes::CONFLICT);
        assert!(error
            .suggested_action
            .unwrap()
            .contains("screen_record.preview_status"));
    }

    #[test]
    fn non_bmp_mailbox_bytes_cannot_cross_the_public_preview_boundary() {
        let frame = SourcePreviewFrame::new(42, vec![1, 2]).unwrap();
        let error = frame_value(status(Some(9)), Some(frame)).unwrap_err();
        assert_eq!(error.code, error_codes::INVALID_ARGS);
    }

    #[test]
    fn terminal_advice_omits_ready_and_keeps_restart_recovery() {
        let reason = source_preview::UNRESOLVED_RELEASE_REASON;
        let value = status_value(unavailable_status(), Some(reason), None);
        assert_eq!(value["unavailable_reason"], reason);
        assert_eq!(value["cause"], "native_preview_release_unresolved");
        assert!(value["suggested_action"]
            .as_str()
            .unwrap()
            .starts_with("Restart"));
        let ready = status_value(
            status(Some(3)),
            Some(reason),
            Some("00112233445566778899aabbccddeeff"),
        );
        for field in ["unavailable_reason", "cause", "suggested_action"] {
            assert!(ready.get(field).is_none());
        }
        for (state, cause) in [
            (SourcePreviewState::PermissionDenied, "screen_share_denied"),
            (SourcePreviewState::SourceLost, "screen_preview_source_lost"),
            (
                SourcePreviewState::Unavailable,
                "screen_preview_unavailable",
            ),
        ] {
            let mut terminal = unavailable_status();
            terminal.state = state;
            let value = status_value(terminal, Some("The source ended."), None);
            assert_eq!(value["cause"], cause);
            assert!(!value["suggested_action"].as_str().unwrap().is_empty());
        }
    }

    #[test]
    fn lifecycle_nonce_must_match_the_lowercase_schema_contract() {
        let error = expected_lease(json!({
            "expected_generation": 1,
            "expected_lease_nonce": "00112233445566778899AABBCCDDEEFF",
        }))
        .unwrap_err();

        assert_eq!(error.code, error_codes::INVALID_ARGS);
    }
}
