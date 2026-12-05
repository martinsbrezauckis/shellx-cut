//! Public region syntax and the non-serializable, exact capture target.
use cut_core::{error_codes, CutError};
use serde::Deserialize;

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub(super) enum RegionRequest {
    Exact(ExactRegionRequest),
    Selection(SelectionRequest),
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ExactRegionRequest {
    pub(super) monitor_id: String,
    pub(super) geometry_id: String,
    pub(super) rect: RegionRect,
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SelectionRequest {
    pub(super) selection_id: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RegionRect {
    pub(super) left: u32,
    pub(super) top: u32,
    pub(super) width: u32,
    pub(super) height: u32,
}

impl RegionRect {
    pub(super) fn validate(&self) -> Result<(), CutError> {
        if self.width < 32
            || self.height < 32
            || [self.left, self.top, self.width, self.height]
                .iter()
                .any(|v| !v.is_multiple_of(2))
            || self.left.checked_add(self.width).is_none()
            || self.top.checked_add(self.height).is_none()
        {
            return Err(invalid_region());
        }
        Ok(())
    }
}

/// Only fresh native geometry or a consumed, revalidated ticket constructs it.
/// There is deliberately no Deserialize, persistence or full-display fallback.
pub(super) struct ValidatedRegionTarget {
    pub(super) monitor_id: String,
    pub(super) crop: record_capture::CaptureRegion,
}

pub(crate) fn invalid_region() -> CutError {
    CutError::new(error_codes::INVALID_ARGS,
        "Choose an even physical-pixel area of at least 32 by 32 wholly inside one display.",
        "the region rectangle or selector is invalid; values are never rounded or clamped")
        .with_suggested_action("Read screen_record.doctor.region_selection, then send one current display and geometry_id with an exact even rectangle, or choose the area again in the desktop app.")
}

pub(super) fn deserialize_region<'de, D>(deserializer: D) -> Result<Option<RegionRequest>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    RegionRequest::deserialize(deserializer).map(Some)
}
