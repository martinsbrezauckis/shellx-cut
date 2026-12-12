// ─────────────────────────────────────────────────────────────────────────────
// ShellX Cut — Tauri 2 desktop shell (library entry).
//
// ROLE
//   The thin native shell that wraps ShellX Cut as a standalone desktop app on
//   Windows / macOS / Linux. The webview owns ALL UI; Rust only opens the
//   window, exposes a tiny IPC status surface, and — the part that makes the
//   app self-contained — launches the bundled cutd ENGINE as a managed child
//   process on loopback and points the webview at it.
//
// WHY A SIDECAR CHILD, NOT A LINKED LIBRARY (the architecture decision)
//   cutd (app/server) is the single state holder for a Cut project: axum
//   REST + WS + static UI + MCP, all routed through one verb dispatcher
//   (zero-local-mutation contract invariants, the single-state-holder contract). Two ways to put it behind a Tauri window:
//     (a) link cut-server as a library and run axum in-process;
//     (b) bundle the cutd binary and spawn it as a child.
//   We chose (b):
//     * ZERO changes to the engine workspace — (a) would force a bin→lib
//       split of cut-server (phase E constraint: no restructuring crates).
//     * The shipped cutd.exe is BYTE-IDENTICAL to the headless `cutd serve`
//       binary, so the hard requirement "100% debug/agent surface preserved"
//       holds by construction: REST verbs, WS events, `cutd mcp` proxy and
//       the `cutd verb` CLI all work against the desktop app exactly as
//       against a terminal-run server.
//     * It uses the established spawn-child → wait-for-ready
//       → navigate-webview → kill-on-exit lifecycle, simplified because cutd is
//       self-contained Rust — no Node runtime floor to probe.
//   Tradeoff accepted: two processes and a few MB of duplicate runtime.
//
// PORT POLICY (debug-surface friendliness)
//   The engine's documented home is 127.0.0.1:6161 (httpc::SERVER_ADDR —
//   `cutd mcp` proxies there by default). On launch:
//     1. If a standalone cutd proves ownership using this home’s private record:
//        use it through a shell-owned listener, spawn nothing, kill nothing on exit.
//        engine_status reports mode "external".
//     2. Else if 6161 is free, serve the bundled cutd there — MCP proxy and
//        every documented agent flow work out of the box.
//     3. Else (6161 held by any unproved process) pick an OS-chosen free port
//        and report the real URL via engine_status — honest, never silent.
//   A child that loses the selected port reports the collision, so the shell
//   picks again a bounded number of times and reports a next step if needed.
//
// RUNTIME DEPENDENCIES (honest, per-verb)
//   The shell needs nothing beyond the bundled cutd + ui-dist. Media verbs
//   shell out to ffmpeg/ffprobe on PATH; transcription/perception verbs need
//   the Python sidecar. Missing tools surface as actionable per-verb errors
//   from the engine (public verb contract error contract) — the app itself always launches.
//
// WINDOWS WEBVIEW2 (tauri.conf.json → bundle.windows.webviewInstallMode)
//   downloadBootstrapper — Win11 ships WebView2; Win10 fetches the small
//   bootstrapper at install time. JSON has no comments, so the note lives here.
//
// SECURITY
//   cutd binds 127.0.0.1 ONLY (http::DEFAULT_ADDR policy); the shell never
//   passes a non-loopback addr and never exposes a port externally —
//   consistent with the loopback-only service boundary.
//   tauri.conf.json → app.security.csp locks the fallback airlock page to
//   loopback/self sources (matching server UI_CSP: 'self', data: for preview
//   images/media fixtures, loopback HTTP/WS at any fallback port because WebKit
//   does not match ws: with 'self', ipc: for macOS WKWebView & Linux WebKitGTK,
//   and http://ipc.localhost for Windows WebView2; no remote hosts, wildcards,
//   asset:, or 'unsafe-eval'). frame-ancestors lives on cutd's HTTP UI_CSP
//   header instead because Tauri injects app.security.csp via <meta>.
// ─────────────────────────────────────────────────────────────────────────────

use std::io::{Read, Write};
#[cfg(test)]
use std::net::TcpListener;
use std::net::TcpStream;
use std::path::PathBuf;
#[cfg(unix)]
use std::process::Child;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};
#[cfg(windows)]
use windows_identity_pipe::Child;

use tauri::Manager;

#[cfg(feature = "webdriver-test")]
const WEBDRIVER_TEST_BUILD_MARKER: &str = "shellx-cut/webdriver-test-enabled@1";
// `Emitter` brings `AppHandle::emit` into scope — used by the global-shortcut
// handler to push the `cut:record-hotkey` event to the webview. Desktop-only
// (the only emit site is the desktop-gated hotkey block); silenced on the off
// chance a future non-desktop target compiles this file without that block.
#[cfg(desktop)]
use tauri::Emitter;

mod about_links;
mod close_guard;
mod desktop_identity_pipe;
mod editor_origin;
mod editor_session;
use editor_session::{DesktopRelayIdentity, OwnedEngineIdentity};
mod engine_adoption;
mod engine_port;
mod engine_stop;
mod engine_watch;
mod export_reveal;
#[cfg(target_os = "macos")]
mod macos_controller_owner;
#[cfg(target_os = "macos")]
mod macos_quit_hook;
#[cfg(windows)]
mod windows_identity_pipe;
// Driven only on macOS and Windows; other targets compile it for the shared types.
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
mod foreground_region_bridge;
mod macos_region_bridge;
mod permission_steps;
mod previous_engine;
mod quit_question;
mod record_hotkey;
mod record_indicator;
mod region_selection_commands;
mod region_selection_protocol;
mod single_instance;
mod snapshot;
mod source_reveal;
mod spawn_gate;
mod tools;
mod ui_navigation;
mod update_appimage;
mod update_artifact;
mod update_handoff;
mod update_identity;
mod update_install_mode;
#[cfg(desktop)]
mod update_retry;
mod update_settings;
mod update_state;
#[cfg(desktop)]
mod updater_key_transition;
pub mod updater_signature;
mod window_fit;
#[cfg(windows)]
mod windows_controller_placement;
mod windows_media_feature;
#[cfg(windows)]
mod windows_quit;
mod windows_region_bridge;
#[cfg(windows)]
mod windows_region_picker;
use tools::ToolResolution;

/// The engine's documented default address (mirrors cutd httpc::SERVER_ADDR).
/// Spawning here keeps `cutd mcp` proxy + every documented agent flow working
/// with zero configuration.
const ENGINE_DEFAULT_ADDR: &str = "127.0.0.1:6161";
#[cfg(target_os = "linux")]
const ENV_PORTAL_PARENT_WINDOW: &str = "SHELLX_CUT_PORTAL_PARENT_WINDOW";

/// How long the setup hook waits for the spawned engine to answer on its
/// port. cutd is a native binary that binds immediately — 15 s is generous
/// headroom for first-run AV scanning on a fresh Windows install.
const ENGINE_READY_TIMEOUT: Duration = Duration::from_secs(15);

/// Env var passed to cutd so `/api/agent` can serve the bundled skill/reference
/// files from a packaged desktop app.
const ENV_AGENT_DOCS_DIR: &str = "SHELLX_CUT_AGENT_DOCS_DIR";

/// Narrow opt-in used by Windows WebView tests. Wry
/// supplies WebView2's browser arguments programmatically, so the generic
/// WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS environment variable is not reliably
/// appended by current runtimes. Accepting only a port keeps the shipping
/// binary unchanged in normal launches and avoids an arbitrary browser-argument
/// injection surface.
#[cfg(any(windows, test))]
const ENV_WEBVIEW2_DEBUG_PORT: &str = "SHELLX_CUT_WEBVIEW2_DEBUG_PORT";
#[cfg(any(windows, test))]
const ENV_WEBVIEW2_DATA_TOKEN: &str = "SHELLX_CUT_WEBVIEW2_DATA_TOKEN";
#[cfg(any(windows, test))]
const WEBVIEW2_DEFAULT_BROWSER_ARGS: &str =
    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
     --autoplay-policy=no-user-gesture-required";

#[cfg(any(windows, test))]
fn webview2_debug_browser_args(value: Option<&str>) -> Result<Option<String>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!(
            "{ENV_WEBVIEW2_DEBUG_PORT} must be an integer from 1 through 65535"
        ));
    }
    let port = value.parse::<u16>().map_err(|_| {
        format!("{ENV_WEBVIEW2_DEBUG_PORT} must be an integer from 1 through 65535")
    })?;
    if port == 0 {
        return Err(format!(
            "{ENV_WEBVIEW2_DEBUG_PORT} must be an integer from 1 through 65535"
        ));
    }
    Ok(Some(format!(
        "{WEBVIEW2_DEFAULT_BROWSER_ARGS} --remote-debugging-port={port}"
    )))
}

#[cfg(any(windows, test))]
fn webview2_data_token(value: Option<&str>) -> Result<Option<String>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    let valid = !value.is_empty()
        && value.len() <= 80
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    if !valid {
        return Err(format!(
            "{ENV_WEBVIEW2_DATA_TOKEN} must be 1-80 ASCII letters, digits, hyphens, or underscores"
        ));
    }
    Ok(Some(value.to_string()))
}

#[cfg(any(windows, test))]
fn webview2_data_directory(
    token: &str,
    cut_home: Option<&std::ffi::OsStr>,
    local_app_data: Option<&std::ffi::OsStr>,
) -> Result<PathBuf, String> {
    if let Some(home) = cut_home {
        let root = PathBuf::from(home);
        if !root.is_absolute()
            || !root.is_dir()
            || root
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return Err("SHELLX_CUT_HOME must be an existing absolute directory for an isolated WebView2 test profile".into());
        }
        return Ok(root.join("webview2").join(token));
    }
    let root = local_app_data
        .map(PathBuf::from)
        .ok_or("LOCALAPPDATA is required for an isolated WebView2 test profile")?;
    Ok(root.join("ShellX Cut WebView Tests").join(token))
}

mod engine_log;
use engine_log::{
    desktop_engine_log_path, missing_library_line, open_engine_log_for_append,
    open_engine_log_for_launch,
};

/// Handle to the spawned cutd child, kept in Tauri managed state so we can
/// kill it on app exit. `None` when reusing an external server (mode
/// "external") or when startup failed — nothing to kill in either case.
struct EngineProcess(Mutex<Option<Child>>);

#[tauri::command]
fn desktop_relay_identity(
    window: tauri::WebviewWindow,
    identity: tauri::State<'_, DesktopRelayIdentity>,
    engine: tauri::State<'_, EngineStatus>,
    process: tauri::State<'_, EngineProcess>,
) -> Option<String> {
    editor_session::owned_main_identity(&window, &identity, &engine, &process)
        .ok()
        .flatten()
}

fn new_desktop_relay_identity() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|_| "Could not establish the desktop connection.".to_string())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Private state for a platform foreground Region bridge. It is populated only
/// for a cutd child spawned by this desktop process; adopted engines have no
/// foreground bridge authority.
struct ForegroundRegionBridgeState(Mutex<Option<foreground_region_bridge::ForegroundRegionBridge>>);

fn stop_owned_engine(app: &tauri::AppHandle) {
    // From here an engine exit is the shell's own doing, never reported.
    engine_watch::mark_ending();
    update_handoff::stop_owned_engine_best_effort(app);
}

/// What restarting the owned engine needs: the same inputs as at launch.
struct EngineRestart {
    resource_dir: PathBuf,
    tools: ToolResolution,
    portal_parent_window: Option<String>,
    controller_placement: Option<String>,
    /// The window may reach only this origin (its capability), so a new
    /// engine must answer here.
    url: String,
    tools_hint: String,
}

/// One look at the owned engine for the watch. A close or quit in progress
/// owns the engine's end, so the watch stays out of it.
fn look_at_owned_engine(app: &tauri::AppHandle) -> engine_watch::Look {
    if close_guard::closing(app) || quit_question::is_open(app) {
        return engine_watch::Look::Running;
    }
    let state = app.state::<EngineProcess>();
    let mut slot = state.0.lock().unwrap();
    let Some(child) = slot.as_mut() else {
        return engine_watch::Look::Gone;
    };
    match child.try_wait() {
        Ok(Some(status)) => {
            slot.take();
            drop(slot);
            *app.state::<ForegroundRegionBridgeState>().0.lock().unwrap() = None;
            *app.state::<EngineStatus>().0.lock().unwrap() = EngineState::Unwired {
                reason: format!("engine unavailable: it stopped unexpectedly ({status})"),
            };
            engine_watch::Look::Exited(status.to_string())
        }
        _ => engine_watch::Look::Running,
    }
}

/// Start a new engine at the same address and reload the window from it.
fn restart_owned_engine(app: &tauri::AppHandle, inputs: &EngineRestart) -> Result<(), String> {
    let fresh_identity = new_desktop_relay_identity()?;
    let (child, url, ui, engine_version, bridge) = spawn_engine(
        &inputs.resource_dir,
        &inputs.tools,
        inputs.portal_parent_window.as_deref(),
        inputs.controller_placement.as_deref(),
        &fresh_identity,
    )?;
    let Some(mut child) = child else {
        return Err(format!(
            "another ShellX Cut engine already answers at {url}; quit ShellX Cut and open it again"
        ));
    };
    if url != inputs.url {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!(
            "the engine could start only at {url}, not at {} where this window reaches it",
            inputs.url
        ));
    }
    let page = if ui {
        let index = inputs.resource_dir.join("ui-dist/index.html");
        match ui_navigation::navigation_url(&url, &index, false) {
            Ok(page) => Some(page),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        }
    } else {
        None
    };
    let child_id = child.id();
    *app.state::<EngineProcess>().0.lock().unwrap() = Some(child);
    *app.state::<ForegroundRegionBridgeState>().0.lock().unwrap() = bridge;
    *app.state::<DesktopRelayIdentity>().0.lock().unwrap() =
        page.as_ref().map(|page| OwnedEngineIdentity {
            root: fresh_identity,
            page: page.clone(),
            child_id,
        });
    *app.state::<EngineStatus>().0.lock().unwrap() = EngineState::Wired {
        url: url.clone(),
        mode: "spawned",
        ui,
        tools_hint: inputs.tools_hint.clone(),
        engine_version,
    };
    if let Some(parsed) = page {
        let navigation = app
            .get_webview_window("main")
            .ok_or_else(|| "the ShellX Cut window is gone".to_string())
            .and_then(|window| {
                window
                    .navigate(parsed)
                    .map_err(|error| format!("the window could not reload: {error}"))
            });
        if let Err(error) = navigation {
            *app.state::<DesktopRelayIdentity>().0.lock().unwrap() = None;
            *app.state::<EngineStatus>().0.lock().unwrap() = EngineState::Unwired {
                reason: error.clone(),
            };
            if let Some(mut child) = app.state::<EngineProcess>().0.lock().unwrap().take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            *app.state::<ForegroundRegionBridgeState>().0.lock().unwrap() = None;
            return Err(error);
        }
    }
    Ok(())
}

/// The desktop shell's engine state, exposed to the webview via
/// `engine_status`. Set once during setup.
enum EngineState {
    /// Engine reachable. `url` is the loopback origin (e.g.
    /// "http://127.0.0.1:6161/"); `mode` is "spawned" (our child) or
    /// "external" (a cutd that was already running); `ui` is false when the
    /// bundled ui-dist was missing (API up, fallback page stays).
    /// `tools_hint` is "" when ffmpeg + the sidecar are both present, else
    /// the actionable bootstrap text naming exactly what is missing — surfaced
    /// so a cold install is never silently degraded.
    Wired {
        url: String,
        mode: &'static str,
        ui: bool,
        tools_hint: String,
        engine_version: String,
    },
    /// Engine not reachable. `reason` is a single honest, user-surfaceable
    /// sentence (binary missing, port race lost, early exit + log path…).
    Unwired { reason: String },
}

/// Managed wrapper around [`EngineState`]. Starts `Unwired` with a generic
/// reason until the setup hook resolves the real outcome.
struct EngineStatus(Mutex<EngineState>);

// Native file picking is done from the UI via the dialog plugin's JS
// `open()`/`save()` commands, NOT a custom app command. The UI runs at the
// engine's remote loopback origin where app-command IPC is ACL-denied. Because
// the engine can move off 6161, setup grants the minimum dialog/event
// permissions to the one validated origin it actually selected. A static
// capability would either break fallback ports or over-grant every loopback
// service.

/// Report whether the desktop shell wired the engine (and on which URL), so
/// the webview / fallback page / e2e can show an honest status without
/// re-probing. Returns one of:
///   * `{ "wired": true, "url": "http://127.0.0.1:6161/", "mode": "spawned",
///        "ui": true }`
///   * `{ "wired": false, "reason": "engine unavailable: …" }`
#[tauri::command]
fn engine_status(state: tauri::State<'_, EngineStatus>) -> serde_json::Value {
    if previous_engine::waiting() {
        return serde_json::json!({"wired": false, "waiting_for_previous_recording": true});
    }
    match &*state.0.lock().unwrap() {
        EngineState::Wired {
            url,
            mode,
            ui,
            tools_hint,
            engine_version,
        } => {
            serde_json::json!({
                "wired": true, "url": url, "mode": mode, "ui": ui,
                "shell_version": env!("CARGO_PKG_VERSION"),
                "engine_version": engine_version,
                // "" ⇒ all deps present; non-empty ⇒ show the bootstrap card.
                "tools_hint": tools_hint,
            })
        }
        EngineState::Unwired { reason } => {
            serde_json::json!({ "wired": false, "reason": reason })
        }
    }
}

/// Reveal one file-manager entry for an asset that is still registered in the
/// live cutd project. The renderer can name only `asset_id`; it cannot provide
/// a path, URL, receipt path, or command. The shell independently re-reads the
/// authoritative project snapshot before the platform-specific reveal.
#[tauri::command]
async fn reveal_registered_source(
    window: tauri::WebviewWindow,
    asset_id: String,
    state: tauri::State<'_, EngineStatus>,
) -> Result<source_reveal::SourceRevealReply, String> {
    let (url, owned) = match &*state.0.lock().unwrap() {
        EngineState::Wired { url, mode, .. } => (url.clone(), *mode == "spawned"),
        EngineState::Unwired { .. } => {
            return Ok(source_reveal::SourceRevealReply::refused(
                "The desktop engine is not available to resolve this source",
            ))
        }
    };
    let endpoint = match reveal_engine_endpoint(window.app_handle(), &url, owned) {
        Ok(endpoint) => endpoint,
        Err(message) => return Ok(source_reveal::SourceRevealReply::refused(message)),
    };
    Ok(tauri::async_runtime::spawn_blocking(move || {
        reveal_registered_source_blocking(url, asset_id, endpoint.as_ref())
    })
    .await
    .unwrap_or_else(|_| {
        source_reveal::SourceRevealReply::refused(
            "The desktop shell could not reveal the registered source",
        )
    }))
}

fn reveal_engine_endpoint(
    app: &tauri::AppHandle,
    url: &str,
    owned: bool,
) -> Result<Option<close_guard::OwnedEngineEndpoint>, &'static str> {
    if !owned {
        return Ok(None);
    }
    let origin = validated_engine_origin(url).ok();
    let endpoint = close_guard::owned_engine_addr(app);
    match (origin, endpoint) {
        (Some(origin), Some(endpoint))
            if origin.trim_start_matches("http://")
                == close_guard::EngineEndpoint::address(&endpoint) =>
        {
            Ok(Some(endpoint))
        }
        _ => Err("The desktop engine's private connection is unavailable"),
    }
}

/// Open the current default export folder or the folder of one named render.
/// The webview supplies a receipt id only; cutd supplies every path.
#[tauri::command]
async fn reveal_export_folder(
    window: tauri::WebviewWindow,
    render_id: Option<String>,
    state: tauri::State<'_, EngineStatus>,
) -> Result<export_reveal::ExportRevealReply, String> {
    let (url, owned) = match &*state.0.lock().unwrap() {
        EngineState::Wired { url, mode, .. } => (url.clone(), *mode == "spawned"),
        EngineState::Unwired { .. } => {
            return Ok(export_reveal::ExportRevealReply::refused(
                "Cut is not connected. Reopen Cut, then try Open folder again.",
            ))
        }
    };
    let endpoint = match reveal_engine_endpoint(window.app_handle(), &url, owned) {
        Ok(endpoint) => endpoint,
        Err(message) => return Ok(export_reveal::ExportRevealReply::refused(message)),
    };
    Ok(tauri::async_runtime::spawn_blocking(move || {
        export_reveal::reveal_export_folder_blocking(url, render_id, endpoint.as_ref())
    })
    .await
    .unwrap_or_else(|_| {
        export_reveal::ExportRevealReply::refused(
            "Cut could not open the export folder. Try again.",
        )
    }))
}

/// Open only shell-owned About destinations in the OS default browser. The
/// engine-served UI can name a destination and release version, never a URL,
/// path, browser executable, or command line.
#[tauri::command]
fn open_about_link(
    destination: about_links::AboutDestination,
    version: Option<String>,
) -> Result<(), String> {
    let url = about_links::destination_url(destination, version.as_deref())?;
    tauri_plugin_opener::open_url(&url, None::<&str>)
        .map_err(|error| format!("The default browser could not open this link: {error}"))
}

/// Blocking half of the identity-only reveal. It is intentionally separate
/// from the Tauri command so loopback I/O, filesystem metadata, and the OS
/// process spawn never occupy the webview command executor.
fn reveal_registered_source_blocking(
    url: String,
    asset_id: String,
    endpoint: Option<&close_guard::OwnedEngineEndpoint>,
) -> source_reveal::SourceRevealReply {
    let origin = match validated_engine_origin(&url) {
        Ok(origin) => origin,
        Err(_) => {
            return source_reveal::SourceRevealReply::refused(
                "The desktop engine is not available to resolve this source",
            )
        }
    };
    let addr = origin.trim_start_matches("http://");
    let raw = match http_post_json(addr, "/api/verb/project.state", "{}", endpoint) {
        Ok(raw) => raw,
        Err(_) => {
            return source_reveal::SourceRevealReply::refused(
                "The desktop engine could not resolve the registered source",
            )
        }
    };
    let envelope: serde_json::Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(_) => {
            return source_reveal::SourceRevealReply::refused(
                "The desktop engine returned an invalid source response",
            )
        }
    };
    let Some(project) = envelope.get("result") else {
        return source_reveal::SourceRevealReply::refused(
            "Open a project with the registered source before revealing its file",
        );
    };
    source_reveal::reveal_registered_source(project, &asset_id)
}

const MAX_HTTP_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

/// Minimal blocking loopback HTTP/1.1 GET — the same no-dependency pattern as
/// cutd's own httpc.rs (Connection: close, read to EOF; axum honors it), with
/// an overall deadline and response byte cap so a slow-drip or unbounded
/// listener cannot hold startup.
/// Returns the raw response (headers + body) or Err on connect/io/limit failure.
fn http_get(addr: &str, path: &str, timeout: Duration) -> Result<String, String> {
    http_get_with_options(
        addr,
        path,
        timeout,
        TcpStream::set_write_timeout,
        TcpStream::set_read_timeout,
    )
}

fn http_get_with_options(
    addr: &str,
    path: &str,
    timeout: Duration,
    set_write: impl Fn(&TcpStream, Option<Duration>) -> std::io::Result<()>,
    set_read: impl Fn(&TcpStream, Option<Duration>) -> std::io::Result<()>,
) -> Result<String, String> {
    let deadline = Instant::now() + timeout;
    let sock_addr: std::net::SocketAddr =
        addr.parse().map_err(|e| format!("bad addr {addr}: {e}"))?;
    let mut stream = TcpStream::connect_timeout(&sock_addr, timeout).map_err(|e| e.to_string())?;
    if stream.peer_addr().map_err(|e| e.to_string())? != sock_addr {
        return Err("Cut could not verify its engine connection.".into());
    }
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| "HTTP GET timed out".to_string())?;
    set_write(&stream, Some(remaining.max(Duration::from_millis(1)))).map_err(|e| e.to_string())?;
    let req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(req.as_bytes())
        .map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| "HTTP GET timed out".to_string())?;
        // Never pass a sub-millisecond Duration on Windows where 0ms means infinite.
        set_read(&stream, Some(remaining.max(Duration::from_millis(1))))
            .map_err(|e| e.to_string())?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buf.len().saturating_add(n) > MAX_HTTP_RESPONSE_BYTES {
                    return Err("HTTP response exceeded size limit".to_string());
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err.to_string()),
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Blocking loopback POST for a desktop-only, read-only project-state lookup.
/// The caller already validates `addr` from the shell-owned engine URL; the
/// function deliberately returns response bytes only to the native shell.
fn http_post_json(
    addr: &str,
    path: &str,
    body: &str,
    endpoint: Option<&close_guard::OwnedEngineEndpoint>,
) -> Result<String, String> {
    let sock_addr: std::net::SocketAddr = addr.parse().map_err(|e| format!("bad addr: {e}"))?;
    let mut stream = TcpStream::connect_timeout(&sock_addr, Duration::from_secs(3))
        .map_err(|e| e.to_string())?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let authorization = if let Some(endpoint) = endpoint {
        if close_guard::EngineEndpoint::address(endpoint) != addr {
            return Err("private editor address changed".into());
        }
        let credential = close_guard::EngineEndpoint::credential(endpoint)
            .ok()
            .flatten()
            .ok_or("private editor connection is unavailable")?;
        format!("Authorization: Bearer {credential}\r\n")
    } else {
        String::new()
    };
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\n{authorization}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len(),
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| e.to_string())?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw).map_err(|e| e.to_string())?;
    if http_status(&raw) != Some(200) {
        return Err("project state was unavailable".to_string());
    }
    raw.split_once("\r\n\r\n")
        .map(|(_, body)| body.to_string())
        .ok_or_else(|| "project state response was malformed".to_string())
}

enum CutdProbe {
    Cutd,
    OtherHttp,
    Unreachable,
}

fn probe_cutd(addr: &str) -> CutdProbe {
    match http_get(addr, "/api/verbs", Duration::from_millis(1500)) {
        Ok(raw) if raw.contains("project.state") => CutdProbe::Cutd,
        Ok(_) => CutdProbe::OtherHttp,
        Err(_) => CutdProbe::Unreachable,
    }
}

#[cfg(test)]
fn child_answers_at(addr: &str, pid: u32, expected_instance: &str) -> engine_port::ChildProbe {
    let Ok(raw) = http_get(addr, "/api/agent", Duration::from_millis(1500)) else {
        return engine_port::ChildProbe::NotYet;
    };
    engine_port::verify_spawned_child_response(
        &raw,
        pid,
        expected_instance,
        env!("CARGO_PKG_VERSION"),
    )
}

fn http_status(raw: &str) -> Option<u16> {
    raw.lines().next()?.split_whitespace().nth(1)?.parse().ok()
}

fn response_looks_like_shellx_ui(raw: &str) -> bool {
    if http_status(raw) != Some(200) {
        return false;
    }
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((raw, ""));
    let head = head.to_ascii_lowercase();
    let body = body.to_ascii_lowercase();
    head.contains("content-type: text/html")
        && body.contains("<!doctype html")
        && (body.contains("id=\"root\"") || body.contains("shellx cut"))
}

fn cutd_serves_ui(addr: &str) -> bool {
    matches!(http_get(addr, "/", Duration::from_millis(1500)),
             Ok(raw) if response_looks_like_shellx_ui(&raw))
}

/// Locate the cutd binary. Resolution order:
///   1. SHELLX_CUT_CUTD env var (explicit override for unusual setups / dev);
///   2. next to the shell executable — where Tauri's externalBin bundling
///      places it in an installed app (cutd.exe beside shellx-cut.exe);
///   3. bare "cutd" → PATH lookup (dev convenience; a missing binary then
///      surfaces as an honest spawn error).
fn cutd_program() -> PathBuf {
    if let Ok(p) = std::env::var("SHELLX_CUT_CUTD") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    let name = if cfg!(windows) { "cutd.exe" } else { "cutd" };
    if let Ok(me) = std::env::current_exe() {
        if let Some(dir) = me.parent() {
            let beside = dir.join(name);
            if beside.exists() {
                return beside;
            }
        }
    }
    PathBuf::from(name)
}

/// Decide where the engine should live. See PORT POLICY in the header.
/// Returns `(addr, reuse)`: `reuse == true` means a cutd is ALREADY serving
/// there and we must not spawn (nor later kill) anything. When `reuse == false`,
/// the shell reserves the chosen public socket through the lifetime of the
/// capability. Only proved upstream connections receive requests.
fn pick_engine_addr_for(default_addr: &str) -> Result<(String, bool), String> {
    loop {
        match probe_cutd(default_addr) {
            CutdProbe::Cutd => match engine_adoption::verify_external_engine(default_addr) {
                engine_adoption::AdoptionVerdict::Verified { raw, .. } => {
                    if previous_engine::wait_if_orphaned(&raw)? {
                        continue;
                    }
                    return Ok((default_addr.to_string(), true));
                }
                engine_adoption::AdoptionVerdict::Rejected(reason) => return Err(reason),
                engine_adoption::AdoptionVerdict::Unverified => {
                    return Ok(("127.0.0.1:0".into(), false))
                }
            },
            CutdProbe::OtherHttp => return Ok(("127.0.0.1:0".to_string(), false)),
            // Nothing answered HTTP. A socket may still hold the port (it can
            // reset the probe): never hand a busy port to the engine as the
            // first choice. The check binds without listen(), see engine_port.
            CutdProbe::Unreachable => {
                if engine_port::addr_is_busy_without_listening(default_addr) {
                    return Ok(("127.0.0.1:0".to_string(), false));
                }
                return Ok((default_addr.to_string(), false));
            }
        }
    }
}

fn pick_engine_addr() -> Result<(String, bool), String> {
    if let Some(addr) = editor_origin::pinned_address() {
        // Restart never adopts a different process or releases the old grant.
        return Ok((addr, false));
    }
    if let Some(recorded) = engine_stop::recorded_addr() {
        validated_engine_origin(&format!("http://{recorded}/"))?;
        // A stopped shell no longer has a public socket. Its child may
        // still be saving. Only the private transport can prove that fact.
        if engine_adoption::read_adoption_record(&recorded)
            .is_some_and(|record| record.upstream != recorded)
        {
            match engine_adoption::verify_external_engine(&recorded) {
                engine_adoption::AdoptionVerdict::Verified { raw, .. } => {
                    previous_engine::wait_if_orphaned(&raw)?;
                }
                engine_adoption::AdoptionVerdict::Rejected(reason) => return Err(reason),
                engine_adoption::AdoptionVerdict::Unverified => {}
            }
        } else {
            let (selected, reuse) = pick_engine_addr_for(&recorded)?;
            if reuse || recorded == ENGINE_DEFAULT_ADDR {
                return Ok((selected, reuse));
            }
        }
    }
    // Binding the shell socket is authoritative, even if a port was taken
    // between selection and launch. No record means there is nothing to adopt.
    Ok((ENGINE_DEFAULT_ADDR.to_owned(), false))
}

/// `(child, url, ui_present, engine_version, foreground_region_bridge)`.
type SpawnedEngine = (
    Option<Child>,
    String,
    bool,
    String,
    Option<foreground_region_bridge::ForegroundRegionBridge>,
);

/// Spawn (or adopt) the cutd engine and wait until it answers.
///
/// Returns `(child, url, ui_present)` — `child` is `None` when an external
/// cutd was reused. `Err(reason)` on ANY failure (no free port, binary
/// missing, child exited early, ready-poll timeout) so the caller can keep
/// the fallback page up AND surface the honest reason via `engine_status`.
/// Never panics.
///
/// `tools` is the startup tool resolution: when it found a bundled /
/// app-data ffmpeg or sidecar dir, we EXPORT it to the spawned cutd via the
/// env vars the engine's resolver reads (SHELLX_CUT_FFMPEG_DIR /
/// SHELLX_CUT_SIDECAR_DIR), so the engine + python sidecar find the same tools
/// on a cold install with zero engine-code coupling to the shell.
#[cfg(test)]
static START_PORT_HOOK_ENABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
static START_PORT_HOOK_LISTENER: Mutex<Option<TcpListener>> = Mutex::new(None);

const ENGINE_HOME_BUSY: &str = "Close any other copy of Cut and retry opening this data folder.";
const ENGINE_PORT_COLLISION: &str = "desktop engine port collision";
const ENGINE_HANDOVER_BUSY: &str = "previous desktop engine is changing state";
const ENGINE_PORT_ATTEMPTS: usize = 4;

fn port_notice(url: &str, owned: bool) -> Option<&'static str> {
    (owned && url != "http://127.0.0.1:6161/").then_some(editor_origin::NOTICE)
}

fn retry_busy_home<T>(
    mut start: impl FnMut() -> Result<T, String>,
    mut retry: impl FnMut() -> bool,
) -> Result<T, String> {
    loop {
        match start() {
            Err(message) if message == ENGINE_HOME_BUSY && retry() => continue,
            result => return result,
        }
    }
}

fn retry_engine_start_with_budget<T>(
    budget: Duration,
    mut start: impl FnMut() -> Result<T, String>,
) -> Result<T, String> {
    let deadline = Instant::now() + budget;
    let mut collisions = 0;
    let mut waiting = None;
    loop {
        match start() {
            Err(reason) if reason == ENGINE_HANDOVER_BUSY => {
                waiting.get_or_insert_with(previous_engine::Waiting::begin);
                if Instant::now() >= deadline {
                    return Err("The previous local engine is not responding. Wait for its recording to finish saving, then close this window and open ShellX Cut again. Nothing was stopped or changed.".into());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(reason) if reason == ENGINE_PORT_COLLISION => {
                collisions += 1;
                if collisions >= ENGINE_PORT_ATTEMPTS {
                    return Err("ShellX Cut could not open because its local connection was busy. Close other ShellX Cut windows, then open it again.".to_string());
                }
            }
            result => return result,
        }
    }
}

fn retry_engine_start<T>(start: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    retry_engine_start_with_budget(ENGINE_READY_TIMEOUT, start)
}

fn spawn_engine(
    resource_dir: &std::path::Path,
    tools: &ToolResolution,
    portal_parent_window: Option<&str>,
    controller_placement: Option<&str>,
    identity: &str,
) -> Result<SpawnedEngine, String> {
    retry_engine_start(|| {
        spawn_engine_once(
            resource_dir,
            tools,
            portal_parent_window,
            controller_placement,
            identity,
        )
    })
}

fn spawn_engine_once(
    resource_dir: &std::path::Path,
    tools: &ToolResolution,
    portal_parent_window: Option<&str>,
    controller_placement: Option<&str>,
    identity: &str,
) -> Result<SpawnedEngine, String> {
    // Each platform hands the child only its own placement facts.
    #[cfg(not(target_os = "linux"))]
    let _ = portal_parent_window;
    #[cfg(not(windows))]
    let _ = controller_placement;
    if let Some(reason) = tools.native_runtime.error() {
        return Err(format!(
            "engine unavailable: prepared native runtime rejected: {reason}"
        ));
    }
    if let Some(reason) = tools.pinned_executable_bundle.error() {
        return Err(format!(
            "engine unavailable: pinned executable bundle rejected: {reason}"
        ));
    }
    let (addr, reuse) = pick_engine_addr()?;
    if reuse {
        let ui_present = cutd_serves_ui(&addr);
        let (engine_version, record) = engine_adoption::pin(&addr, None)?;
        let url = editor_origin::install(editor_origin::reserve("127.0.0.1:0")?, record)?;
        eprintln!(
            "[shellx-cut] reusing external cutd v{engine_version} at {addr} (ui: {ui_present})"
        );
        return Ok((None, url, ui_present, engine_version, None));
    }

    // The isolated integration test takes the chosen port at the exact gap.
    #[cfg(test)]
    if START_PORT_HOOK_ENABLED.swap(false, std::sync::atomic::Ordering::SeqCst) {
        let hook_listener =
            TcpListener::bind(&addr).unwrap_or_else(|_| TcpListener::bind("127.0.0.1:0").unwrap());
        *START_PORT_HOOK_LISTENER.lock().unwrap() = Some(hook_listener);
    }

    // A Windows N/KN edition without the Media Feature Pack cannot load the
    // engine; say why here instead of letting the loader show a bare DLL error.
    if let Some(reason) = windows_media_feature::engine_start_blocker() {
        return Err(reason);
    }

    let listener = editor_origin::reserve(&addr)?;
    let addr = listener
        .local_addr()
        .map_err(|_| "Cut could not open the editor connection.")?
        .to_string();
    let program = cutd_program();
    // ui-dist ships as a Tauri resource (bundle.resources). When it is
    // missing (broken package) we still start the engine — API-first,
    // runtime-state invariant — and keep the fallback page with an honest note.
    let ui_dist = resource_dir.join("ui-dist");
    let ui_present = ui_dist.join("index.html").exists();

    // Region selection is a foreground-only native operation. Do not inject
    // bridge material into an API-only `cutd serve --headless` child: it has
    // no foreground UI owner. The desktop retains this state only for a UI
    // child it spawned itself; an adopted engine deliberately cannot join.
    #[cfg(any(target_os = "macos", windows))]
    let mut foreground_region_bridge = if ui_present {
        Some(foreground_region_bridge::ForegroundRegionBridge::for_spawned_child(addr.clone())?)
    } else {
        None
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    let mut foreground_region_bridge: Option<foreground_region_bridge::ForegroundRegionBridge> =
        None;

    // Capture cutd stderr in the user's private log or the explicit attempt
    // home. Run without a log if the checked open fails.
    let log_path = desktop_engine_log_path();
    // Both cutd and the updater append so a successful retry and restart
    // preserve the rejection that preceded them.
    let log_file = log_path
        .as_deref()
        .and_then(|path| open_engine_log_for_launch(path).ok());
    let startup_log = log_file
        .as_ref()
        .and_then(|file| file.metadata().ok())
        .and_then(|metadata| log_path.as_deref().map(|path| (path, metadata.len())));
    let log_location = startup_log
        .map(|(path, _)| path.display().to_string())
        .unwrap_or_else(|| "stderr log unavailable".into());

    let mut cmd = Command::new(&program);
    cmd.arg("serve").arg("--addr").arg("127.0.0.1:0");
    cmd.env("SHELLX_CUT_DESKTOP_PUBLIC_ADDR", &addr);
    cmd.env("SHELLX_CUT_DESKTOP_PORT_RETRY", "1");
    cmd.env("SHELLX_CUT_DESKTOP_PORT_FALLBACK", "1");
    cmd.env_remove("SHELLX_CUT_DESKTOP_RELAY_IDENTITY");
    if let Some(bridge) = &foreground_region_bridge {
        bridge.apply_to_child(&mut cmd);
    }

    // Hand the engine the resolved tool locations. A Runner-pinned pair uses
    // exact per-executable overrides; otherwise this retains the ordinary
    // bundled/app-data directory hand-off and its established fallback ladder.
    tools.apply_engine_tool_overrides(&mut cmd);
    if let Some(sc) = &tools.sidecar_dir {
        cmd.env(tools::ENV_SIDECAR_DIR, sc);
    }
    if let Some(locator) = tools.native_runtime.locator() {
        cmd.env(cut_native_runtime_context::CONTEXT_ENV, locator);
    } else {
        cmd.env_remove(cut_native_runtime_context::CONTEXT_ENV);
    }
    #[cfg(target_os = "linux")]
    if ui_present {
        if let Some(parent_window) = portal_parent_window {
            cmd.env(ENV_PORTAL_PARENT_WINDOW, parent_window);
        }
    }
    #[cfg(windows)]
    {
        // Scrub a parent shell's inherited values. Only this spawned child may
        // receive a conclusion observed by the owning Tauri process; adopted
        // engines do not pass this branch and remain unavailable.
        cmd.env_remove(windows_controller_placement::ENV_CONTROLLER_PLACEMENT);
        cmd.env_remove(windows_controller_placement::ENV_CONTROLLER_PLACEMENT_OWNER);
        if ui_present {
            if let Some(controller_placement) = controller_placement {
                cmd.env(
                    windows_controller_placement::ENV_CONTROLLER_PLACEMENT,
                    controller_placement,
                );
                cmd.env(
                    windows_controller_placement::ENV_CONTROLLER_PLACEMENT_OWNER,
                    windows_controller_placement::PLACEMENT_OWNER,
                );
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        // Only a direct Tauri child may identify its controller windows. An
        // adopted cutd returns before this spawn path and has no marker; scrub
        // inherited values so an external parent cannot become a controller.
        macos_controller_owner::apply_to_spawned_child(&mut cmd, ui_present);
    }
    // A shell that is terminated, crashes or is quit through LaunchServices gets
    // no chance to stop its engine. Give the child a narrow parent-liveness
    // contract on every system so cutd closes itself (removing engine.addr) when
    // this exact desktop process disappears, instead of lingering for the next
    // shell to find.
    cmd.env("SHELLX_CUT_PARENT_PID", std::process::id().to_string());
    let agent_docs_dir = resource_dir.join("agent-docs");
    if agent_docs_dir.join("skill/shellx-cut/SKILL.md").is_file() {
        cmd.env(ENV_AGENT_DOCS_DIR, &agent_docs_dir);
    }
    // The engine picks the best hardware-capable ffmpeg by itself (its own
    // default, the same when a person or an agent starts it), so the shell sets
    // nothing here; a SHELLX_CUT_FFMPEG_AUTO=0 in the shell's own environment
    // still reaches the engine as an opt-out. See cut-media toolpath/selection.rs.

    if ui_present {
        cmd.arg("--ui-dist").arg(&ui_dist);
    } else {
        // No bundle → don't point cutd at a dead path; API-only.
        cmd.arg("--headless");
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::null());
    #[cfg(unix)]
    cmd.stderr(log_file.map(Stdio::from).unwrap_or_else(Stdio::null));

    // Windows: cutd is a console-subsystem binary; spawned from a GUI app it
    // would pop up (and keep open) a console window — the exact trap caught
    // on the installed Canvas app. CREATE_NO_WINDOW keeps the
    // engine a silent background child. No effect on POSIX.
    #[cfg(unix)]
    let started = desktop_identity_pipe::spawn_with_port_pipe(&mut cmd, identity);
    #[cfg(windows)]
    let started =
        windows_identity_pipe::spawn_with_port_pipe(&mut cmd, identity, log_file.as_ref());
    let (mut child, port_reader) = started.map_err(|e| {
        format!(
            "engine unavailable: could not launch cutd at {} ({e})",
            program.display()
        )
    })?;
    if let Some(bridge) = foreground_region_bridge.as_mut() {
        if let Err(reason) = bridge.bind_spawned_child(child.id()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("engine unavailable: {reason}"));
        }
    }

    // Wait for the child to bind its listener and report the actual address
    // plus its unique start instance identity over the private pipe, then
    // verify that exact identity on /api/agent before accepting readiness.
    let deadline = Instant::now() + ENGINE_READY_TIMEOUT;
    let bound_report = engine_port::read_bound_report(
        port_reader,
        &mut child,
        deadline,
        startup_log,
        &log_location,
    )?;
    loop {
        match engine_adoption::pin(&addr, Some((&bound_report, child.id()))) {
            Ok((engine_version, record)) => {
                let url = match editor_origin::install(listener, record) {
                    Ok(url) => url,
                    Err(error) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(error);
                    }
                };
                engine_stop::remember_owned_engine(&addr, &bound_report.instance);
                eprintln!(
                    "[shellx-cut] engine v{engine_version} ready at {url} (ui: {ui_present})"
                );
                return Ok((
                    Some(child),
                    url,
                    ui_present,
                    engine_version,
                    foreground_region_bridge,
                ));
            }
            Err(reason) if reason == ENGINE_HANDOVER_BUSY => {}
            Err(reason) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(reason);
            }
        }
        // Child died (port race lost, bad args, AV kill…)? Report honestly.
        if let Ok(Some(status)) = child.try_wait() {
            if status.code() == Some(75) {
                return Err(ENGINE_PORT_COLLISION.to_string());
            }
            let loader = missing_library_line(startup_log)
                .map(|line| format!(": {line}"))
                .unwrap_or_default();
            return Err(format!(
                "engine unavailable: cutd exited during startup ({status}){loader}; see {}",
                log_location
            ));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "engine unavailable: cutd did not answer on {addr} within {}s; see {}",
                ENGINE_READY_TIMEOUT.as_secs(),
                log_location
            ));
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// Return the exact HTTP origin that may receive the desktop's narrow native
/// picker/event capability. Reject everything except a root URL on numeric
/// IPv4 loopback with an explicit non-zero port. `spawn_engine` constructs this
/// URL itself, but the validator keeps the capability boundary independently
/// fail-closed if that code changes later.
fn validated_engine_origin(url: &str) -> Result<String, String> {
    let parsed: tauri::Url = url
        .parse()
        .map_err(|e| format!("invalid engine URL '{url}': {e}"))?;
    let port = parsed
        .port()
        .filter(|port| *port != 0)
        .ok_or_else(|| format!("engine URL '{url}' has no usable port"))?;
    if parsed.scheme() != "http"
        || parsed.host_str() != Some("127.0.0.1")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(format!(
            "engine URL '{url}' is not an exact root HTTP loopback origin"
        ));
    }
    Ok(format!("http://127.0.0.1:{port}"))
}

#[cfg(target_os = "linux")]
fn linux_portal_parent_window(window: &tauri::WebviewWindow) -> Option<String> {
    use raw_window_handle::HasWindowHandle;

    portal_parent_window_from_raw(
        window.window_handle().ok()?.as_raw(),
        std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
        std::env::var_os("WAYLAND_DISPLAY").is_some(),
    )
}

#[cfg(target_os = "linux")]
fn portal_parent_window_from_raw(
    handle: raw_window_handle::RawWindowHandle,
    session_type: Option<&str>,
    wayland_display: bool,
) -> Option<String> {
    use raw_window_handle::RawWindowHandle;

    // A portal dialog is a native Wayland child under GNOME Wayland. An Xwayland
    // shell window has an X11 XID, but cross-protocol Wayland-child/X11-parent
    // parenting is unsupported. Passing that identifier can leave a ScreenCast
    // Start request unanswered after the user clicks Share. Omit the optional
    // parent in that mixed-session case; a real X11 session keeps its exact XID.
    let wayland_session = match session_type {
        Some(value) if value.eq_ignore_ascii_case("x11") => false,
        Some(value) if value.eq_ignore_ascii_case("wayland") => true,
        _ => wayland_display,
    };
    if wayland_session {
        return None;
    }
    let xid = match handle {
        RawWindowHandle::Xlib(handle) => handle.window,
        RawWindowHandle::Xcb(handle) => u64::from(handle.window.get()),
        _ => return None,
    };
    (xid != 0).then(|| format!("x11:{xid:x}"))
}

/// Install the minimum native capability for the selected engine origin before
/// navigating the main webview. No filesystem, shell, process, updater or
/// global-shortcut commands are exposed to remote content.
fn grant_engine_origin_capability(
    app: &tauri::AppHandle,
    url: &str,
    allow_foreground_region: bool,
) -> Result<(), String> {
    if !editor_origin::owns(url) {
        return Err("Cut could not verify the editor window.".into());
    }
    let origin = validated_engine_origin(url)?;
    let capability = tauri::ipc::CapabilityBuilder::new("engine-remote-selected")
        .local(false)
        .remote(origin)
        .window("main")
        .permission("dialog:allow-open")
        .permission("dialog:allow-save")
        // Destructive confirmations and actionable errors use the dialog
        // module's supported `message` command. Do not rely on its injected
        // window.confirm/window.alert compatibility shim: dialog 2.7.x still
        // invokes removed ask/confirm command names there.
        .permission("dialog:allow-message")
        .permission("core:event:allow-listen")
        .permission("core:event:allow-unlisten")
        // Source-file reveal is a custom identity-only command. It resolves the
        // path inside the shell from current cutd state, then opens the native
        // file manager; the remote webview never receives the raw source path.
        .permission("allow-reveal-registered-source")
        .permission("allow-reveal-export-folder")
        .permission("allow-open-about-link")
        .permission("allow-open-permission-settings")
        .permission("allow-desktop-relay-identity")
        .permission("allow-editor-session")
        .permission("allow-main-view-snapshot")
        // Preview fullscreen fallback for WKWebView/WebKitGTK. The remote UI
        // receives only this window mutation plus the matching read-back; it
        // cannot move, resize, close, hide, or otherwise control the shell.
        .permission("core:window:allow-set-fullscreen")
        .permission("core:window:allow-is-fullscreen");
    let capability = capability
        .permission("allow-update-preferences")
        // Update-state bridge: read the snapshot, request a manual check, or
        // request an install (which still passes through the shell's native
        // confirm). No download/restart/filesystem power is granted directly —
        // the webview can only ask; update_state.rs decides.
        .permission("allow-update-state")
        // The remote origin can query and explicitly enable/disable only the
        // fixed Record F9 GNOME binding. It receives no command, path, socket,
        // or shortcut text input.
        .permission("allow-record-hotkey-control");
    let capability = capability.permission("allow-recording-indicator");
    // A close during a recording is held until the recording is saved, and a
    // close during an export until the person answers; the UI may only
    // acknowledge and finish that hold or answer the question, never close
    // the window.
    let capability = capability.permission("allow-close-guard");
    #[cfg(windows)]
    let capability = capability.permission("allow-request-window-close");
    // The window may ask once which project the app was launched with.
    let capability = capability.permission("allow-launch-project");
    // The connected engine UI may ask the shell to bring the main window to
    // the front (unminimize, show, focus) and read back whether that succeeded.
    let capability = capability.permission("allow-focus-main-window");
    let capability = capability.permission("allow-region-selection-status");
    let capability = if allow_foreground_region {
        // This is granted only to the exact selected engine origin while this
        // shell retains a successfully bound child. An adopted/external cutd
        // never receives even the Tauri command permission.
        #[cfg(target_os = "macos")]
        {
            capability.permission("allow-macos-region-foreground")
        }
        #[cfg(windows)]
        {
            capability.permission("allow-windows-region-foreground")
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            capability
        }
    } else {
        capability
    };
    // The focused native drop test must cross Tauri's real event path, but
    // engine-served production content must never be able to synthesize native
    // events. Every shipping build script rejects `webdriver-test`; only that
    // internal candidate binary receives the extra event-emission permission.
    #[cfg(feature = "webdriver-test")]
    let capability = capability
        .permission("core:event:allow-emit-to")
        // The internal WDIO plugin forwards browser console messages through
        // this command. Without its test-only permission, each forwarded log
        // becomes a page error and poisons the final console-clean gate.
        .permission("wdio:allow-log-frontend");
    app.add_capability(capability)
        .map_err(|e| format!("could not authorize native helpers for '{url}': {e}"))
}

/// Release-URL binding policy for the updater (desktop). The engine-served UI
/// is a REMOTE origin that Tauri denies plugin IPC — so the WHOLE update flow
/// lives in the shell (`update_state.rs`): quiet launch + 6-hourly checks feed
/// the topbar button / Settings > About, and install runs only on explicit
/// user request (native confirm → signature-verified download+install →
/// restart). The plugin verifies the minisign signature against the configured
/// updater public key, so a forged/unsigned artifact is rejected. This
/// comparator separately requires every release URL to name the manifest
/// version; `update_state.rs` then binds the verified bytes to that version
/// with a second signed identity before installing. A Linux DEB/RPM install
/// checks too but never installs (update_install_mode.rs).
#[cfg(desktop)]
fn updater_release_urls_match_version(current: &tauri_plugin_updater::RemoteRelease) -> bool {
    let expected_tag_segment = format!("/v{}/", current.version);
    match &current.data {
        tauri_plugin_updater::RemoteReleaseInner::Dynamic(platform) => {
            platform.url.path().contains(&expected_tag_segment)
        }
        tauri_plugin_updater::RemoteReleaseInner::Static { platforms } => {
            !platforms.is_empty()
                && platforms
                    .values()
                    .all(|platform| platform.url.path().contains(&expected_tag_segment))
        }
    }
}

/// The one CLI question the desktop shell answers by itself, before any GUI
/// toolkit, window or engine exists: `--version` (and its conventional short
/// form `-V`).
///
/// WHY THIS EXISTS
///   `argv` used to fall straight through into `tauri::Builder::run`, which
///   builds a `tao` event loop, which calls `gtk::init()` on Linux. Both
///   outcomes were wrong:
///     * headless (plain SSH shell, container, package post-install script):
///       `gtk::init()` fails, tao panics at `event_loop.rs:217` with
///       "Failed to initialize gtk backend!", and because `[profile.release]`
///       sets `panic = "abort"` the process dies with SIGABRT.
///     * with a display: no crash, but the FULL editor window opens and the
///       bundled cutd engine starts, and `--version` never returns — so
///       scripts that probe the installed version leak an app + an engine.
///
/// SCOPE — deliberately exact-match only. Anything else (notably a file path a
/// desktop file manager or `xdg-open` passes) falls through to the normal GUI
/// start, so this can never swallow a real launch. `--help` is intentionally
/// NOT claimed: this binary is a GUI shell, not a CLI; the agent/CLI surface is
/// `cutd`, which has its own argument parser.
///
/// WINDOWS NOTE: release builds link with `windows_subsystem = "windows"` and
/// have no attached console, so the printed line is only visible when the
/// process is started from a console that inherits stdout (e.g. a piped run).
/// The exit-without-launching behaviour is identical on every platform.
fn version_answer<I, S>(args: I, version: &str) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter()
        .any(|arg| matches!(arg.as_ref(), "--version" | "-V"))
        .then(|| format!("shellx-cut {version}"))
}

/// Desktop + mobile shared entry. Builds the Tauri app, registers the IPC
/// handlers, and — in the setup hook — starts (or adopts) the cutd engine and
/// points the main window at it. On failure the window keeps the embedded
/// fallback page, which polls `engine_status` and shows the honest reason.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let context = tauri::generate_context!();

    // Answer `--version` from the exact PackageInfo the About panel and the
    // updater report, then return — no GTK, no window, no cutd child. This has
    // to sit before the builder: `Builder::run` is what touches GTK.
    // `std::env::args()` skips argv[0] (the program path itself).
    if record_hotkey::consume_forwarder_invocation(std::env::args_os().skip(1)) {
        return;
    }
    if let Some(line) = version_answer(
        std::env::args().skip(1),
        &context.package_info().version.to_string(),
    ) {
        println!("{line}");
        return;
    }

    #[cfg(windows)]
    let mut context = context;
    #[cfg(windows)]
    let webview_test_data_directory = {
        let browser_args =
            webview2_debug_browser_args(std::env::var(ENV_WEBVIEW2_DEBUG_PORT).ok().as_deref())
                .unwrap_or_else(|reason| panic!("[shellx-cut] {reason}"));
        let data_token =
            webview2_data_token(std::env::var(ENV_WEBVIEW2_DATA_TOKEN).ok().as_deref())
                .unwrap_or_else(|reason| panic!("[shellx-cut] {reason}"));
        let data_directory = data_token.map(|token| {
            webview2_data_directory(
                &token,
                std::env::var_os("SHELLX_CUT_HOME").as_deref(),
                std::env::var_os("LOCALAPPDATA").as_deref(),
            )
            .unwrap_or_else(|reason| panic!("[shellx-cut] {reason}"))
        });
        if browser_args.is_some() || data_directory.is_some() {
            let main_window = context
                .config_mut()
                .app
                .windows
                .iter_mut()
                .find(|window| window.label == "main")
                .expect("ShellX Cut config must contain the main window");
            if let Some(args) = browser_args {
                main_window.additional_browser_args = Some(args);
            }
            if data_directory.is_some() {
                // Tauri 2.11 ignores WindowConfig::data_directory when it
                // converts config into WebviewAttributes. Defer this one
                // window to the setup hook and apply the builder method, which
                // reaches Wry's WebContext reliably.
                main_window.create = false;
            }
        }
        data_directory
    };

    // On X11 without a window manager, growing the display does not resize an
    // existing toplevel. Tests should size Xvfb before launch, resize the
    // window itself, or run a minimal window manager; the shell needs no
    // geometry workaround.
    let builder = tauri::Builder::default();
    // One window per user: a second launch focuses this one and ends
    // (single_instance.rs). Registered first, so it decides before anything
    // else starts.
    let builder = if single_instance::applies() {
        builder.plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
            single_instance::on_second_launch(app, argv, &cwd)
        }))
    } else {
        builder
    };
    let builder = builder.plugin(tauri_plugin_dialog::init());
    #[cfg(windows)]
    let builder = builder.on_page_load(windows_quit::on_page_load);

    // Optional WebDriver support for macOS WKWebView tests. Release packages
    // reject this feature.
    #[cfg(feature = "webdriver-test")]
    let builder = {
        // Keep an unambiguous marker in instrumented binaries. Linux tests use
        // an external driver whose own native port is open,
        // so a closed-port probe cannot distinguish the driver from an embedded
        // server. Shipping binaries must not contain this cfg-gated marker.
        eprintln!("{WEBDRIVER_TEST_BUILD_MARKER}");
        builder
            .plugin(tauri_plugin_wdio_webdriver::init())
            .plugin(tauri_plugin_wdio::init())
    };

    let builder = builder
        .manage(EngineProcess(Mutex::new(None)))
        .manage(DesktopRelayIdentity(Mutex::new(None)))
        .manage(EngineStatus(Mutex::new(EngineState::Unwired {
            reason: "engine unavailable: starting up".to_string(),
        })))
        .manage(ForegroundRegionBridgeState(Mutex::new(None)))
        .manage(record_hotkey::RecordHotkeyState::default())
        .manage(record_indicator::RecordIndicatorState::default())
        .manage(close_guard::CloseGuardState::default())
        .manage(quit_question::QuitQuestionState::default())
        .manage(single_instance::LaunchProject::default())
        // Update-state service: the snapshot the topbar button + Settings>About
        // read over the bridge. Seeded with the installed version; the setup
        // hook spawns the automatic (launch + 6-hourly) check driver.
        .manage(update_state::UpdateService::new(
            context.package_info().version.to_string(),
        ))
        .invoke_handler(tauri::generate_handler![
            engine_status,
            desktop_relay_identity,
            editor_session::editor_session,
            snapshot::main_view_snapshot,
            reveal_registered_source,
            reveal_export_folder,
            open_about_link,
            permission_steps::open_permission_settings,
            region_selection_commands::get_region_selection_capability,
            region_selection_commands::choose_region_selection,
            region_selection_commands::adjust_region_selection,
            region_selection_commands::cancel_region_selection,
            update_settings::get_update_preferences,
            update_settings::set_update_preferences,
            update_state::get_update_state,
            update_state::update_check_now,
            update_state::update_install_now,
            record_hotkey::get_record_hotkey_capability,
            record_hotkey::enable_gnome_record_hotkey,
            record_hotkey::disable_gnome_record_hotkey,
            record_indicator::begin_recording_indicator,
            record_indicator::end_recording_indicator,
            close_guard::acknowledge_close_request,
            close_guard::finish_close_request,
            quit_question::acknowledge_quit_question,
            quit_question::answer_quit_question,
            single_instance::take_launch_project,
            single_instance::focus_main_window,
            #[cfg(windows)]
            windows_quit::request_window_close,
        ])
        .setup(move |app| {
            engine_log::legacy::cleanup();
            // macOS: the menu's Quit, Cmd+Q, Dock Quit, an Apple Event quit and
            // logout ask the close guard first, as closing the window does.
            #[cfg(target_os = "macos")]
            macos_quit_hook::install(app.handle());
            // The first window fits the screen it opens on, and the project a
            // launch named is kept for the window to open.
            if let Some(window) = app.get_webview_window("main") {
                window_fit::fit_to_work_area(&window);
            }
            single_instance::remember_launch_project(app.handle());
            #[cfg(windows)]
            if let Some(data_directory) = &webview_test_data_directory {
                let main_config = app
                    .config()
                    .app
                    .windows
                    .iter()
                    .find(|window| window.label == "main")
                    .expect("ShellX Cut config must contain the main window");
                tauri::WebviewWindowBuilder::from_config(app.handle(), main_config)?
                    .data_directory(data_directory.clone())
                    .build()?;
            }

            record_indicator::reset(app.handle());

            // Bundled resources (ui-dist). In `tauri dev` this resolves into
            // the dev resource layout; in a packaged build it is the platform
            // resource dir populated from bundle.resources.
            let resource_dir = app
                .path()
                .resource_dir()
                .unwrap_or_else(|_| PathBuf::from("."));

            // resolve the heavy external tools FIRST — cutd.exe sits beside
            // the shell exe, and bundled ffmpeg/perception dirs sit beside that.
            let exe_dir = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
                .unwrap_or_else(|| PathBuf::from("."));
            let tool_res = ToolResolution::detect_with_resources(&exe_dir, &resource_dir);
            let tools_hint = tool_res.bootstrap_hint();
            // `source` names the ladder rung that satisfied detection (env /
            // manual-override / bundled-or-appdata / system-dir / path /
            // missing) so a QA log line is auditable without guessing.
            eprintln!(
                "[shellx-cut] tools: ffmpeg_ok={} (source={} dir={:?}) sidecar_ok={} (dir={:?})",
                tool_res.ffmpeg_ok,
                tool_res.ffmpeg_source,
                tool_res.ffmpeg_dir,
                tool_res.sidecar_ok,
                tool_res.sidecar_dir
            );
            // also write the resolution to an app-data file. The real UI is
            // served by cutd (a remote origin), where Tauri 2 blocks custom-
            // command IPC, so this file is the runtime record of which tools
            // the installed app resolved.
            if let Some(p) = tool_res.write_doctor_file() {
                eprintln!("[shellx-cut] tools-doctor written to {}", p.display());
            }

            #[cfg(target_os = "linux")]
            let portal_parent_window = app
                .get_webview_window("main")
                .and_then(|window| linux_portal_parent_window(&window));
            #[cfg(not(target_os = "linux"))]
            let portal_parent_window: Option<String> = None;

            #[cfg(windows)]
            let controller_placement = app
                .get_webview_window("main")
                .and_then(|window| windows_controller_placement::observe(&window));
            #[cfg(not(windows))]
            let controller_placement: Option<&str> = None;

            let desktop_identity = new_desktop_relay_identity()?;
            let startup_app = app.handle().clone();
            let controller_placement = controller_placement.map(str::to_owned);
            let startup = std::thread::Builder::new().name("engine-startup".into()).spawn(move || {
                let app = startup_app;
                use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
                let start = || spawn_engine(
                    &resource_dir, &tool_res, portal_parent_window.as_deref(),
                    controller_placement.as_deref(), &desktop_identity,
                );
                let result = retry_busy_home(start, || {
                    app.dialog().message(ENGINE_HOME_BUSY).title("ShellX Cut")
                        .buttons(MessageDialogButtons::OkCustom("Retry".into())).blocking_show()
                });
                match result {
                    Ok((mut child, url, ui, engine_version, foreground_region_bridge)) => {
                        let mode = if child.is_some() {
                            "spawned"
                        } else {
                            "external"
                        };
                        let allow_foreground_region = foreground_region_bridge.is_some();
                        let pre_grant_check = if let Some(owned) = child.as_mut() {
                            match owned.try_wait() {
                                Ok(None) => Ok(()),
                                Ok(Some(status)) => Err(format!(
                                    "engine unavailable: cutd exited before window navigation ({status})"
                                )),
                                Err(error) => Err(format!("engine unavailable: {error}")),
                            }
                        } else {
                            Ok(())
                        };
                        let capability = pre_grant_check.and_then(|()| {
                            if ui {
                                grant_engine_origin_capability(&app, &url, allow_foreground_region)
                            } else {
                                Ok(())
                            }
                        }).and_then(|_| {
                            if mode == "spawned" && ui {
                                let index = resource_dir.join("ui-dist/index.html");
                                ui_navigation::navigation_url(&url, &index, false).map(Some)
                            } else {
                                Ok(None)
                            }
                        });
                        match capability {
                            Ok(owned_page) => {
                                if let Some(notice) = port_notice(&url, child.is_some()) {
                                    app.dialog().message(notice).title("ShellX Cut").show(|_| {});
                                }
                                let child_id = child.as_ref().map(Child::id);
                                *app.state::<EngineProcess>().0.lock().unwrap() = child;
                                *app.state::<ForegroundRegionBridgeState>().0.lock().unwrap() =
                                    foreground_region_bridge;
                                *app.state::<DesktopRelayIdentity>().0.lock().unwrap() =
                                    owned_page.as_ref().zip(child_id).map(|(page, child_id)| OwnedEngineIdentity {
                                        root: desktop_identity,
                                        page: page.clone(),
                                        child_id,
                                    });
                                *app.state::<EngineStatus>().0.lock().unwrap() = EngineState::Wired {
                                    url: url.clone(),
                                    mode,
                                    ui,
                                    tools_hint: tools_hint.clone(),
                                    engine_version,
                                };
                                if mode == "spawned" {
                                    let restart = EngineRestart {
                                        resource_dir: resource_dir.clone(),
                                        tools: tool_res.clone(),
                                        portal_parent_window: portal_parent_window.clone(),
                                        controller_placement: controller_placement.clone(),
                                        url: url.clone(),
                                        tools_hint: tools_hint.clone(),
                                    };
                                    engine_watch::start(
                                        app.clone(),
                                        look_at_owned_engine,
                                        move |app| restart_owned_engine(app, &restart),
                                    );
                                }

                                // Navigate only after the selected origin has its
                                // exact capability. Without a UI bundle we stay on
                                // the fallback page, which reports the API-only
                                // wired state.
                                if ui {
                                    if let Some(win) = app.get_webview_window("main") {
                                        let index = resource_dir.join("ui-dist/index.html");
                                        let page = owned_page.clone().map(Ok).unwrap_or_else(||
                                            ui_navigation::navigation_url(&url, &index, mode == "external"));
                                        match page {
                                            Ok(parsed) => {
                                                if let Err(error) = win.navigate(parsed) {
                                                    *app.state::<EngineStatus>().0.lock().unwrap() = EngineState::Unwired {
                                                        reason: format!("The editor could not open: {error}. Close this window and open ShellX Cut again."),
                                                    };
                                                }
                                            }
                                            Err(reason) => {
                                                *app.state::<EngineStatus>().0.lock().unwrap() = EngineState::Unwired {
                                                    reason: format!("The editor could not open: {reason}. Close this window and open ShellX Cut again."),
                                                };
                                            }
                                        }
                                    }
                                }
                            }
                            Err(reason) => {
                                if let Some(mut owned) = child.take() {
                                    let _ = owned.kill();
                                    let _ = owned.wait();
                                }
                                eprintln!("[shellx-cut] {reason} — staying on fallback page");
                                *app.state::<EngineStatus>().0.lock().unwrap() =
                                    EngineState::Unwired { reason };
                            }
                        }
                    }
                    Err(reason) => {
                        eprintln!("[shellx-cut] {reason} — staying on fallback page");
                        *app.state::<EngineStatus>().0.lock().unwrap() =
                            EngineState::Unwired { reason };
                    }
                }

            });
            if let Err(error) = startup {
                *app.state::<EngineStatus>().0.lock().unwrap() = EngineState::Unwired {
                    reason: format!("The engine could not be started: {error}. Close this window and open ShellX Cut again."),
                };
            }

            // Desktop auto-updater: register the plugin + start the QUIET
            // automatic check driver (launch check + a 6-hourly re-check while
            // the app stays open, both preference-gated — update_state.rs).
            // Lives shell-side so the engine-served remote UI never needs
            // update/restart IPC grants; results surface as the topbar update
            // button + Settings > About, never a startup dialog. Safe to run
            // regardless of engine state — it touches only the release feed.
            #[cfg(desktop)]
            {
                let handle = app.handle().clone();
                let _ = handle.plugin(
                    updater_key_transition::plugin_builder()
                        .default_version_comparator(|installed, release| {
                            release.version > installed
                                && updater_release_urls_match_version(&release)
                        })
                        .build(),
                );
                let check_handle = handle.clone();
                tauri::async_runtime::spawn(async move {
                    update_state::run_automatic_checks(check_handle).await;
                });
            }

            // Global Record F9. macOS/Windows use the native plugin. GNOME
            // Wayland attempts its exact owned custom keybinding at startup
            // unless the user explicitly disabled it. The supported portal
            // backend is absent and GNOME Shell's private accelerator API
            // rejects normal apps. Focused-window F9 remains independent.
            #[cfg(desktop)]
            {
                if record_hotkey::use_gnome_wayland_fallback() {
                    record_hotkey::configure_on_startup(app.handle());
                } else {
                    use tauri_plugin_global_shortcut::{
                        Code, GlobalShortcutExt, Shortcut, ShortcutState,
                    };
                    let record_hotkey = Shortcut::new(None, Code::F9);
                    let plugin = tauri_plugin_global_shortcut::Builder::new()
                        .with_handler(move |app, shortcut, event| {
                            if shortcut == &record_hotkey && event.state() == ShortcutState::Pressed
                            {
                                let _ = app.emit("cut:record-hotkey", ());
                            }
                        })
                        .build();
                    let outcome = app
                        .handle()
                        .plugin(plugin)
                        .map_err(|error| {
                            format!("the global-shortcut plugin failed to start: {error}")
                        })
                        .and_then(|()| {
                            app.global_shortcut()
                                .register(record_hotkey)
                                .map_err(|error| error.to_string())
                        });
                    record_hotkey::publish_native_registration(app.handle(), outcome);
                }
            }

            Ok(())
        })
        // Kill the spawned engine when the window goes away so no orphan cutd
        // lingers. An adopted EXTERNAL server is never stored here, so it is
        // never killed — we don't own it.
        .on_window_event(|window, event| {
            // Never close over a running recording: hold the close until the
            // recording is stopped and saved (close_guard.rs).
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main"
                    && close_guard::on_close_request(window.app_handle(), false)
                        == close_guard::Decision::Hold
                {
                    api.prevent_close();
                }
                return;
            }
            if let tauri::WindowEvent::Destroyed = event {
                if window.label() == "main" {
                    record_indicator::reset(window.app_handle());
                }
                stop_owned_engine(window.app_handle());
            }
        });

    let app = builder
        .build(context)
        .expect("error while building shellx-cut desktop shell");
    app.run(|app_handle, event| {
        // macOS may close the last window through LaunchServices without
        // delivering the window-destroyed callback before the process exits.
        // Reap the exact child at the exit request as well, so a normal Quit
        // never leaves an owned cutd listener behind on 127.0.0.1:6161.
        if let tauri::RunEvent::ExitRequested { api, .. } = &event {
            if close_guard::on_close_request(app_handle, true) == close_guard::Decision::Hold {
                api.prevent_exit();
                return;
            }
        }
        if matches!(event, tauri::RunEvent::ExitRequested { .. }) {
            record_indicator::reset(app_handle);
            record_hotkey::release_runtime(app_handle);
            stop_owned_engine(app_handle);
        }
        if matches!(event, tauri::RunEvent::Exit) {
            // An exit the guard was never asked about (Windows ends the
            // session; macOS terminates without asking): do not cut a running
            // recording off. The engine saves it and stops by itself once this
            // shell is gone.
            close_guard::on_unasked_exit(app_handle);
            record_indicator::reset(app_handle);
            record_hotkey::release_runtime(app_handle);
            stop_owned_engine(app_handle);
        }
    });
}

#[cfg(all(test, desktop))]
mod updater_release_policy_tests {
    use super::*;
    use std::collections::HashMap;

    fn release(version: &str, url: &str) -> tauri_plugin_updater::RemoteRelease {
        tauri_plugin_updater::RemoteRelease {
            version: version.parse().expect("test version"),
            notes: None,
            pub_date: None,
            data: tauri_plugin_updater::RemoteReleaseInner::Static {
                platforms: HashMap::from([(
                    "windows-x86_64".to_string(),
                    tauri_plugin_updater::ReleaseManifestPlatform {
                        url: url.parse().expect("test URL"),
                        signature: "fixture-signature".to_string(),
                    },
                )]),
            },
        }
    }

    #[test]
    fn updater_release_url_must_bind_the_manifest_version() {
        assert!(updater_release_urls_match_version(&release(
            "0.6.105",
            "https://github.com/martinsbrezauckis/shellx-cut/releases/download/v0.6.105/ShellX%20Cut_0.6.105_x64-setup.exe",
        )));
        assert!(!updater_release_urls_match_version(&release(
            "9.9.9",
            "https://github.com/martinsbrezauckis/shellx-cut/releases/download/v0.6.105/ShellX%20Cut_0.6.105_x64-setup.exe",
        )));
    }
}

#[cfg(test)]
mod desktop_relay_identity_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_flag_is_answered_without_starting_the_app() {
        // Both conventional spellings answer, and the answer names the binary
        // plus the exact version string it was handed.
        assert_eq!(
            version_answer(["--version"], "0.6.106").as_deref(),
            Some("shellx-cut 0.6.106"),
        );
        assert_eq!(
            version_answer(["-V"], "0.6.106").as_deref(),
            Some("shellx-cut 0.6.106"),
        );
        // A flag anywhere in argv still answers — argv[0] is skipped by the
        // caller, so only real arguments reach here.
        assert_eq!(
            version_answer(["/tmp/a.cutproj", "--version"], "1.2.3").as_deref(),
            Some("shellx-cut 1.2.3"),
        );
    }

    #[test]
    fn version_flag_never_swallows_a_normal_gui_launch() {
        // No arguments (double-click / .desktop launch) and file-path launches
        // must fall through to the window, as must near-miss spellings.
        for args in [
            vec![],
            vec!["/home/user/Videos/clip.mp4"],
            vec!["--versions"],
            vec!["version"],
            vec!["-v"],
            vec!["--Version"],
        ] {
            assert_eq!(
                version_answer(args.clone(), "0.6.106"),
                None,
                "must not claim {args:?}",
            );
        }
    }

    #[test]
    fn shellx_ui_probe_distinguishes_html_from_headless_api() {
        let ui = "HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\n\r\n<!doctype html><html><body><div id=\"root\"></div></body></html>";
        assert!(response_looks_like_shellx_ui(ui));

        let headless_404 = "HTTP/1.1 404 Not Found\r\ncontent-type: application/json\r\n\r\n{\"error\":\"not found\"}";
        assert!(!response_looks_like_shellx_ui(headless_404));

        let api_json = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\r\n{\"ok\":true}";
        assert!(!response_looks_like_shellx_ui(api_json));
    }

    #[test]
    fn webview2_debug_port_is_narrow_and_preserves_wry_defaults() {
        assert_eq!(webview2_debug_browser_args(None).unwrap(), None);
        let args = webview2_debug_browser_args(Some("9223"))
            .unwrap()
            .expect("valid opt-in should produce arguments");
        assert!(args.contains("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection"));
        assert!(args.contains("--autoplay-policy=no-user-gesture-required"));
        assert!(args.ends_with("--remote-debugging-port=9223"));
    }

    #[test]
    fn webview2_debug_port_rejects_ambient_argument_injection() {
        for invalid in [
            "",
            "0",
            "65536",
            " 9223",
            "9223 ",
            "9223 --disable-web-security",
        ] {
            assert!(
                webview2_debug_browser_args(Some(invalid)).is_err(),
                "must reject {invalid:?}"
            );
        }
    }

    #[test]
    fn webview2_data_token_accepts_only_a_bounded_relative_name() {
        assert_eq!(webview2_data_token(None).unwrap(), None);
        assert_eq!(
            webview2_data_token(Some("ShellXCutFinalAction-20260730"))
                .unwrap()
                .unwrap(),
            "ShellXCutFinalAction-20260730"
        );
        for invalid in [
            "",
            ".",
            "..",
            "profile/subdir",
            r"C:\Temp\profile",
            "profile with spaces",
        ] {
            assert!(
                webview2_data_token(Some(invalid)).is_err(),
                "must reject {invalid:?}"
            );
        }
    }

    #[test]
    fn webview2_test_profile_stays_under_attempt_home_when_user_appdata_is_present() {
        let attempt_home = std::env::current_dir().unwrap();
        let user_appdata = attempt_home.join("different-user-appdata");
        let selected = webview2_data_directory(
            "run_123",
            Some(attempt_home.as_os_str()),
            Some(user_appdata.as_os_str()),
        )
        .unwrap();
        assert_eq!(selected, attempt_home.join("webview2").join("run_123"));
        assert!(!selected.starts_with(user_appdata));
    }

    #[test]
    fn webview2_test_profile_preserves_desktop_fallback_and_rejects_invalid_attempt_home() {
        let appdata = std::env::current_dir().unwrap().join("user-appdata");
        assert_eq!(
            webview2_data_directory("run_123", None, Some(appdata.as_os_str())).unwrap(),
            appdata.join("ShellX Cut WebView Tests").join("run_123")
        );
        assert!(webview2_data_directory("run_123", None, None).is_err());
        for invalid in [
            PathBuf::from(""),
            PathBuf::from("relative/attempt"),
            std::env::current_dir()
                .unwrap()
                .join("missing-attempt-home"),
            std::env::current_dir()
                .unwrap()
                .join("..")
                .join("invalid-attempt-home"),
        ] {
            assert!(
                webview2_data_directory(
                    "run_123",
                    Some(invalid.as_os_str()),
                    Some(appdata.as_os_str()),
                )
                .is_err(),
                "must reject invalid attempt root {invalid:?} without using AppData"
            );
        }
    }

    #[test]
    fn engine_log_uses_attempt_home_without_a_default_folder() {
        let attempt_home = std::env::current_dir().unwrap();
        assert_eq!(
            engine_log::engine_log_path(Some(attempt_home.as_os_str()), None),
            Some(attempt_home.join("shellx-cut-engine.log"))
        );
        assert_eq!(
            engine_log::engine_log_path(
                Some(std::ffi::OsStr::new("relative-home")),
                Some(attempt_home)
            ),
            None
        );
    }

    #[test]
    fn round_two_engine_start_rotates_only_an_oversized_log() {
        let path = std::env::temp_dir().join(format!("cut-log-cap-{}", std::process::id()));
        let mut file = open_engine_log_for_launch(&path).unwrap();
        writeln!(file, "existing rejection").unwrap();
        drop(file);
        let resize = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        resize.set_len(4 * 1024 * 1024).unwrap();

        let file = open_engine_log_for_launch(&path).unwrap();
        drop(file);
        assert!(std::fs::read(&path)
            .unwrap()
            .starts_with(b"existing rejection"));
        resize.set_len(4 * 1024 * 1024 + 1).unwrap();
        drop(resize);

        let mut file = open_engine_log_for_launch(&path).unwrap();
        writeln!(file, "current launch").unwrap();
        drop(file);
        let contents = std::fs::read(&path).unwrap();
        std::fs::remove_file(path.with_extension("log.1")).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            contents.len(),
            b"current launch\n".len(),
            "old log exceeded 4 MiB"
        );
        assert_eq!(contents, b"current launch\n");
    }

    #[cfg(unix)]
    #[test]
    fn round_two_engine_log_cap_never_truncates_a_symlink_target() {
        let dir = std::env::temp_dir().join(format!("cut-log-link-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let target = dir.join("other-file");
        std::fs::File::create(&target)
            .unwrap()
            .set_len(4 * 1024 * 1024 + 1)
            .unwrap();
        let path = dir.join("engine.log");
        std::os::unix::fs::symlink(&target, &path).unwrap();

        let refused = open_engine_log_for_launch(&path).is_err();
        let len = std::fs::metadata(&target).unwrap().len();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(len, 4 * 1024 * 1024 + 1);
        assert!(
            refused,
            "the engine log must be opened without following links"
        );
    }

    #[test]
    fn missing_system_library_is_named_from_the_engine_log() {
        let dir = std::env::temp_dir().join(format!("cut-loader-line-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("engine.log");
        open_engine_log_for_launch(&log).unwrap().write_all(
            b"noise\n/usr/bin/cutd: error while loading shared libraries: libasound.so.2: cannot open shared object file: No such file or directory\n",
        )
        .unwrap();
        assert_eq!(
            missing_library_line(Some((&log, 0))).as_deref(),
            Some("/usr/bin/cutd: error while loading shared libraries: libasound.so.2: cannot open shared object file: No such file or directory")
        );
        let previous_end = std::fs::metadata(&log).unwrap().len();
        let mut file = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        writeln!(file, "ordinary startup failure").unwrap();
        drop(file);
        assert_eq!(missing_library_line(Some((&log, previous_end))), None);
        assert_eq!(missing_library_line(None), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn engine_capability_origin_tracks_the_exact_selected_port() {
        assert_eq!(
            validated_engine_origin("http://127.0.0.1:6161/").unwrap(),
            "http://127.0.0.1:6161"
        );
        assert_eq!(
            validated_engine_origin("http://127.0.0.1:49173/").unwrap(),
            "http://127.0.0.1:49173"
        );
    }

    #[test]
    fn engine_capability_origin_rejects_non_exact_loopback_urls() {
        for url in [
            "https://127.0.0.1:6161/",
            "http://localhost:6161/",
            "http://127.0.0.2:6161/",
            "http://127.0.0.1/",
            "http://127.0.0.1:6161/admin",
            "http://127.0.0.1:6161/?debug=1",
            "http://user@127.0.0.1:6161/",
        ] {
            assert!(validated_engine_origin(url).is_err(), "must reject {url}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn x11_shell_window_becomes_the_exact_portal_parent_only_in_an_x11_session() {
        use raw_window_handle::{RawWindowHandle, XlibWindowHandle};

        assert_eq!(
            portal_parent_window_from_raw(
                RawWindowHandle::Xlib(XlibWindowHandle::new(0x800003)),
                Some("x11"),
                false,
            ),
            Some("x11:800003".to_string())
        );
        assert_eq!(
            portal_parent_window_from_raw(
                RawWindowHandle::Xlib(XlibWindowHandle::new(0)),
                Some("x11"),
                false,
            ),
            None
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn xwayland_shell_does_not_parent_a_wayland_portal_dialog() {
        use raw_window_handle::{RawWindowHandle, XlibWindowHandle};

        assert_eq!(
            portal_parent_window_from_raw(
                RawWindowHandle::Xlib(XlibWindowHandle::new(0x800003)),
                None,
                true,
            ),
            None,
        );
        assert_eq!(
            portal_parent_window_from_raw(
                RawWindowHandle::Xlib(XlibWindowHandle::new(0x800003)),
                Some("wayland"),
                true,
            ),
            None,
        );
    }

    #[test]
    fn chosen_port_taken_before_engine_bind_is_retried() {
        let default = TcpListener::bind("127.0.0.1:0").unwrap();
        let default_addr = default.local_addr().unwrap().to_string();
        let mut attempts = 0;
        let result = retry_engine_start(|| {
            attempts += 1;
            // The listener answers as a non-Cut program on the default port.
            let responder = default.try_clone().unwrap();
            let reply = std::thread::spawn(move || {
                let (mut stream, _) = responder.accept().unwrap();
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request).unwrap();
                stream
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .unwrap();
            });
            let (selected, reuse) = pick_engine_addr_for(&default_addr).unwrap();
            reply.join().unwrap();
            assert!(!reuse);
            assert_ne!(selected, default_addr);
            if attempts == 1 {
                return Err(ENGINE_PORT_COLLISION.to_string());
            }
            TcpListener::bind(&selected).map_err(|error| error.to_string())
        });
        assert!(result.is_ok());
        assert!(attempts >= 2);
    }

    /// Run in a separate test process with SHELLX_CUT_CUTD pointing to the
    /// built server and SHELLX_CUT_HOME to an existing empty private directory.
    #[test]
    #[ignore = "requires a built server and an isolated state directory"]
    fn real_child_retries_when_selected_port_is_taken() {
        assert!(std::env::var_os("SHELLX_CUT_CUTD").is_some());
        let home = PathBuf::from(std::env::var_os("SHELLX_CUT_HOME").expect("isolated state home"));
        assert!(home.is_dir());
        let lookup = tools::ToolLookup::isolated(&home);
        let tools = ToolResolution::detect_with_lookup(&home, &home, &lookup);
        let dist = home.join("ui-dist");
        std::fs::create_dir_all(&dist).unwrap();
        std::fs::write(
            dist.join("index.html"),
            r#"<!doctype html><div id="root">ShellX Cut</div>"#,
        )
        .unwrap();
        START_PORT_HOOK_ENABLED.store(true, std::sync::atomic::Ordering::SeqCst);
        let (child, url, _, _, _) = spawn_engine(&home, &tools, None, None, &"a".repeat(64))
            .expect("the real child must retry and start");
        let mut child = child.expect("the shell must own the child");
        let held = START_PORT_HOOK_LISTENER.lock().unwrap().take().unwrap();
        let taken = format!("http://{}/", held.local_addr().unwrap());
        let other_port = url != taken;
        let editor = validated_engine_origin(&url).unwrap();
        let addr = editor.trim_start_matches("http://");
        let page = cutd_serves_ui(addr);
        let identity = http_get(addr, "/api/agent", Duration::from_secs(5));
        let alive = child.try_wait().unwrap().is_none();
        let _ = child.kill();
        let _ = child.wait();
        assert!(other_port, "the retry must choose another port");
        assert!(editor_origin::owns(&url) && !editor_origin::owns(&taken));
        assert!(port_notice(&url, true).is_some());
        assert!(
            page,
            "the editor must be served through the verified stream"
        );
        assert_eq!(
            update_identity::identity_json(&identity.unwrap()).unwrap()["runtime"]["addr"],
            addr
        );
        assert!(alive, "the owned child must be alive after retry");
    }

    #[test]
    fn readiness_only_accepts_the_started_process() {
        fn answer(pid: u32, expected: u32, instance: &str, expected_instance: &str) -> bool {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap().to_string();
            let instance = instance.to_string();
            let thread = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request).unwrap();
                let body = serde_json::json!({
                    "product": "ShellX Cut",
                    "version": env!("CARGO_PKG_VERSION"),
                    "process_id": pid,
                    "instance": instance,
                })
                .to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
            });
            let accepted = matches!(
                child_answers_at(&addr, expected, expected_instance),
                engine_port::ChildProbe::Ready(_)
            );
            thread.join().unwrap();
            accepted
        }
        assert!(answer(123, 123, "inst-a", "inst-a"));
        assert!(!answer(456, 123, "inst-a", "inst-a"));
        assert!(!answer(123, 123, "inst-b", "inst-a"));
    }

    #[test]
    fn unrelated_start_failure_is_not_retried() {
        let mut attempts = 0;
        let result: Result<(), String> = retry_engine_start(|| {
            attempts += 1;
            Err("startup failed".to_string())
        });
        assert_eq!(attempts, 1);
        assert_eq!(result.unwrap_err(), "startup failed");
    }

    #[test]
    fn repeated_port_collisions_give_a_next_step() {
        let mut attempts = 0;
        let result: Result<(), String> = retry_engine_start(|| {
            attempts += 1;
            Err(ENGINE_PORT_COLLISION.to_string())
        });
        assert_eq!(attempts, ENGINE_PORT_ATTEMPTS);
        let reason = result.unwrap_err();
        assert!(reason.contains("busy"));
        assert!(reason.contains("Close other ShellX Cut windows"));
    }

    #[test]
    fn occupied_non_cutd_default_selects_a_different_loopback_port() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let occupied = listener.local_addr().unwrap().to_string();
        let responder = listener.try_clone().unwrap();
        let reply = std::thread::spawn(move || {
            let (mut stream, _) = responder.accept().unwrap();
            stream
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
        });

        let (selected, reuse) = pick_engine_addr_for(&occupied).unwrap();
        reply.join().unwrap();

        assert!(!reuse, "a non-cutd listener must never be adopted");
        assert_ne!(selected, occupied, "an occupied port requires fallback");
        assert!(
            selected.starts_with("127.0.0.1:"),
            "fallback must remain on numeric loopback"
        );
        assert_eq!(
            selected, "127.0.0.1:0",
            "shell must delegate ephemeral port selection to cutd"
        );
    }

    #[test]
    fn tauri_conf_sets_tight_loopback_csp() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json"))
            .expect("parse tauri.conf.json");
        let csp = conf["app"]["security"]["csp"]
            .as_str()
            .expect("app.security.csp must be a non-null string");
        assert!(csp.contains("default-src 'self'"));
        assert!(csp.contains("script-src 'self'"));
        assert!(csp.contains("object-src 'none'"));
        assert!(csp.contains("base-uri 'self'"));
        assert!(csp.contains("form-action 'self'"));
        assert!(csp.contains("frame-src 'self'"));
        assert!(csp.contains("img-src 'self' data:"));
        assert!(csp.contains("media-src 'self' data:"));
        for token in [
            "ws://127.0.0.1:*",
            "ws://localhost:*",
            "http://127.0.0.1:*",
            "http://localhost:*",
            "ipc:",
            "http://ipc.localhost",
        ] {
            assert!(
                csp.contains(token),
                "CSP missing loopback/IPC source {token}: {csp}"
            );
        }
        // Tauri injects app.security.csp as a <meta> tag on bundled fallback HTML;
        // frame-ancestors belongs in cutd's HTTP Content-Security-Policy header instead.
        assert!(
            !csp.contains("frame-ancestors"),
            "meta-injected tauri.conf.json CSP must omit frame-ancestors: {csp}"
        );
        assert!(!csp.contains("unsafe-eval"));
        assert!(!csp.contains("script-src 'self' 'unsafe-inline'"));
        assert!(!csp.contains("asset:"));
        for directive in csp.split(';').map(str::trim).filter(|d| !d.is_empty()) {
            for part in directive.split_whitespace().skip(1) {
                assert_ne!(part, "*", "wildcard host forbidden in CSP: {csp}");
                assert!(
                    !part.contains("*."),
                    "wildcard subdomain forbidden in CSP: {csp}"
                );
            }
        }
    }

    #[test]
    fn http_get_enforces_overall_deadline_on_slow_drip_listener() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_flag = std::sync::Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req = [0u8; 512];
                let _ = stream.read(&mut req);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 40\r\n\r\n");
                for _ in 0..30 {
                    if stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    if stream.write_all(b"x").is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        });
        let started = Instant::now();
        let result = http_get(&addr, "/api/agent", Duration::from_millis(200));
        let elapsed = started.elapsed();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        thread.join().unwrap();
        assert!(
            result.is_err(),
            "slow-drip listener must time out at the overall deadline"
        );
        assert!(
            elapsed < Duration::from_millis(900),
            "slow-drip listener held http_get too long: {elapsed:?}"
        );
    }

    #[test]
    fn http_get_enforces_response_byte_cap() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let thread = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req = [0u8; 512];
                let _ = stream.read(&mut req);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
                let chunk = vec![b'a'; 64 * 1024];
                for _ in 0..160 {
                    if stream.write_all(&chunk).is_err() {
                        break;
                    }
                }
            }
        });
        let result = http_get(&addr, "/api/verbs", Duration::from_secs(5));
        thread.join().unwrap();
        assert!(
            result.is_err(),
            "unbounded response stream (>8 MiB) must be refused by byte cap"
        );
    }
}

#[cfg(test)]
mod port_choice_tests;
#[cfg(test)]
mod relaunch_tests;
