//! Small Windows capture adapters shared with native pilot code.

use crate::{windows_wgc_run::WgcStartObservation, MonitorInfo, WindowInfo};
use record_core::{error_codes, RecordError, Result, Settings};
use std::time::Instant;

pub(crate) fn observe_wgc_start(start: Instant) -> Result<WgcStartObservation> {
    let start_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    WgcStartObservation::observed_now(start_ms)
}

pub(super) fn ffmpeg_bin() -> String {
    std::env::var("SHELLX_RECORD_FFMPEG").unwrap_or_else(|_| "ffmpeg".to_string())
}
pub(super) fn ffprobe_bin() -> String {
    std::env::var("SHELLX_RECORD_FFPROBE").unwrap_or_else(|_| "ffprobe".to_string())
}

// Raw Win32 for our OWN window enumeration (see list_windows below). windows-capture's
// Window::enumerate uses EnumChildWindows(GetDesktopWindow()), which returns EMPTY from
// cutd's sidecar thread; we use EnumWindows on a thread bound to the interactive desktop.

pub(crate) fn list_monitors() -> Vec<MonitorInfo> {
    crate::windows_picker::list_monitors()
}

pub(crate) fn list_windows() -> Vec<WindowInfo> {
    crate::windows_picker::list_windows()
}

pub(crate) fn cap_err(ctx: &str, e: impl std::fmt::Display) -> RecordError {
    RecordError::new(error_codes::CAPTURE, ctx, e.to_string())
        .with_action("ensure this is a Windows desktop session with Graphics Capture available")
}

pub(crate) fn even_capture_dimension(value: i32) -> Option<u32> {
    let even = u32::try_from(value).ok()? & !1;
    (even >= 2).then_some(even)
}

pub(super) fn capture_fps(value: f64) -> u32 {
    record_core::backend_fps_v1(value)
}

pub(super) fn capture_settings(width: u32, height: u32, fps: u32) -> Settings {
    Settings {
        width,
        height,
        fps: fps as f32,
        audio_rate: 48_000,
    }
}

#[cfg(test)]
mod tests {
    use super::{capture_fps, even_capture_dimension};

    #[test]
    fn checked_capture_numbers_reject_or_bound_invalid_values() {
        assert_eq!(even_capture_dimension(-1), None);
        assert_eq!(even_capture_dimension(1), None);
        assert_eq!(even_capture_dimension(3), Some(2));
        assert_eq!(capture_fps(f64::NAN), 30);
        assert_eq!(capture_fps(0.1), 1);
        assert_eq!(capture_fps(500.0), 240);
    }
}
