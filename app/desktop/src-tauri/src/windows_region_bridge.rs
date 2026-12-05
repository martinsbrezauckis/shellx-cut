//! Exact-HWND Windows picker; the native topology stays private.

#[cfg(windows)]
use crate::windows_region_picker::{self, WindowsRegionSelection};
#[cfg(windows)]
use serde::Serialize;

#[cfg(windows)]
#[derive(Serialize)]
pub(crate) struct WireRegionSelection {
    source_gdi: String,
    target_path: String,
    topology_digest: [u8; 32],
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    parent_width: u32,
    parent_height: u32,
}

#[cfg(windows)]
impl WireRegionSelection {
    fn from_native(selection: &WindowsRegionSelection) -> Result<Self, String> {
        let (source_gdi, target_path, topology_digest) = selection.topology_parts()?;
        let (left, top, width, height, parent_width, parent_height) = selection.native_parts();
        Ok(Self {
            source_gdi,
            target_path,
            topology_digest,
            left,
            top,
            width,
            height,
            parent_width,
            parent_height,
        })
    }
}

#[cfg(windows)]
pub(crate) fn choose_region_on_foreground_main_thread(
    app: &tauri::AppHandle,
) -> Result<Option<WireRegionSelection>, String> {
    let Some(selection) = windows_region_picker::choose_region_on_foreground_main_thread(app)?
    else {
        return Ok(None);
    };
    let selection = selection.require_current()?;
    let (left, top, width, height, _, _) = selection.native_parts();
    if width < 32 || height < 32 || !left.is_multiple_of(2) || !top.is_multiple_of(2) {
        return Err("Choose an area at least 32 by 32 pixels with even edges.".to_string());
    }
    WireRegionSelection::from_native(&selection).map(Some)
}
