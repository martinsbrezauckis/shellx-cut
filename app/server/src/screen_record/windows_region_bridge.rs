use super::{bridge_refused, WireRegionSelection};
use crate::screen_record::region_selection::{
    NativeMonitorIdentity, NativeWindowsTopologySnapshot, RegionSelectionValue,
};
use cut_core::CutError;

/// Replace the raw physical target path with the same opaque identity used by
/// WGC. The shared selection owner binds project and geometry before storage.
pub(super) fn selection_value(
    selection: WireRegionSelection,
) -> Result<RegionSelectionValue, CutError> {
    let crop = selection.crop()?;
    let topology = NativeWindowsTopologySnapshot::new(
        selection.source_gdi,
        selection.target_path,
        selection.topology_digest,
    )
    .ok_or_else(bridge_refused)?;
    let monitor_id =
        record_capture::private_windows_monitor_identity_from_target_path(topology.target_path())
            .ok_or_else(bridge_refused)?;
    let monitor = NativeMonitorIdentity::new(monitor_id).ok_or_else(bridge_refused)?;
    Ok(RegionSelectionValue::with_windows_topology(
        monitor, crop, topology,
    ))
}
