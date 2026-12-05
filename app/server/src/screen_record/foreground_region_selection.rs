//! Selection-only owner for the authenticated desktop picker bridge.
//! The browser never supplies a native display target to these functions.

use super::region_geometry_source::{fresh_displays, RegionDisplayGeometry};
use super::region_selection::picker_claim::{self, PickerClaimError};
use super::region_selection::{
    self, NativeRegionCrop, RegionSelectionConsumeError, RegionSelectionValue,
};
use super::region_start_admission::{bind_selection_with, project_context};
use super::region_target::{invalid_region, RegionRect, RegionRequest, SelectionRequest};
use crate::state::AppState;
use cut_core::{error_codes, CutError, VerbResult};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const SELECTION_LIFETIME_MS: u64 = 90_000;

/// A pre-picker snapshot sent only over the authenticated shell-child bridge.
/// It is returned unchanged after the native picker closes. No second registry
/// or browser-visible native identity is created.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BeginContext {
    pub(super) picker_claim: String,
    pub(super) picker_generation: u64,
    project_context: Value,
    project_generation: u64,
    displays: Vec<BeginDisplay>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct BeginDisplay {
    monitor_id: String,
    geometry_id: String,
    pixel_width: u32,
    pixel_height: u32,
    label: String,
}

pub(super) async fn begin(
    state: &AppState,
    previous_selection_id: Option<&str>,
    picker_claim: String,
    picker_generation: u64,
) -> Result<VerbResult, CutError> {
    begin_with(
        state,
        previous_selection_id,
        picker_claim,
        picker_generation,
        fresh_displays,
    )
    .await
}

async fn begin_with(
    state: &AppState,
    previous_selection_id: Option<&str>,
    picker_claim: String,
    picker_generation: u64,
    get_displays: impl FnOnce() -> Result<Vec<RegionDisplayGeometry>, CutError>,
) -> Result<VerbResult, CutError> {
    let _transition = state.project_transition.lock().await;
    refuse_active_capture()?;
    if picker_claim::is_open() {
        return Err(picker_busy());
    }
    if let Some(previous) = previous_selection_id {
        // A replaced selection is retired before the next picker is shown.
        // An expired or already used old handle cannot block a fresh choice.
        let _ = region_selection::consume(previous, |_| true);
        invalidate_preview(previous)?;
    }
    let project_context = project_context(state).await?;
    let project_generation = state.frame_generation();
    let displays = get_displays()?
        .into_iter()
        .map(|display| BeginDisplay {
            monitor_id: display.monitor_id,
            geometry_id: display.geometry_id,
            pixel_width: display.pixel_width,
            pixel_height: display.pixel_height,
            label: display.label,
        })
        .collect::<Vec<_>>();
    if displays.is_empty() {
        return Err(selection_invalidated());
    }
    picker_claim::open(&picker_claim, picker_generation).map_err(|error| match error {
        PickerClaimError::Busy => picker_busy(),
        PickerClaimError::Invalid | PickerClaimError::Stale => selection_invalidated(),
    })?;
    Ok(VerbResult::ok(json!({
        "context": BeginContext { picker_claim, picker_generation, project_context, project_generation, displays }
    })))
}

pub(super) async fn select(
    state: &AppState,
    context: BeginContext,
    value: RegionSelectionValue,
) -> Result<VerbResult, CutError> {
    select_with(state, context, value, fresh_displays, native_current).await
}

async fn select_with(
    state: &AppState,
    context: BeginContext,
    value: RegionSelectionValue,
    get_displays: impl FnOnce() -> Result<Vec<RegionDisplayGeometry>, CutError>,
    native_current: impl FnOnce(&RegionSelectionValue, record_capture::CaptureRegion) -> bool,
) -> Result<VerbResult, CutError> {
    let _transition = state.project_transition.lock().await;
    if !picker_claim::close(&context.picker_claim, context.picker_generation) {
        return Err(selection_invalidated());
    }
    refuse_active_capture()?;
    if project_context(state).await? != context.project_context
        || state.frame_generation() != context.project_generation
    {
        return Err(selection_invalidated());
    }
    let display = context
        .displays
        .iter()
        .find(|display| display.monitor_id == value.monitor_identity().as_str())
        .ok_or_else(selection_invalidated)?;
    let selected = bind_selection_with(
        state,
        value,
        &display.geometry_id,
        get_displays()?,
        native_current,
    )
    .await?;
    let rect = selected.crop().native_parts();
    let ticket = region_selection::issue(selected).map_err(|_| selection_invalidated())?;
    Ok(selection_reply(
        ticket.as_str(),
        &display.label,
        rect,
        display.pixel_width,
        display.pixel_height,
    ))
}

pub(super) async fn abort(
    state: &AppState,
    picker_claim: &str,
    picker_generation: u64,
) -> Result<VerbResult, CutError> {
    let _transition = state.project_transition.lock().await;
    picker_claim::abort(picker_claim, picker_generation).map_err(|_| selection_invalidated())?;
    Ok(VerbResult::ok(json!({"aborted": true})))
}

pub(super) async fn cancel(state: &AppState, selection_id: &str) -> Result<VerbResult, CutError> {
    let _transition = state.project_transition.lock().await;
    match region_selection::consume(selection_id, |_| true) {
        Ok(_)
        | Err(RegionSelectionConsumeError::ExpiredSelection)
        | Err(RegionSelectionConsumeError::ConsumedSelection)
        | Err(RegionSelectionConsumeError::SelectionNotFound) => {}
        Err(_) => return Err(selection_invalidated()),
    }
    invalidate_preview(selection_id)?;
    Ok(VerbResult::ok(json!({"cancelled": true})))
}

fn invalidate_preview(selection_id: &str) -> Result<(), CutError> {
    super::source_preview::invalidate_if_request(&RegionRequest::Selection(SelectionRequest {
        selection_id: selection_id.to_owned(),
    }))
}

/// Browser numeric edits carry only an existing ticket and a bounded crop.
/// The native target and topology are retained privately from that ticket.
pub(super) async fn adjust(
    state: &AppState,
    selection_id: &str,
    rect: RegionRect,
) -> Result<VerbResult, CutError> {
    adjust_with(state, selection_id, rect, fresh_displays, native_current).await
}

async fn adjust_with(
    state: &AppState,
    selection_id: &str,
    rect: RegionRect,
    get_displays: impl FnOnce() -> Result<Vec<RegionDisplayGeometry>, CutError>,
    native_current: impl FnOnce(&RegionSelectionValue, record_capture::CaptureRegion) -> bool,
) -> Result<VerbResult, CutError> {
    let _transition = state.project_transition.lock().await;
    refuse_active_capture()?;
    rect.validate()?;
    let old = region_selection::peek(selection_id).map_err(|_| selection_invalidated())?;
    let (_, _, _, _, parent_width, parent_height) = old.crop().native_parts();
    let crop = NativeRegionCrop::new(
        rect.left,
        rect.top,
        rect.width,
        rect.height,
        parent_width,
        parent_height,
    )
    .ok_or_else(invalid_region)?;
    // A valid edit replaces the old right once. Invalid numeric fields leave
    // it available so the person can correct the value in place.
    let consumed =
        region_selection::consume(selection_id, |_| true).map_err(|_| selection_invalidated())?;
    invalidate_preview(selection_id)?;
    let old = consumed.0;
    let binding = old.public_binding().ok_or_else(selection_invalidated)?;
    if binding.project_context != project_context(state).await?
        || binding.project_generation != state.frame_generation()
    {
        return Err(selection_invalidated());
    }
    let geometry_id = binding.geometry_id.clone();
    let monitor_id = old.monitor_identity().as_str().to_owned();
    let displays = get_displays()?;
    let display = displays
        .iter()
        .find(|display| display.monitor_id == monitor_id && display.geometry_id == geometry_id)
        .cloned()
        .ok_or_else(selection_invalidated)?;
    let selected = bind_selection_with(
        state,
        old.with_crop(crop),
        &geometry_id,
        displays,
        native_current,
    )
    .await?;
    let ticket = region_selection::issue(selected).map_err(|_| selection_invalidated())?;
    Ok(selection_reply(
        ticket.as_str(),
        &display.label,
        crop.native_parts(),
        display.pixel_width,
        display.pixel_height,
    ))
}

fn native_current(selection: &RegionSelectionValue, crop: record_capture::CaptureRegion) -> bool {
    super::region_start_admission::native_selection_is_current(selection, crop)
}

fn selection_reply(
    selection_id: &str,
    display_label: &str,
    (left, top, width, height, _, _): (u32, u32, u32, u32, u32, u32),
    pixel_width: u32,
    pixel_height: u32,
) -> VerbResult {
    VerbResult::ok(json!({
        "selection_id": selection_id,
        "expires_in_ms": SELECTION_LIFETIME_MS,
        "display_label": display_label,
        "rect": {"left": left, "top": top, "width": width, "height": height},
        "pixel_width": pixel_width,
        "pixel_height": pixel_height,
    }))
}

fn selection_invalidated() -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "The selected area is no longer valid. Choose the area again.",
        "the project, selection, or display geometry changed before the area could be used",
    )
    .with_suggested_action("Choose the area again in the foreground desktop app.")
}

fn picker_busy() -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "Finish choosing the current area, or press Escape, then try again.",
        "another native area picker owns this recording service",
    )
    .with_suggested_action("Confirm or cancel the current area picker, then try again.")
}

fn refuse_active_capture() -> Result<(), CutError> {
    if super::capture_registry::has_active_capture() {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "Stop the recording before choosing or changing an area.",
            "an active recording owns the capture source",
        )
        .with_suggested_action("Stop and save the current recording, then choose the area."));
    }
    Ok(())
}
