//! Region display facts for public Start and Doctor. Raw native topology stays
//! in record-capture; a process nonce prevents yesterday's Doctor row from
//! surviving a cutd restart even if the same monitor returns.

#[cfg(not(target_os = "linux"))]
use super::record_err;
use cut_core::{error_codes, CutError};
use record_capture::{CaptureRegion, RegionGeometryGuard};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

#[derive(Clone, Debug, Serialize)]
pub(super) struct RegionDisplayGeometry {
    pub(super) monitor_id: String,
    pub(super) geometry_id: String,
    pub(super) pixel_width: u32,
    pub(super) pixel_height: u32,
    pub(super) label: String,
    #[serde(skip)]
    guard: Option<RegionGeometryGuard>,
}

impl RegionDisplayGeometry {
    /// The public boundary admits no rounding, clamping, or backend's smaller
    /// internal 2-pixel crop. Both rectangle arms use this exact constructor.
    pub(super) fn capture_region(
        &self,
        left: u32,
        top: u32,
        width: u32,
        height: u32,
    ) -> Option<CaptureRegion> {
        if width < 32 || height < 32 {
            return None;
        }
        let region = CaptureRegion::new(
            left,
            top,
            width,
            height,
            self.pixel_width,
            self.pixel_height,
        )?;
        Some(match self.guard {
            Some(guard) => region.with_geometry_guard(guard),
            None => region,
        })
    }

    /// Rebind a picker-consumed crop to this current native geometry before
    /// the common Start path passes it to WGC/SCK. R1 can use this after its
    /// existing ticket topology check; the backend repeats the new guard.
    #[allow(dead_code)] // R1 uses this when selection-only picker tickets are connected.
    pub(super) fn bind_existing_crop(&self, crop: CaptureRegion) -> Option<CaptureRegion> {
        let (left, top, width, height, parent_width, parent_height) = crop.native_parts();
        if (parent_width, parent_height) != (self.pixel_width, self.pixel_height) {
            return None;
        }
        self.capture_region(left, top, width, height)
    }

    #[cfg(test)]
    pub(super) fn fake(
        monitor_id: &str,
        geometry_id: &str,
        pixel_width: u32,
        pixel_height: u32,
    ) -> Self {
        Self {
            monitor_id: monitor_id.into(),
            geometry_id: geometry_id.into(),
            pixel_width,
            pixel_height,
            label: "Fake capture owner".into(),
            guard: None,
        }
    }
}

pub(super) fn fresh_displays() -> Result<Vec<RegionDisplayGeometry>, CutError> {
    if !platform_built() {
        return Err(unavailable());
    }
    #[cfg(target_os = "linux")]
    {
        linux_displays()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let nonce = process_nonce()?;
        let sources = record_capture::list_region_display_sources().map_err(record_err)?;
        let displays = sources
            .into_iter()
            .map(|source| {
                let guard = source.guard();
                let geometry_id = geometry_id(
                    nonce,
                    &source.monitor_id,
                    source.geometry_fingerprint(),
                    source.pixel_width,
                    source.pixel_height,
                );
                RegionDisplayGeometry {
                    monitor_id: source.monitor_id,
                    geometry_id,
                    pixel_width: source.pixel_width,
                    pixel_height: source.pixel_height,
                    label: source.label,
                    guard: Some(guard),
                }
            })
            .collect();
        Ok(displays)
    }
}

fn geometry_id(
    nonce: &[u8; 32],
    monitor_id: &str,
    native_fingerprint: [u8; 32],
    pixel_width: u32,
    pixel_height: u32,
) -> String {
    let mut hash = Sha256::new();
    hash.update(b"shellx-cut-region-geometry-id-v1\0");
    hash.update(nonce);
    hash.update(monitor_id.as_bytes());
    hash.update(native_fingerprint);
    hash.update(pixel_width.to_le_bytes());
    hash.update(pixel_height.to_le_bytes());
    format!("region-geometry-v1:{:x}", hash.finalize())
}

#[cfg(test)]
#[path = "region_geometry_source_tests.rs"]
mod tests;

pub(super) fn capability() -> Value {
    if !platform_built() {
        return json!({
            "supported": false,
            "detail": "Recording part of a display is unavailable on this system.",
            "coordinate_unit": "physical_pixels",
            "minimum_width": 32,
            "minimum_height": 32,
            "alignment": 2,
            "displays": [],
        });
    }
    match fresh_displays() {
        Ok(displays) if !displays.is_empty() => json!({
            "supported": true,
            "detail": "Choose an exact even rectangle inside one current display.",
            "coordinate_unit": "physical_pixels",
            "minimum_width": 32,
            "minimum_height": 32,
            "alignment": 2,
            "displays": displays,
        }),
        Ok(_) => json!({
            "supported": false,
            "detail": no_displays_detail(),
            "coordinate_unit": "physical_pixels",
            "minimum_width": 32,
            "minimum_height": 32,
            "alignment": 2,
            "displays": [],
        }),
        Err(error) => json!({
            "supported": false,
            "detail": error.message,
            "coordinate_unit": "physical_pixels",
            "minimum_width": 32,
            "minimum_height": 32,
            "alignment": 2,
            "displays": [],
        }),
    }
}

/// A status read must not enumerate SCK or prompt for screen access. Current
/// geometry rows are obtained by a full Doctor check immediately before Start.
pub(super) fn status_capability() -> Value {
    if !platform_built() {
        return capability();
    }
    json!({
        "supported": false,
        "detail": "Display region geometry has not been checked. Run screen_record.doctor to inspect current displays.",
        "coordinate_unit": "physical_pixels",
        "minimum_width": 32,
        "minimum_height": 32,
        "alignment": 2,
        "displays": [],
    })
}

fn platform_built() -> bool {
    cfg!(any(windows, target_os = "macos", target_os = "linux"))
}

fn unavailable() -> CutError {
    CutError::new(
        error_codes::INVALID_ARGS,
        "Recording part of a display is unavailable on this system.",
        "no current region geometry is available",
    )
    .with_suggested_action("Choose the area again, then inspect the current Doctor region row.")
}

fn process_nonce() -> Result<&'static [u8; 32], CutError> {
    static NONCE: OnceLock<Result<[u8; 32], CutError>> = OnceLock::new();
    NONCE
        .get_or_init(|| {
            let mut nonce = [0; 32];
            getrandom::fill(&mut nonce).map_err(|_| {
                CutError::new(
                    error_codes::INVALID_ARGS,
                    "Cannot inspect display geometry right now.",
                    "secure random generation for this server instance failed",
                )
                .with_suggested_action("Restart ShellX Cut, then call screen_record.doctor again.")
            })?;
            Ok(nonce)
        })
        .as_ref()
        .map_err(Clone::clone)
}

#[cfg(target_os = "linux")]
fn linux_displays() -> Result<Vec<RegionDisplayGeometry>, CutError> {
    let Some(facts) = super::source_preview::current_region_facts()? else {
        return Ok(vec![]);
    };
    let text = |key| facts[key].as_str().ok_or_else(unavailable);
    let monitor_id = text("monitor_id")?.to_owned();
    let pixel_width = facts["pixel_width"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(unavailable)?;
    let pixel_height = facts["pixel_height"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(unavailable)?;
    Ok(vec![RegionDisplayGeometry {
        geometry_id: text("geometry_id")?.to_owned(),
        monitor_id,
        pixel_width,
        pixel_height,
        label: "Shared display".into(),
        guard: None,
    }])
}

fn no_displays_detail() -> &'static str {
    if cfg!(target_os = "linux") {
        "Share a display for Region in Record, then choose the area. A connected agent can call screen_record.preview_start with source:{kind:'portal'} and region_selection:true, then check Doctor again."
    } else {
        "No current display geometry is available. Connect a display and run Doctor again."
    }
}

/// The preview and Doctor publish the same process-bound ID; the portal token
/// stays private and can never be confused with Start's public geometry ID.
#[cfg(target_os = "linux")]
pub(super) fn linux_geometry_id(
    frame: &record_capture::LinuxRegionFrame,
) -> Result<String, CutError> {
    Ok(geometry_id(
        process_nonce()?,
        &frame.monitor_id,
        Sha256::digest(frame.geometry_id.as_bytes()).into(),
        frame.stream_width,
        frame.stream_height,
    ))
}
