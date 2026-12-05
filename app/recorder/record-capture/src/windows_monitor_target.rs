//! Exact Windows display identity resolution for native region capture.
//!
//! `\\.\DISPLAYn` is used only to join one current `HMONITOR` to its active
//! DisplayConfig path. The public identity is derived solely from the opaque
//! physical target path, and re-resolution never falls back to display order,
//! name, primary status, or dimensions.

use sha2::{Digest, Sha256};
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows_capture::monitor::Monitor as WcMonitor;

use crate::monitor_identity::{opaque_native_monitor_id, resolve_exact, NativeMonitorPlatform};
use crate::windows_region_topology_source::source_facts;
use crate::{error_codes, RecordError, RegionDisplaySource, Result as RecordResult};

/// Fresh WGC parent pixels and full active DisplayConfig topology. The
/// fingerprint includes rotation, scaling and mode facts, not display copy.
pub(crate) fn region_sources() -> RecordResult<Vec<RegionDisplaySource>> {
    let _dpi = crate::windows_runtime::enter_per_monitor_dpi_v2().map_err(region_probe_error)?;
    let monitors = WcMonitor::enumerate().map_err(|error| region_probe_error(error.to_string()))?;
    let (paths, modes) = active_display_config()
        .ok_or_else(|| region_probe_error("DisplayConfig enumeration failed"))?;
    let mut sources = Vec::with_capacity(monitors.len());
    for (position, monitor) in monitors.iter().enumerate() {
        let gdi = monitor
            .device_name()
            .map_err(|error| region_probe_error(error.to_string()))?;
        let matches = paths
            .iter()
            .filter(|path| source_gdi_name(path).as_deref() == Some(gdi.as_str()))
            .collect::<Vec<_>>();
        let [path] = matches.as_slice() else {
            return Err(region_probe_error(
                "the selected display must have one exact active target",
            ));
        };
        let target_path = target_device_path(path)
            .ok_or_else(|| region_probe_error("the selected display target is unavailable"))?;
        let monitor_id = monitor_id_from_target_path(&target_path)
            .ok_or_else(|| region_probe_error("the selected display identity is unavailable"))?;
        let width = monitor
            .width()
            .map_err(|error| region_probe_error(error.to_string()))?;
        let height = monitor
            .height()
            .map_err(|error| region_probe_error(error.to_string()))?;
        let facts = source_facts(path, &modes, &gdi).ok_or_else(|| {
            region_probe_error("the display source mode or effective DPI is unavailable")
        })?;
        if (width, height) != (facts.rect_width, facts.rect_height) {
            return Err(region_probe_error(
                "display pixels disagree with the native monitor rectangle",
            ));
        }
        let signature = topology_signature(&paths, &modes, &target_path, width, height)
            .ok_or_else(|| region_probe_error("the display topology changed during inspection"))?;
        sources.push(
            RegionDisplaySource::new(
                monitor_id,
                monitor
                    .name()
                    .unwrap_or_else(|_| format!("Display {}", position + 1)),
                width,
                height,
                signature,
            )
            .ok_or_else(|| region_probe_error("the display has invalid physical dimensions"))?,
        );
    }
    Ok(sources)
}

fn topology_signature(
    paths: &[DISPLAYCONFIG_PATH_INFO],
    modes: &[DISPLAYCONFIG_MODE_INFO],
    target: &str,
    width: u32,
    height: u32,
) -> Option<[u8; 32]> {
    let mut facts = paths
        .iter()
        .map(|path| {
            let source = source_gdi_name(path)?;
            let target = target_device_path(path)?;
            let color = advanced_color_signature(path);
            let source_mode = source_facts(path, modes, &source)?;
            let mode = format!(
                "{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
                path.sourceInfo.adapterId.LowPart,
                path.sourceInfo.adapterId.HighPart,
                path.sourceInfo.id,
                path.sourceInfo.statusFlags,
                path.targetInfo.adapterId.LowPart,
                path.targetInfo.adapterId.HighPart,
                path.targetInfo.id,
                path.targetInfo.rotation.0,
                path.targetInfo.scaling.0,
                path.targetInfo.outputTechnology.0,
                path.targetInfo.refreshRate.Numerator,
                path.targetInfo.refreshRate.Denominator,
                path.targetInfo.scanLineOrdering.0,
                path.targetInfo.statusFlags,
                color,
                source_mode.signature
            );
            Some((source, target, mode))
        })
        .collect::<Option<Vec<_>>>()?;
    facts.sort();
    let mut hash = Sha256::new();
    hash.update(b"shellx-cut-region-wgc-geometry-v1\0");
    hash.update(target.as_bytes());
    hash.update(width.to_le_bytes());
    hash.update(height.to_le_bytes());
    for (source, target, mode) in facts {
        for value in [source, target, mode] {
            hash.update((value.len() as u32).to_le_bytes());
            hash.update(value.as_bytes());
        }
    }
    Some(hash.finalize().into())
}

fn advanced_color_signature(path: &DISPLAYCONFIG_PATH_INFO) -> String {
    let mut color = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
            size: u32::try_from(std::mem::size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>())
                .expect("fixed DisplayConfig struct fits u32"),
            adapterId: path.targetInfo.adapterId,
            id: path.targetInfo.id,
        },
        ..Default::default()
    };
    if unsafe { DisplayConfigGetDeviceInfo(&mut color.header) } != 0 {
        return "unavailable".into();
    }
    format!(
        "{}:{}:{}",
        unsafe { color.Anonymous.value },
        color.colorEncoding.0,
        color.bitsPerColorChannel
    )
}

fn region_probe_error(cause: impl Into<String>) -> RecordError {
    RecordError::new(
        error_codes::CAPTURE,
        "inspect display region geometry",
        cause.into(),
    )
    .with_action("call screen_record.doctor and choose the display again")
}

pub(crate) fn monitor_id(monitor: &WcMonitor) -> Option<String> {
    native_target_path(monitor)
        .and_then(|key| opaque_native_monitor_id(NativeMonitorPlatform::Windows, &key))
}

/// Convert a physical target path captured in the foreground picker's exact
/// DisplayConfig snapshot into the opaque monitor identity. Unlike a GDI
/// source name, this does not perform a later second enumeration that could
/// bind an equal-sized replacement display to the original crop.
pub(crate) fn monitor_id_from_target_path(target_path: &str) -> Option<String> {
    opaque_native_monitor_id(NativeMonitorPlatform::Windows, target_path)
}

/// Resolve only a current native display that hashes to `id`. The recording
/// backend uses this for `CaptureConfig.monitor_id`; no ordinal fallback exists.
pub(crate) fn resolve_monitor(id: &str) -> Result<WcMonitor, &'static str> {
    let monitors = WcMonitor::enumerate()
        .map_err(|_| "the selected display is no longer available; reopen the source picker")?;
    resolve_exact(
        id,
        NativeMonitorPlatform::Windows,
        monitors,
        native_target_path,
    )
    .ok_or("the selected display is no longer available; reopen the source picker")
}

fn native_target_path(monitor: &WcMonitor) -> Option<String> {
    let gdi_name = monitor.device_name().ok()?;
    active_display_config()?.0.into_iter().find_map(|path| {
        (source_gdi_name(&path).as_deref() == Some(gdi_name.as_str()))
            .then(|| target_device_path(&path))
            .flatten()
    })
}

fn active_display_config() -> Option<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    let mut path_count = 0;
    let mut mode_count = 0;
    if unsafe {
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
    }
    .is_err()
    {
        return None;
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); usize::try_from(path_count).ok()?];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); usize::try_from(mode_count).ok()?];
    if unsafe {
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        )
    }
    .is_err()
    {
        return None;
    }
    paths.truncate(usize::try_from(path_count).ok()?);
    modes.truncate(usize::try_from(mode_count).ok()?);
    Some((paths, modes))
}

fn source_gdi_name(path: &DISPLAYCONFIG_PATH_INFO) -> Option<String> {
    let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: u32::try_from(std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>()).ok()?,
            adapterId: path.sourceInfo.adapterId,
            id: path.sourceInfo.id,
        },
        ..Default::default()
    };
    (unsafe { DisplayConfigGetDeviceInfo(&mut source.header) } == 0)
        .then(|| utf16_value(&source.viewGdiDeviceName))
        .flatten()
}

fn target_device_path(path: &DISPLAYCONFIG_PATH_INFO) -> Option<String> {
    let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: u32::try_from(std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>()).ok()?,
            adapterId: path.targetInfo.adapterId,
            id: path.targetInfo.id,
        },
        ..Default::default()
    };
    (unsafe { DisplayConfigGetDeviceInfo(&mut target.header) } == 0)
        .then(|| utf16_value(&target.monitorDevicePath))
        .flatten()
}

fn utf16_value(value: &[u16]) -> Option<String> {
    let end = value.iter().position(|unit| *unit == 0)?;
    let decoded = String::from_utf16(&value[..end]).ok()?;
    (!decoded.trim().is_empty()).then_some(decoded)
}
