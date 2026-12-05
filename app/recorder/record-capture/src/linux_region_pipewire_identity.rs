//! Bind a portal node to its non-reused PipeWire object serial before preview.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use pipewire as pw;

use crate::linux_region_session_geometry::RegionFrameGeometry;

pub(super) struct IdentityWatch {
    // Drop the callback before its registry and core.
    _listener: pw::registry::Listener,
    _registry: pw::registry::RegistryRc,
}

pub(super) fn resolve_preview_source(
    core: &pw::core::CoreRc,
    mainloop: &pw::main_loop::MainLoopRc,
    node: u32,
    stop: &AtomicBool,
    geometry: RegionFrameGeometry,
) -> Result<(u64, IdentityWatch), String> {
    let registry = core
        .get_registry_rc()
        .map_err(|error| format!("pw Region registry: {error}"))?;
    let on_global = geometry.clone();
    let on_remove = geometry.clone();
    let remove_loop = mainloop.downgrade();
    let listener = registry
        .add_listener_local()
        .global(move |global| {
            observe_registry_node(
                &on_global,
                node,
                global.id,
                global.type_ == pw::types::ObjectType::Node,
                global.props.and_then(|props| props.get("object.serial")),
            );
        })
        .global_remove(move |removed| {
            if remove_registry_node(&on_remove, node, removed) {
                if let Some(mainloop) = remove_loop.upgrade() {
                    mainloop.quit();
                }
            }
        })
        .register();
    let done_loop = mainloop.downgrade();
    let _done = core
        .add_listener_local()
        .done(move |_, _| {
            if let Some(mainloop) = done_loop.upgrade() {
                mainloop.quit();
            }
        })
        .register();
    core.sync(0)
        .map_err(|error| format!("pw Region registry sync: {error}"))?;
    let timeout_loop = mainloop.downgrade();
    let _timer = mainloop.loop_().add_timer(move |_| {
        if let Some(mainloop) = timeout_loop.upgrade() {
            mainloop.quit();
        }
    });
    _timer
        .update_timer(Some(Duration::from_secs(3)), None)
        .into_result()
        .map_err(|error| format!("pw Region registry timer: {error}"))?;
    mainloop.run();
    if stop.load(Ordering::Acquire) {
        return Err("Region source selection stopped".into());
    }
    let serial = geometry.source_serial().ok_or_else(|| {
        geometry.source_lost();
        "The portal stream has no stable PipeWire object serial".to_string()
    })?;
    Ok((
        serial,
        IdentityWatch {
            _listener: listener,
            _registry: registry,
        },
    ))
}

fn observe_registry_node(
    geometry: &RegionFrameGeometry,
    target_node: u32,
    observed_node: u32,
    is_node: bool,
    serial: Option<&str>,
) {
    if observed_node == target_node && is_node {
        geometry.observe_serial(serial.and_then(|value| value.parse().ok()).unwrap_or(0));
    }
}

fn remove_registry_node(geometry: &RegionFrameGeometry, target_node: u32, removed: u32) -> bool {
    if removed == target_node {
        geometry.source_lost();
        true
    } else {
        false
    }
}
