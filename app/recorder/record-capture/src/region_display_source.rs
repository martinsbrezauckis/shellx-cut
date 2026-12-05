//! Fresh native geometry for exact region admission. No raw target path or
//! native display handle leaves this crate.

use crate::{error_codes, RecordError, Result};

/// A native display and its current physical capture geometry. The signature
/// covers the target and mode, and is compared again by the capture backend.
#[derive(Clone)]
pub struct RegionDisplaySource {
    pub monitor_id: String,
    pub label: String,
    pub pixel_width: u32,
    pub pixel_height: u32,
    signature: [u8; 32],
}

/// Process-local native geometry comparison value. It is not a wire token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionGeometryGuard([u8; 32]);

impl RegionDisplaySource {
    #[cfg(any(
        all(windows, feature = "capture-windows"),
        all(target_os = "macos", feature = "capture-macos")
    ))]
    pub(crate) fn new(
        monitor_id: String,
        label: String,
        pixel_width: u32,
        pixel_height: u32,
        signature: [u8; 32],
    ) -> Option<Self> {
        (pixel_width > 0 && pixel_height > 0 && signature != [0; 32]).then_some(Self {
            monitor_id,
            label,
            pixel_width,
            pixel_height,
            signature,
        })
    }

    pub fn guard(&self) -> RegionGeometryGuard {
        RegionGeometryGuard(self.signature)
    }

    /// Opaque comparison input for the server's process-scoped geometry ID.
    /// The digest itself has no native path or display handle.
    pub fn geometry_fingerprint(&self) -> [u8; 32] {
        self.signature
    }
}

/// Enumerate only displays whose exact native target and physical pixels can
/// be proved now. A failed geometry probe must refuse a region Start.
pub fn list_region_display_sources() -> Result<Vec<RegionDisplaySource>> {
    if !crate::screen_access::admit_native_screen_access() {
        return Err(unavailable("screen capture access is unavailable"));
    }
    #[cfg(all(windows, feature = "capture-windows"))]
    {
        return crate::windows_monitor_target::region_sources();
    }
    #[cfg(all(target_os = "macos", feature = "capture-macos"))]
    {
        return crate::macos_region_capture::region_sources();
    }
    #[allow(unreachable_code)]
    Err(unavailable(
        "region capture is not built on this system yet",
    ))
}

#[cfg(any(
    all(windows, feature = "capture-windows"),
    all(target_os = "macos", feature = "capture-macos")
))]
pub(crate) fn region_guard_is_current(monitor_id: &str, region: crate::CaptureRegion) -> bool {
    let Some(guard) = region.geometry_guard() else {
        return true; // Existing private picker owns its own native topology guard.
    };
    list_region_display_sources()
        .ok()
        .and_then(|sources| {
            sources
                .into_iter()
                .find(|source| source.monitor_id == monitor_id)
        })
        .is_some_and(|source| {
            source.guard() == guard
                && (source.pixel_width, source.pixel_height)
                    == (region.native_parts().4, region.native_parts().5)
        })
}

fn unavailable(cause: &str) -> RecordError {
    RecordError::new(error_codes::CAPTURE, "capture selected region", cause)
        .with_action("call screen_record.doctor and choose a current display")
}
