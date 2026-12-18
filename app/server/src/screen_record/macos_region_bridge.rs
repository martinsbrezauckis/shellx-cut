use super::{bridge_refused, WireRegionSelection};
use crate::screen_record::region_selection::{NativeMonitorIdentity, RegionSelectionValue};
use cut_core::CutError;

/// Convert an authenticated native picker result into a private value. The
/// shared selection owner binds project and geometry before issuing a ticket.
pub(super) fn selection_value(
    selection: WireRegionSelection,
) -> Result<RegionSelectionValue, CutError> {
    let crop = selection.crop()?;
    let monitor_id =
        record_capture::private_macos_monitor_identity_from_display_id(selection.display_id)
            .ok_or_else(bridge_refused)?;
    let monitor = NativeMonitorIdentity::new(monitor_id).ok_or_else(bridge_refused)?;
    Ok(RegionSelectionValue::new(monitor, crop))
}
