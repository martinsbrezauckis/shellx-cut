//! Native monitor coordinates used by WGC and the input transform.

use windows::Win32::Foundation::RECT;
use windows_capture::monitor::Monitor as WcMonitor;

use crate::{surface_coordinates, windows_wgc_run::WgcCaptureRange};

/// The global desktop rectangle WGC captures for this monitor. rdevin's low-level
/// hook reports this desktop coordinate space, so an exact transform needs it.
pub(crate) fn monitor_surface(monitor: &WcMonitor) -> Option<surface_coordinates::CaptureSurface> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};

    let mut info = MONITORINFO {
        cbSize: u32::try_from(std::mem::size_of::<MONITORINFO>()).ok()?,
        rcMonitor: RECT::default(),
        rcWork: RECT::default(),
        dwFlags: 0,
    };
    // SAFETY: the raw HMONITOR remains owned by `monitor`; `info` is initialized
    // writable storage of the exact Win32 structure size.
    if unsafe { !GetMonitorInfoW(HMONITOR(monitor.as_raw_hmonitor()), &mut info).as_bool() } {
        return None;
    }
    let rect = info.rcMonitor;
    surface_coordinates::CaptureSurface::new(
        f64::from(rect.left),
        f64::from(rect.top),
        f64::from(rect.right - rect.left),
        f64::from(rect.bottom - rect.top),
    )
}

pub(crate) fn wgc_monitor_range(
    surface: surface_coordinates::CaptureSurface,
) -> Option<WgcCaptureRange> {
    let (origin_x, origin_y, width, height) = surface.global_geometry();
    let integral = |value: f64| value.is_finite() && value.fract() == 0.0;
    if !integral(origin_x) || !integral(origin_y) || !integral(width) || !integral(height) {
        return None;
    }
    WgcCaptureRange::new(
        i32::try_from(origin_x as i64).ok()?,
        i32::try_from(origin_y as i64).ok()?,
        u32::try_from(width as u64).ok()?,
        u32::try_from(height as u64).ok()?,
    )
    .ok()
}
