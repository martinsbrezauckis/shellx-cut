//! One exact region target for ordinary Start and authenticated picker tickets.
use super::region_geometry_source::RegionDisplayGeometry;
use super::region_selection::{self, RegionSelectionValue};
use super::region_selection_value::RegionSelectionBinding;
use super::region_target::{invalid_region, RegionRect, RegionRequest, ValidatedRegionTarget};
use crate::state::AppState;
use cut_core::{error_codes, CutError};
use serde_json::Value;

pub(super) fn ensure_platform() -> Result<(), CutError> {
    Ok(())
}

/// A Linux region must come from the consented preview stream.
pub(super) fn live_region_required() -> CutError {
    CutError::new(error_codes::CONFLICT,
        "Share a display before choosing its recording area.",
        "this request does not own the current consented Linux preview stream")
        .with_suggested_action("Call screen_record.preview_start with source:{kind:'portal'} and region_selection:true, grant one display, then use its exact region geometry in normal Start.")
}

/// Caller holds project_transition, the same lock used by Begin and capture
/// reservation. A visible native picker cannot be recorded by any Start route.
pub(super) fn refuse_while_picker_open() -> Result<(), CutError> {
    if super::region_selection::picker_claim::is_open() {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "Finish choosing the area, or press Escape, then Start.",
            "a native area picker is still open on this recording service",
        )
        .with_suggested_action(
            "Confirm the area or press Escape to close the picker, then Start again.",
        ));
    }
    Ok(())
}

pub(super) fn validate_selectors(
    region: Option<&RegionRequest>,
    has_other_source: bool,
) -> Result<(), CutError> {
    if let Some(region) = region {
        if has_other_source {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "Choose either a region, a display, or a window for one recording.",
                "region cannot be combined with monitor, monitor_id or window",
            )
            .with_suggested_action(
                "Remove monitor, monitor_id and window when sending region to screen_record.start.",
            ));
        }
        if let RegionRequest::Exact(request) = region {
            request.rect.validate()?;
            if request.monitor_id.trim().is_empty()
                || request.monitor_id.len() > 1024
                || request.geometry_id.trim().is_empty()
                || request.geometry_id.len() > 128
            {
                return Err(invalid_region());
            }
        }
    }
    Ok(())
}

/// Consuming a ticket is separate from native probing: a project mismatch
/// burns it, while an exact request checks project identity before OS access.
pub(super) enum PreparedRegionRequest {
    Exact(super::region_target::ExactRegionRequest),
    Selection(super::region_selection::ConsumedRegionSelection),
}

pub(super) fn prepare_request(request: RegionRequest) -> Result<PreparedRegionRequest, CutError> {
    match request {
        RegionRequest::Exact(request) => Ok(PreparedRegionRequest::Exact(request)),
        RegionRequest::Selection(request) => {
            let selection = region_selection::consume(&request.selection_id, |_| true)
                .map_err(|_| stale_selection())?;
            // Start has spent this ticket even if a later admission step
            // refuses. Release its live review stream at the same transition,
            // without waiting for another UI poll or the expiry watcher.
            super::source_preview::invalidate_if_request(&RegionRequest::Selection(request))?;
            Ok(PreparedRegionRequest::Selection(selection))
        }
    }
}

/// Caller holds project_transition through this check, fallback creation and
/// capture reservation. Ticket removal precedes every fallible native probe.
pub(super) async fn admit_prepared_with_native(
    state: &AppState,
    request: PreparedRegionRequest,
    get_displays: impl FnOnce() -> Result<Vec<RegionDisplayGeometry>, CutError>,
    native_current: impl FnOnce(&RegionSelectionValue, record_capture::CaptureRegion) -> bool,
) -> Result<ValidatedRegionTarget, CutError> {
    match request {
        PreparedRegionRequest::Exact(request) => from_exact(
            &request.monitor_id,
            &request.geometry_id,
            request.rect,
            &get_displays()?,
        ),
        PreparedRegionRequest::Selection(selection) => {
            let binding = selection.0.public_binding().ok_or_else(stale_selection)?;
            if binding.project_context != project_context(state).await?
                || binding.project_generation != state.frame_generation()
            {
                return Err(stale_selection());
            }
            let (left, top, width, height, _, _) = selection.crop().native_parts();
            let target = from_exact(
                selection.monitor_identity().as_str(),
                &binding.geometry_id,
                RegionRect {
                    left,
                    top,
                    width,
                    height,
                },
                &get_displays()?,
            )?;
            if !native_current(&selection.0, target.crop) {
                return Err(stale_selection());
            }
            Ok(target)
        }
    }
}

/// Preview borrows the same one-use picker ticket without spending its Start
/// right. Every read/reopen repeats this check, so a consumed or expired
/// selection cannot continue publishing pixels from an old preview owner.
pub(super) async fn preview_target(
    state: &AppState,
    selection_id: &str,
    get_displays: impl FnOnce() -> Result<Vec<RegionDisplayGeometry>, CutError>,
) -> Result<ValidatedRegionTarget, CutError> {
    preview_target_with_native(
        state,
        selection_id,
        get_displays,
        native_selection_is_current,
    )
    .await
}

pub(super) async fn preview_target_with_native(
    state: &AppState,
    selection_id: &str,
    get_displays: impl FnOnce() -> Result<Vec<RegionDisplayGeometry>, CutError>,
    native_current: impl FnOnce(&RegionSelectionValue, record_capture::CaptureRegion) -> bool,
) -> Result<ValidatedRegionTarget, CutError> {
    ensure_platform()?;
    let selection = region_selection::peek(selection_id).map_err(|_| stale_selection())?;
    let binding = selection.public_binding().ok_or_else(stale_selection)?;
    if binding.project_context != project_context(state).await?
        || binding.project_generation != state.frame_generation()
    {
        return Err(stale_selection());
    }
    let (left, top, width, height, _, _) = selection.crop().native_parts();
    let target = from_exact(
        selection.monitor_identity().as_str(),
        &binding.geometry_id,
        RegionRect {
            left,
            top,
            width,
            height,
        },
        &get_displays()?,
    )?;
    if !native_current(&selection, target.crop) {
        return Err(stale_selection());
    }
    Ok(target)
}

pub(super) async fn preview_target_from_request(
    state: &AppState,
    request: &RegionRequest,
    get_displays: impl FnOnce() -> Result<Vec<RegionDisplayGeometry>, CutError>,
) -> Result<ValidatedRegionTarget, CutError> {
    ensure_platform()?;
    validate_selectors(Some(request), false)?;
    match request {
        RegionRequest::Exact(exact) => from_exact(
            &exact.monitor_id,
            &exact.geometry_id,
            exact.rect,
            &get_displays()?,
        ),
        RegionRequest::Selection(selection) => {
            preview_target(state, &selection.selection_id, get_displays).await
        }
    }
}

#[cfg(test)]
pub(super) async fn admit(
    state: &AppState,
    request: RegionRequest,
    get_displays: impl FnOnce() -> Result<Vec<RegionDisplayGeometry>, CutError>,
) -> Result<ValidatedRegionTarget, CutError> {
    admit_prepared_with_native(state, prepare_request(request)?, get_displays, |_, _| true).await
}

fn from_exact(
    monitor_id: &str,
    geometry_id: &str,
    rect: RegionRect,
    displays: &[RegionDisplayGeometry],
) -> Result<ValidatedRegionTarget, CutError> {
    rect.validate()?;
    let display = displays
        .iter()
        .find(|display| display.monitor_id == monitor_id && display.geometry_id == geometry_id)
        .ok_or_else(stale_selection)?;
    let crop = display
        .capture_region(rect.left, rect.top, rect.width, rect.height)
        .ok_or_else(invalid_region)?;
    Ok(ValidatedRegionTarget {
        monitor_id: monitor_id.to_owned(),
        crop,
    })
}

/// R1 calls under project_transition before publishing a selection-only ticket.
/// expected_geometry_id MUST be retained unchanged from before the picker was
/// exposed. Reading a replacement ID after picking would authorize stale bounds.
/// It binds no-project explicitly and retains no raw path or native identifier.
/// A fake geometry owner can exercise the same ticket admission without
/// opening a real display or starting a recorder in unit tests.
pub(super) async fn bind_selection_with(
    state: &AppState,
    selection: RegionSelectionValue,
    expected_geometry_id: &str,
    displays: Vec<RegionDisplayGeometry>,
    native_current: impl FnOnce(&RegionSelectionValue, record_capture::CaptureRegion) -> bool,
) -> Result<RegionSelectionValue, CutError> {
    let display = displays
        .iter()
        .find(|display| display.monitor_id == selection.monitor_identity().as_str())
        .ok_or_else(stale_selection)?;
    let (left, top, width, height, parent_width, parent_height) = selection.crop().native_parts();
    if display.geometry_id != expected_geometry_id
        || (parent_width, parent_height) != (display.pixel_width, display.pixel_height)
    {
        return Err(stale_selection());
    }
    let crop = display
        .capture_region(left, top, width, height)
        .ok_or_else(invalid_region)?;
    if !native_current(&selection, crop) {
        return Err(stale_selection());
    }
    from_exact(
        &display.monitor_id,
        &display.geometry_id,
        RegionRect {
            left,
            top,
            width,
            height,
        },
        &displays,
    )?;
    Ok(selection.with_public_binding(RegionSelectionBinding {
        project_context: project_context(state).await?,
        project_generation: state.frame_generation(),
        geometry_id: display.geometry_id.clone(),
    }))
}

pub(super) fn native_selection_is_current(
    selection: &RegionSelectionValue,
    crop: record_capture::CaptureRegion,
) -> bool {
    #[cfg(windows)]
    {
        let Some(topology) = selection.windows_topology() else {
            return false;
        };
        record_capture::private_windows_region_selection_is_current(
            topology.source_gdi(),
            topology.target_path(),
            topology.fingerprint().bytes(),
            selection.monitor_identity().as_str(),
            crop,
        )
    }
    #[cfg(target_os = "macos")]
    {
        record_capture::private_macos_region_selection_is_current(
            selection.monitor_identity().as_str(),
            crop,
        )
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (selection, crop);
        false
    }
}

pub(super) async fn project_context(state: &AppState) -> Result<Value, CutError> {
    state
        .project
        .read()
        .await
        .as_ref()
        .map(crate::dispatch::path_free_project_identity)
        .transpose()
        .map(|value| value.unwrap_or(Value::Null))
}

pub(super) fn stale_selection() -> CutError {
    CutError::new(error_codes::CONFLICT,
        "The selected area is no longer valid. Choose the area again.",
        "the one-use selection expired, was consumed, changed project, or no longer matches this server and display geometry")
        .with_suggested_action("Choose the area again in the desktop app, or read screen_record.doctor and send a fresh exact region request.")
}
