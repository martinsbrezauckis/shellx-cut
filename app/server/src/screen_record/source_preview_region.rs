//! Region selection borrows the ordinary preview owner and its capture gate.

use super::*;
#[cfg(target_os = "linux")]
use serde_json::json;
use serde_json::Value;

pub(crate) fn start_region_selection(
    request: SourcePreviewRequest,
    paused_capture_id: Option<&str>,
) -> Result<PreviewAction, CutError> {
    if !cfg!(target_os = "linux") || !matches!(&request.source, SourcePreviewSource::Portal) {
        return Err(CutError::new(error_codes::INVALID_ARGS,
            "Choose the shared display in the Linux sharing dialog.",
            "region_selection requires the Linux Portal source")
            .with_suggested_action("On Linux send source:{kind:'portal'} and region_selection:true to screen_record.preview_start."));
    }
    let _gate = capture_registry::preview_capture_gate();
    with_owner(|owner| {
        owner.ensure_teardown_recovered()?;
        owner.lease.ensure_minted()?;
        owner.ensure_capture_scope(paused_capture_id)?;
        let commands = owner.lifecycle.start(request).map_err(record_err)?;
        owner.region_selection = true;
        owner.paused_capture_id = paused_capture_id.map(str::to_owned);
        owner.terminal_reason = None;
        owner.region = None;
        owner.region_request = None;
        owner.region_deadline = None;
        if let Err(error) = owner.apply(commands) {
            owner.paused_capture_id = None;
            return Err(error);
        }
        if let Err(error) = owner.ensure_capture_scope(paused_capture_id) {
            owner.release_for_recording()?;
            return Err(error);
        }
        Ok(owner.action())
    })
}

pub(super) fn start_native(
    request: SourcePreviewRequest,
    generation: u64,
    crop: Option<CaptureRegion>,
    region_selection: bool,
) -> record_core::Result<NativeSourcePreviewSession> {
    #[cfg(target_os = "linux")]
    if region_selection {
        return record_capture::source_preview_native::start_linux_region_preview(generation);
    }
    let _ = region_selection;
    record_capture::source_preview_native::start(request, generation, crop)
}

/// Must be read while the ordinary preview owner is locked, so the frame,
/// geometry, and generation cannot come from separate source replacements.
pub(super) fn frame_facts(owner: &PreviewOwner) -> Result<Option<Value>, CutError> {
    #[cfg(target_os = "linux")]
    if owner.region_selection {
        if let Some(native) = &owner.native {
            let Some(frame) = native.region_frame().map_err(record_err)? else {
                return Ok(None);
            };
            let geometry_id = super::super::region_geometry_source::linux_geometry_id(&frame)?;
            return Ok(Some(json!({
                "monitor_id": frame.monitor_id, "geometry_id": geometry_id,
                "pixel_width": frame.stream_width, "pixel_height": frame.stream_height,
                "preview_width": frame.preview_width, "preview_height": frame.preview_height,
                "generation": native.generation,
            })));
        }
    }
    let _ = owner;
    Ok(None)
}

#[cfg(target_os = "linux")]
pub(crate) fn current_region_facts() -> Result<Option<Value>, CutError> {
    with_owner(|owner| {
        owner.poll()?;
        frame_facts(owner)
    })
}

/// Called inside reserve_capture_after_preview_release's exclusive gate,
/// after reservation and before dropping the ordinary source-preview owner.
#[cfg(target_os = "linux")]
pub(crate) fn take_region_grant(
    monitor_id: Option<&str>,
    crop: CaptureRegion,
) -> Result<record_capture::LinuxRegionCaptureGrant, CutError> {
    with_owner(|owner| {
        let native = owner.native.as_mut().ok_or_else(missing_selection)?;
        let frame = native
            .region_frame()
            .map_err(record_err)?
            .ok_or_else(missing_selection)?;
        if monitor_id != Some(frame.monitor_id.as_str()) {
            return Err(missing_selection());
        }
        native
            .take_region(&frame.monitor_id, &frame.geometry_id, crop)
            .map_err(record_err)
    })
}

/// Move the exact consented Portal stream into a paused Resume plan.
/// The request is tied to both the paused take and the reviewed preview lease.
#[cfg(target_os = "linux")]
pub(crate) fn take_paused_region_grant(
    capture_id: &str,
    expected_generation: u64,
    expected_lease_nonce: &str,
    monitor_id: &str,
    geometry_id: &str,
    crop: CaptureRegion,
) -> Result<record_capture::LinuxRegionCaptureGrant, CutError> {
    with_owner(|owner| {
        if owner.paused_capture_id.as_deref() != Some(capture_id) || !owner.region_selection {
            return Err(missing_selection());
        }
        owner.ensure_capture_scope(Some(capture_id))?;
        owner.ensure_lease(expected_generation, expected_lease_nonce)?;
        owner.poll()?;
        let native = owner.native.as_mut().ok_or_else(missing_selection)?;
        let frame = native
            .region_frame()
            .map_err(record_err)?
            .ok_or_else(missing_selection)?;
        let current_geometry = super::super::region_geometry_source::linux_geometry_id(&frame)?;
        if frame.monitor_id != monitor_id || current_geometry != geometry_id {
            return Err(missing_selection());
        }
        let grant = native
            .take_region(monitor_id, &frame.geometry_id, crop)
            .map_err(record_err)?;
        owner.release_for_recording()?;
        Ok(grant)
    })
}

#[cfg(target_os = "linux")]
fn missing_selection() -> CutError {
    CutError::new(error_codes::CONFLICT, "Share a display before starting this recording area.",
        "no current region preview owns the requested portal stream")
        .with_suggested_action("Call screen_record.preview_start with source:{kind:'portal'}, region_selection:true; grant the display, then use its current Doctor region row.")
}
