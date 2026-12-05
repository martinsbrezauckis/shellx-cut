//! Project native source identities for Doctor, Start, and Resume.

use serde::Serialize;

/// One display the user can pick as the capture target. Its opaque `id` is
/// passed unchanged to `screen_record.start` when present.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MonitorInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub index: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

/// One application window the user can pick for the in-app window picker.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct WindowInfo {
    pub id: String,
    pub title: String,
    pub app: String,
}

pub(in crate::screen_record) fn monitors(
    source: impl IntoIterator<Item = record_capture::MonitorInfo>,
) -> Vec<MonitorInfo> {
    source
        .into_iter()
        .map(|monitor| MonitorInfo {
            id: monitor.id,
            index: monitor.index,
            name: monitor.name,
            width: monitor.width,
            height: monitor.height,
            primary: monitor.primary,
        })
        .collect()
}

pub(in crate::screen_record) fn windows(
    source: impl IntoIterator<Item = record_capture::WindowInfo>,
) -> Vec<WindowInfo> {
    source
        .into_iter()
        .map(|window| WindowInfo {
            id: window.id,
            title: window.title,
            app: window.app,
        })
        .collect()
}

pub(in crate::screen_record) fn window_title(windows: &[WindowInfo], id: &str) -> Option<String> {
    windows
        .iter()
        .find(|window| window.id == id)
        .map(|window| cut_core::error::refusal_value(&window.title, 160))
        .filter(|title| !title.trim().is_empty())
}
