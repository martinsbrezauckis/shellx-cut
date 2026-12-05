//! Browser-safe pending-selection result, distinct from private native geometry.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RegionRect {
    pub(crate) left: u32,
    pub(crate) top: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl RegionRect {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if [self.left, self.top, self.width, self.height]
            .iter()
            .any(|v| !v.is_multiple_of(2))
            || self.width < 32
            || self.height < 32
            || self.left.checked_add(self.width).is_none()
            || self.top.checked_add(self.height).is_none()
        {
            return Err("Enter even pixel values and an area at least 32 by 32 pixels, inside the selected display.".to_string());
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PendingSelection {
    pub(crate) selection_id: String,
    expires_in_ms: u64,
    display_label: String,
    rect: RegionRect,
    pixel_width: u32,
    pixel_height: u32,
}

impl PendingSelection {
    pub(crate) fn parse_after(value: Value, elapsed: std::time::Duration) -> Result<Self, String> {
        let mut pending = Self::parse(value)?;
        let elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        pending.expires_in_ms = pending.expires_in_ms.saturating_sub(elapsed_ms);
        if pending.expires_in_ms == 0 {
            return Err("The selected area expired. Choose the area again.".to_string());
        }
        Ok(pending)
    }

    pub(crate) fn parse(value: Value) -> Result<Self, String> {
        let pending: Self = serde_json::from_value(value).map_err(|_| invalid_response())?;
        pending.rect.validate()?;
        if !valid_selection_id(&pending.selection_id)
            || pending.expires_in_ms == 0
            || pending.expires_in_ms > 90_000
            || pending.display_label.is_empty()
            || pending.display_label.len() > 1024
            || pending
                .rect
                .left
                .checked_add(pending.rect.width)
                .is_none_or(|v| v > pending.pixel_width)
            || pending
                .rect
                .top
                .checked_add(pending.rect.height)
                .is_none_or(|v| v > pending.pixel_height)
        {
            return Err(invalid_response());
        }
        Ok(pending)
    }
}

pub(crate) fn valid_selection_id(value: &str) -> bool {
    value
        .strip_prefix("region_cap_")
        .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn invalid_response() -> String {
    "The selected area could not be confirmed. Choose the area again.".to_string()
}
