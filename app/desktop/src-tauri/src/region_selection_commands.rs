//! Selection never starts capture; ordinary Start owns every recording setting.

use crate::foreground_region_bridge::{unavailable, BridgeSession, ForegroundRegionBridge};
use crate::region_selection_protocol::{valid_selection_id, PendingSelection, RegionRect};
use serde_json::{json, Value};
use std::time::Instant;

fn current_bridge(
    state: &crate::ForegroundRegionBridgeState,
) -> Result<ForegroundRegionBridge, String> {
    state
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .ok_or_else(unavailable)
}

#[tauri::command]
pub(crate) fn get_region_selection_capability(
    state: tauri::State<'_, crate::ForegroundRegionBridgeState>,
) -> Value {
    let platform = if cfg!(windows) {
        Some("windows")
    } else if cfg!(target_os = "macos") {
        Some("macos")
    } else {
        None
    };
    let available = platform.is_some() && current_bridge(&state).is_ok();
    json!({"available": available, "platform": platform,
        "reason": if available { None } else { Some(unavailable()) }})
}

#[tauri::command]
pub(crate) async fn choose_region_selection(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::ForegroundRegionBridgeState>,
) -> Result<Value, String> {
    let bridge = current_bridge(&state)?;
    let mut session = bridge.session.try_lock().map_err(|_| busy())?;
    let context = begin_picker(&bridge, &mut session).await?;
    let result = choose_and_submit(&app, &bridge, &context).await;
    // The native picker has closed before its server admission claim is freed.
    cleanup_picker(&bridge, &mut session).await?;
    let Some((result, issued_after)) = result? else {
        return Ok(json!({"cancelled":true}));
    };
    remember_selection(&mut session.pending, result, issued_after)
}

pub(crate) async fn begin_picker(
    bridge: &ForegroundRegionBridge,
    session: &mut BridgeSession,
) -> Result<Value, String> {
    cleanup_picker(bridge, session).await?;
    let (picker_claim, picker_generation) = session.begin_picker()?;
    let begun = bridge
        .request(
            json!({"action":"begin", "previous_selection_id":session.pending,
        "picker_claim":picker_claim,"picker_generation":picker_generation}),
        )
        .await;
    let context = match begun {
        Ok(begun) => {
            session.pending = None;
            begun.get("context").cloned().ok_or_else(unavailable)
        }
        Err(error) => Err(error),
    };
    // The claim is known before Begin: even a lost reply can be aborted.
    if context.is_err() {
        cleanup_picker(bridge, session).await?;
    }
    context
}

async fn choose_and_submit(
    app: &tauri::AppHandle,
    bridge: &ForegroundRegionBridge,
    context: &Value,
) -> Result<Option<(Value, Instant)>, String> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let picker_app = tauri::AppHandle::clone(app);
    app.run_on_main_thread(move || {
        let _ = sender.send(choose_native(&picker_app));
    })
    .map_err(|_| "The area picker could not open. Choose the area again.".to_string())?;
    let Some(selection) = receiver
        .await
        .map_err(|_| "The area picker closed unexpectedly. Choose the area again.".to_string())??
    else {
        return Ok(None);
    };
    let issued_after = Instant::now();
    let result = bridge
        .request(json!({"action":"select", "context":context, "selection":selection}))
        .await?;
    Ok(Some((result, issued_after)))
}

#[tauri::command]
pub(crate) async fn adjust_region_selection(
    state: tauri::State<'_, crate::ForegroundRegionBridgeState>,
    selection_id: String,
    rect: RegionRect,
) -> Result<Value, String> {
    let bridge = current_bridge(&state)?;
    let mut session = bridge.session.try_lock().map_err(|_| busy())?;
    cleanup_picker(&bridge, &mut session).await?;
    require_current(&session.pending, &selection_id)?;
    rect.validate()?;
    // Invalid numeric fields keep the old selection for correction. The
    // server retires it atomically when accepting a valid replacement.
    let issued_after = Instant::now();
    let result = bridge
        .request(json!({"action":"adjust", "selection_id":selection_id, "rect":rect}))
        .await?;
    remember_selection(&mut session.pending, result, issued_after)
}

#[tauri::command]
pub(crate) async fn cancel_region_selection(
    state: tauri::State<'_, crate::ForegroundRegionBridgeState>,
    selection_id: String,
) -> Result<Value, String> {
    if !valid_selection_id(&selection_id) {
        return Err(
            "This area selection is no longer available. Choose the area again.".to_string(),
        );
    }
    let bridge = current_bridge(&state)?;
    let mut session = bridge.session.try_lock().map_err(|_| busy())?;
    cleanup_picker(&bridge, &mut session).await?;
    let result = bridge
        .request(json!({"action":"cancel", "selection_id":selection_id}))
        .await?;
    if session.pending.as_deref() == Some(&selection_id) {
        session.pending = None;
    }
    if result.get("cancelled").and_then(Value::as_bool) != Some(true) {
        return Err(unavailable());
    }
    Ok(json!({"cancelled":true}))
}

async fn cleanup_picker(
    bridge: &ForegroundRegionBridge,
    session: &mut BridgeSession,
) -> Result<(), String> {
    let Some((claim, generation)) = &session.picker else {
        return Ok(());
    };
    let result = bridge
        .request(json!({"action":"abort", "picker_claim":claim, "picker_generation":generation}))
        .await
        .map_err(|_| "The area picker closed, but its connection stopped. Try choosing the area again, or reopen Cut before starting a recording.".to_string())?;
    if result.get("aborted").and_then(Value::as_bool) != Some(true) {
        return Err(unavailable());
    }
    session.picker = None;
    Ok(())
}

fn require_current(pending: &Option<String>, id: &str) -> Result<(), String> {
    if valid_selection_id(id) && pending.as_deref() == Some(id) {
        Ok(())
    } else {
        Err("This area selection is no longer available. Choose the area again.".to_string())
    }
}

fn remember_selection(
    pending: &mut Option<String>,
    result: Value,
    issued_after: Instant,
) -> Result<Value, String> {
    let result = PendingSelection::parse_after(result, issued_after.elapsed())?;
    *pending = Some(result.selection_id.clone());
    serde_json::to_value(result).map_err(|_| unavailable())
}

fn busy() -> String {
    "Finish choosing the current area, or press Escape, then try again.".to_string()
}

#[cfg(windows)]
fn choose_native(app: &tauri::AppHandle) -> Result<Option<Value>, String> {
    crate::windows_region_bridge::choose_region_on_foreground_main_thread(app)?
        .map(serde_json::to_value)
        .transpose()
        .map_err(|_| unavailable())
}

#[cfg(target_os = "macos")]
fn choose_native(app: &tauri::AppHandle) -> Result<Option<Value>, String> {
    crate::macos_region_bridge::choose_region_on_foreground_main_thread(app)?
        .map(serde_json::to_value)
        .transpose()
        .map_err(|_| unavailable())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn choose_native(_app: &tauri::AppHandle) -> Result<Option<Value>, String> {
    Err(unavailable())
}
