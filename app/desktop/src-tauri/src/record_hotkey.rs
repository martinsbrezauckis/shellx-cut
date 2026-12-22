//! Truthful desktop Record F9 capability state.
//!
//! Focused-window F9 is always implemented by the React Record panel. This
//! module reports the separate native route only after it has actually been
//! configured or observed. Linux GNOME configuration lives in the sibling
//! module so the portable state and narrow Tauri commands stay small.

#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[cfg(target_os = "linux")]
use serde::Deserialize;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

#[cfg(target_os = "linux")]
#[path = "record_hotkey_gnome.rs"]
mod gnome;

const CAPABILITY_SCHEMA: &str = "shellx-cut/record-hotkey-capability@1";
const EVENT_NAME: &str = "cut:record-hotkey-capability";
#[cfg(target_os = "linux")]
const PREFERENCE_SCHEMA: &str = "shellx-cut/record-hotkey-preference@1";
#[cfg(target_os = "linux")]
const PREFERENCE_FILE: &str = "record-hotkey-preference.json";

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) struct Capability {
    pub schema: &'static str,
    pub state: &'static str,
    pub scope: &'static str,
    pub backend: &'static str,
    pub enabled: bool,
    pub can_enable: bool,
    pub reason: Option<String>,
}

impl Capability {
    fn focused(reason: Option<String>) -> Self {
        Self {
            schema: CAPABILITY_SCHEMA,
            state: "disabled",
            scope: "focused_only",
            backend: "none",
            enabled: false,
            can_enable: false,
            reason,
        }
    }

    #[cfg(target_os = "linux")]
    fn gnome(state: &'static str, enabled: bool, reason: Option<String>) -> Self {
        Self {
            schema: CAPABILITY_SCHEMA,
            state,
            scope: if state == "observed" {
                "global"
            } else {
                "focused_only"
            },
            backend: "gnome_custom_keybinding",
            enabled,
            can_enable: true,
            reason,
        }
    }

    /// The native shortcut could not be taken (for example another program
    /// already holds F9). The reason is shown to the person and to agents.
    fn native_unavailable(error: &str) -> Self {
        let error = error.trim_end_matches('.');
        Self {
            schema: CAPABILITY_SCHEMA,
            state: "unavailable",
            scope: "focused_only",
            backend: "native_global_shortcut",
            enabled: false,
            can_enable: false,
            reason: Some(format!(
                "Global F9 could not be registered: {error}. Another program may already use F9. F9 still works while ShellX Cut is focused."
            )),
        }
    }

    fn native_registered() -> Self {
        Self {
            schema: CAPABILITY_SCHEMA,
            state: "registered",
            scope: "global",
            backend: "native_global_shortcut",
            enabled: true,
            can_enable: false,
            reason: None,
        }
    }
}

#[cfg(target_os = "linux")]
#[derive(Debug, Deserialize, Serialize)]
struct StoredPreference {
    schema: String,
    enabled: bool,
}

#[cfg(target_os = "linux")]
struct Runtime {
    service: Option<gnome::Service>,
}

pub(crate) struct RecordHotkeyState {
    capability: Mutex<Capability>,
    #[cfg(target_os = "linux")]
    runtime: Mutex<Runtime>,
}

impl Default for RecordHotkeyState {
    fn default() -> Self {
        Self {
            capability: Mutex::new(Capability::focused(Some(
                "Global F9 is not configured; F9 works while ShellX Cut is focused.".to_string(),
            ))),
            #[cfg(target_os = "linux")]
            runtime: Mutex::new(Runtime { service: None }),
        }
    }
}

#[cfg(target_os = "linux")]
fn preference_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|path| path.join(PREFERENCE_FILE))
        .map_err(|error| format!("could not resolve global F9 preference storage: {error}"))
}

#[cfg(target_os = "linux")]
/// Only a valid, explicitly saved `false` opts out of startup registration.
/// Missing or damaged preference data retains the default-on attempt.
fn read_preference(path: &Path) -> Option<bool> {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| parse_preference(&bytes))
}

#[cfg(target_os = "linux")]
fn parse_preference(bytes: &[u8]) -> Option<bool> {
    serde_json::from_slice::<StoredPreference>(bytes)
        .ok()
        .filter(|preference| preference.schema == PREFERENCE_SCHEMA)
        .map(|preference| preference.enabled)
}

#[cfg(target_os = "linux")]
fn should_configure_on_startup(preference: Option<bool>) -> bool {
    preference != Some(false)
}

#[cfg(target_os = "linux")]
fn write_preference(app: &AppHandle, enabled: bool) -> Result<(), String> {
    let path = preference_path(app)?;
    let bytes = serde_json::to_vec_pretty(&StoredPreference {
        schema: PREFERENCE_SCHEMA.to_string(),
        enabled,
    })
    .map_err(|error| format!("could not encode global F9 preference: {error}"))?;
    crate::update_settings::write_preference_atomically(&path, &bytes)
        .map_err(|error| format!("could not save global F9 preference: {error}"))
}

fn publish(app: &AppHandle, capability: Capability) {
    *app.state::<RecordHotkeyState>().capability.lock().unwrap() = capability.clone();
    let _ = app.emit(EVENT_NAME, capability);
}

pub(crate) fn capability(state: &RecordHotkeyState) -> Capability {
    #[cfg(target_os = "linux")]
    let runtime = state.runtime.lock().unwrap();
    #[cfg(target_os = "linux")]
    let listener_stopped = runtime
        .service
        .as_ref()
        .is_none_or(|service| !service.is_alive());
    let published = state.capability.lock().unwrap().clone();
    #[cfg(target_os = "linux")]
    drop(runtime);
    #[cfg(target_os = "linux")]
    {
        effective_gnome_capability(published, listener_stopped)
    }
    #[cfg(not(target_os = "linux"))]
    {
        published
    }
}

#[cfg(target_os = "linux")]
fn stopped_gnome_capability(reason: &str) -> Capability {
    Capability::gnome(
        "disabled",
        false,
        Some(format!(
            "Global F9 callback stopped ({reason}); F9 still works while ShellX Cut is focused. Enable global F9 again to retry."
        )),
    )
}

#[cfg(target_os = "linux")]
fn unavailable_gnome_capability(reason: &str) -> Capability {
    Capability::gnome(
        "disabled",
        false,
        Some(format!(
            "Global F9 is unavailable ({reason}); F9 still works while ShellX Cut is focused."
        )),
    )
}

#[cfg(target_os = "linux")]
fn effective_gnome_capability(published: Capability, listener_stopped: bool) -> Capability {
    if listener_stopped && published.backend == "gnome_custom_keybinding" && published.enabled {
        stopped_gnome_capability("native listener is no longer running")
    } else {
        published
    }
}

#[tauri::command]
pub(crate) fn get_record_hotkey_capability(
    state: tauri::State<'_, RecordHotkeyState>,
) -> Capability {
    capability(&state)
}

#[cfg(target_os = "linux")]
fn enable_gnome(
    app: &AppHandle,
    state: &RecordHotkeyState,
    startup: bool,
) -> Result<Capability, String> {
    let already_alive = state
        .runtime
        .lock()
        .unwrap()
        .service
        .as_ref()
        .is_some_and(gnome::Service::is_alive);
    if already_alive {
        return Ok(capability(state));
    }
    // A failed worker retains its owned socket until Service is dropped. Its
    // existing GNOME binding may then be adopted by the normal configure path.
    let failed_service = state.runtime.lock().unwrap().service.take();
    let retrying_failed_service = failed_service.is_some();
    drop(failed_service);
    if retrying_failed_service {
        publish(
            app,
            unavailable_gnome_capability("retrying native listener setup"),
        );
    }
    let preference_enabled = if startup {
        None
    } else {
        read_preference(&preference_path(app)?)
    };
    let service = match gnome::Service::configure(app) {
        Ok(service) => service,
        Err(reason) => {
            publish(app, unavailable_gnome_capability(&reason));
            return Err(reason);
        }
    };
    if !startup && preference_enabled != Some(true) {
        if let Err(error) = write_preference(app, true) {
            let _ = gnome::remove_exact_owned_binding();
            drop(service);
            return Err(error);
        }
    }
    let capability = Capability::gnome(
        "configured",
        true,
        Some(
            "Global F9 is configured in GNOME. It becomes global after ShellX Cut observes the first forwarded F9."
                .to_string(),
        ),
    );
    let mut runtime = state.runtime.lock().unwrap();
    runtime.service = Some(service);
    let capability = if runtime
        .service
        .as_ref()
        .is_some_and(gnome::Service::is_alive)
    {
        capability
    } else {
        stopped_gnome_capability("native listener exited during setup")
    };
    publish(app, capability.clone());
    Ok(capability)
}

#[cfg(target_os = "linux")]
#[tauri::command]
pub(crate) fn enable_gnome_record_hotkey(
    app: AppHandle,
    state: tauri::State<'_, RecordHotkeyState>,
) -> Result<Capability, String> {
    enable_gnome(&app, &state, false)
}

#[cfg(not(target_os = "linux"))]
#[tauri::command]
pub(crate) fn enable_gnome_record_hotkey(
    _app: AppHandle,
    _state: tauri::State<'_, RecordHotkeyState>,
) -> Result<Capability, String> {
    Err("GNOME global F9 is available only on Linux GNOME sessions.".to_string())
}

#[cfg(target_os = "linux")]
fn disabled_gnome_capability(cleanup_error: Option<String>) -> Capability {
    Capability::gnome(
        "disabled",
        false,
        Some(match cleanup_error {
            Some(error) => format!(
                "Global F9 is disabled locally, but its GNOME shortcut could not be removed: {error}"
            ),
            None => "Global F9 is disabled. F9 still works while ShellX Cut is focused.".to_string(),
        }),
    )
}

#[cfg(target_os = "linux")]
fn startup_failure_capability(error: String) -> Capability {
    let error = error.trim_end_matches('.');
    Capability::gnome(
        "disabled",
        false,
        Some(format!(
            "Global F9 could not be configured at startup: {error}. F9 still works while ShellX Cut is focused."
        )),
    )
}

#[cfg(target_os = "linux")]
#[tauri::command]
pub(crate) fn disable_gnome_record_hotkey(
    app: AppHandle,
    state: tauri::State<'_, RecordHotkeyState>,
) -> Result<Capability, String> {
    write_preference(&app, false)?;
    let service = state.runtime.lock().unwrap().service.take();
    drop(service);
    let cleanup_error = gnome::remove_exact_owned_binding().err();
    let capability = disabled_gnome_capability(cleanup_error);
    publish(&app, capability.clone());
    Ok(capability)
}

#[cfg(not(target_os = "linux"))]
#[tauri::command]
pub(crate) fn disable_gnome_record_hotkey(
    _app: AppHandle,
    _state: tauri::State<'_, RecordHotkeyState>,
) -> Result<Capability, String> {
    Err("GNOME global F9 is available only on Linux GNOME sessions.".to_string())
}

#[cfg(target_os = "linux")]
pub(crate) fn configure_on_startup(app: &AppHandle) {
    let path = preference_path(app).ok();
    if !should_configure_on_startup(path.as_deref().and_then(read_preference)) {
        publish(
            app,
            Capability::gnome(
                "disabled",
                false,
                Some(
                    "Global F9 was disabled in Cut. F9 still works while ShellX Cut is focused."
                        .to_string(),
                ),
            ),
        );
        return;
    }
    let state = app.state::<RecordHotkeyState>();
    if let Err(error) = enable_gnome(app, &state, true) {
        publish(app, startup_failure_capability(error));
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn configure_on_startup(_app: &AppHandle) {}

/// Capability that follows a native (macOS/Windows) registration attempt.
fn native_registration_capability(outcome: Result<(), String>) -> Capability {
    match outcome {
        Ok(()) => Capability::native_registered(),
        Err(error) => Capability::native_unavailable(&error),
    }
}

/// Publish the result of the native F9 registration. A failure is never
/// silent: the capability event and `get_record_hotkey_capability` carry the
/// reason, and the UI shows it where the shortcut is shown.
pub(crate) fn publish_native_registration(app: &AppHandle, outcome: Result<(), String>) {
    if let Err(error) = &outcome {
        eprintln!("[shellx-cut] global F9 record hotkey unavailable: {error} — F9 stays focused-window only");
    }
    publish(app, native_registration_capability(outcome));
}

pub(crate) fn use_gnome_wayland_fallback() -> bool {
    #[cfg(target_os = "linux")]
    {
        gnome::should_use_fallback()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[cfg(target_os = "linux")]
pub(super) fn mark_gnome_observed(app: &AppHandle) {
    publish(
        app,
        Capability::gnome(
            "observed",
            true,
            Some(
                "Global F9 is active: ShellX Cut observed the GNOME shortcut callback.".to_string(),
            ),
        ),
    );
}

#[cfg(target_os = "linux")]
pub(super) fn mark_gnome_callback_stopped(app: &AppHandle, reason: String) {
    let state = app.state::<RecordHotkeyState>();
    let runtime = state.runtime.lock().unwrap();
    // The error may race startup or a later manual retry. Only the currently
    // owned, failed service may downgrade the published capability.
    if runtime
        .service
        .as_ref()
        .is_some_and(|service| !service.is_alive())
    {
        publish(app, stopped_gnome_capability(&reason));
    }
}

/// Shut down only the listener this process owns. A normal next launch attempts
/// configuration again unless the user explicitly saved the disabled preference.
pub(crate) fn release_runtime(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    {
        let service = app
            .state::<RecordHotkeyState>()
            .runtime
            .lock()
            .unwrap()
            .service
            .take();
        drop(service);
        if let Err(error) = gnome::remove_exact_owned_binding() {
            eprintln!("[shellx-cut] did not remove owned GNOME F9 binding at exit: {error}");
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = app;
    }
}

/// The exact forwarder argument is a fixed one-byte local callback. It never
/// constructs a Tauri app or starts cutd, so GNOME can run it while Cut is
/// backgrounded without creating a second engine process.
fn is_exact_forwarder<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let values = args.into_iter().collect::<Vec<_>>();
    values.len() == 1 && values[0].as_ref() == "--record-hotkey-forwarder"
}

pub(crate) fn consume_forwarder_invocation<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    if !is_exact_forwarder(args) {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let _ = gnome::forward_fixed_event();
        true
    }
    #[cfg(not(target_os = "linux"))]
    false
}

#[cfg(test)]
mod tests;
