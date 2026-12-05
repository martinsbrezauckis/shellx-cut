//! Physical desktop mode and effective OS scale for one exact DisplayConfig
//! source. Called only under Per-Monitor-DPI-V2 scope.

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE, DISPLAYCONFIG_PATH_INFO,
};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFOEXW, MONITOR_DEFAULTTONULL,
};
use windows::Win32::UI::Shell::GetScaleFactorForMonitor;

pub(crate) struct SourceFacts {
    pub(crate) rect_width: u32,
    pub(crate) rect_height: u32,
    pub(crate) signature: String,
}

pub(crate) fn source_facts(
    path: &DISPLAYCONFIG_PATH_INFO,
    modes: &[DISPLAYCONFIG_MODE_INFO],
    expected_gdi: &str,
) -> Option<SourceFacts> {
    let matches = modes
        .iter()
        .filter(|mode| {
            mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE
                && mode.adapterId == path.sourceInfo.adapterId
                && mode.id == path.sourceInfo.id
        })
        .collect::<Vec<_>>();
    let [mode] = matches.as_slice() else {
        return None;
    };
    // SAFETY: the tagged mode is a SOURCE mode, so this union arm is active.
    let source = unsafe { mode.Anonymous.sourceMode };
    let point = POINT {
        x: source.position.x,
        y: source.position.y,
    };
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONULL) };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = u32::try_from(std::mem::size_of::<MONITORINFOEXW>()).ok()?;
    // SAFETY: MONITORINFOEXW begins with MONITORINFO; cbSize gives the full
    // allocation, and this handle came from the active desktop source point.
    if !unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) }.as_bool() {
        return None;
    }
    let end = info.szDevice.iter().position(|unit| *unit == 0)?;
    if String::from_utf16(&info.szDevice[..end]).ok()?.as_str() != expected_gdi {
        return None;
    }
    let rect = info.monitorInfo.rcMonitor;
    let rect_width = u32::try_from(i64::from(rect.right) - i64::from(rect.left)).ok()?;
    let rect_height = u32::try_from(i64::from(rect.bottom) - i64::from(rect.top)).ok()?;
    if rect_width == 0 || rect_height == 0 {
        return None;
    }
    // GetDpiForMonitor depends on process awareness; use the monitor scale
    // directly so a same-size desktop scaling change cannot retain an ID.
    let scale = unsafe { GetScaleFactorForMonitor(monitor) }.ok()?.0;
    if scale <= 0 {
        return None;
    }
    Some(SourceFacts {
        rect_width,
        rect_height,
        signature: format!(
            "{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
            source.width,
            source.height,
            source.pixelFormat.0,
            source.position.x,
            source.position.y,
            rect.left,
            rect.top,
            rect_width,
            rect_height,
            scale,
            mode.infoType.0,
        ),
    })
}
