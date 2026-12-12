//! cutd server entrypoint: serve, MCP stdio, and one-shot verb dispatch.

mod cache_lifecycle;
mod chat;
mod command_line;
mod connection;
mod connection_cli;
mod csp_diagnostic;
mod desktop_identity_pipe;
mod desktop_parent;
mod desktop_port;
mod diarize;
mod dispatch;
mod doctor;
mod dub;
mod engine_lifeline;
mod events;
mod faces;
mod fetch;
mod ffmpeg_settings;
mod framecache;
mod gen;
mod generate;
mod generate_handlers;
#[cfg(test)]
mod generate_rich_tests;
mod http;
mod httpc;
cut_core::isolate_test_process!();
mod jobs;
mod library;
#[cfg(target_os = "linux")]
mod linux_microphone_probe;
mod matte;
mod mcp;
mod media_digest;
mod media_tool_gate;
mod motion_artifact;
mod motion_bridge;
mod motion_discovery;
mod motion_discovery_contract;
mod motion_edit_return;
mod motion_editable_import;
#[allow(dead_code)]
mod motion_generic_consumer;
mod motion_jobs;
mod motion_package;
mod motion_runtime;
mod motion_template_catalog;
#[cfg(test)]
mod motion_test_fixtures;
mod motion_tracking;
mod nest;
mod ocr;
mod output_paths;
mod packaged_resources;
mod panic_log;
mod paste_attributes;
mod perception_setup;
mod picture_checks;
mod plugins;
mod project_copy_source;
mod project_materialization;
mod project_origin;
mod projects_index;
mod provider_runtime;
mod providers;
mod recipes;
mod registry;
mod replace_temporary;
mod request_control;
mod requirements;
mod review_http;
mod schema_validation;
mod screen_record;
mod screen_record_studio;
mod screen_record_studio_camera_timeline;
mod screen_record_studio_journal;
mod server_shutdown;
mod startup_tasks;
mod state;
mod stt_settings;
mod track;
mod transcript_receipt;
mod translate;
mod ui_bridge;
mod userdata;
mod vc_runtime;
mod vissearch;
mod voiceover_timeline_coordinator;
mod voiceover_timeline_owner;
use clap::Parser;
use command_line::{Cli, Command};
use cut_core::{Actor, ActorKind, ProjectStore};
use state::AppState;
use std::path::PathBuf;
fn main() {
    if let Some(code) = cut_connection_auth::run_worker_if_requested() {
        std::process::exit(code);
    }
    desktop_port::exit_after(run_main());
}
fn run_main() -> anyhow::Result<()> {
    ui_bridge::initialize_desktop_identity();
    desktop_port::initialize();
    // Prevent Python sidecars from writing `__pycache__` into signed bundles.
    // Keep this synchronous guard ahead of command parsing, child-environment
    // admission, and construction of the Tokio worker runtime.
    std::env::set_var("PYTHONDONTWRITEBYTECODE", "1");
    // Programs are found only in absolute PATH folders, by us and every child.
    cut_media::toolpath::harden_process_search_path();
    engine_lifeline::run_if_requested();
    let cli = Cli::parse();
    if let Command::Connection { command } = &cli.command {
        return connection_cli::run(*command);
    }
    #[cfg(unix)]
    if let Some(home) = userdata::shellx_cut_home() {
        userdata::create_private_state_home_at(&home)?;
    }
    let writer = matches!(&cli.command, Command::Serve { .. })
        .then(desktop_port::claim_home)
        .transpose()?;
    if let Some(lock) = &writer {
        engine_lifeline::begin(lock);
    }
    screen_record::initialize_private_foreground_region_bridge(matches!(
        &cli.command,
        Command::Serve {
            headless: false,
            ..
        }
    ));
    #[cfg(target_os = "macos")]
    if matches!(&cli.command, Command::Serve { .. }) {
        return run_macos_serve_with_main_run_loop(cli);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    server_shutdown::block_on_bounded(runtime, run(cli))
}
// AVCaptureMovieFileOutput may need the process main run loop while a camera
// worker synchronously stops its session. Only Serve moves its Tokio runtime;
// MCP and Verb retain their original process-main execution path.
#[cfg(target_os = "macos")]
fn run_macos_serve_with_main_run_loop(cli: Cli) -> anyhow::Result<()> {
    use std::ffi::c_void;
    use std::sync::mpsc::{self, TryRecvError};

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRunLoopGetMain() -> *mut c_void;
        fn CFRunLoopWakeUp(run_loop: *mut c_void);
        fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, return_after_source: u8) -> i32;
        static kCFRunLoopDefaultMode: *const c_void;
    }

    let (sender, receiver) = mpsc::sync_channel(1);
    let worker = std::thread::Builder::new()
        .name("cutd-serve-runtime".into())
        .spawn(move || {
            let result = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .map_err(anyhow::Error::from)
                .and_then(|runtime| server_shutdown::block_on_bounded(runtime, run(cli)));
            let _ = sender.send(result);
            unsafe { CFRunLoopWakeUp(CFRunLoopGetMain()) };
        })?;

    loop {
        match receiver.try_recv() {
            Ok(result) => {
                worker
                    .join()
                    .map_err(|_| anyhow::anyhow!("cutd Serve worker panicked"))?;
                return result;
            }
            Err(TryRecvError::Disconnected) => {
                worker
                    .join()
                    .map_err(|_| anyhow::anyhow!("cutd Serve worker panicked"))?;
                anyhow::bail!("cutd Serve worker exited without a result");
            }
            Err(TryRecvError::Empty) => {}
        }
        // A bounded slice keeps the main dispatch queue live and checks worker
        // completion even when no run-loop source wakes it. The worker also
        // wakes the loop immediately on normal completion.
        let status = unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.025, 0) };
        if status == 1 {
            // kCFRunLoopRunFinished: avoid a hot loop when there are no sources.
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    // Log to stderr so MCP stdout stays protocol-clean.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    panic_log::install_panic_hook();
    #[cfg(not(unix))]
    if let Some(home) = userdata::shellx_cut_home() {
        if let Err(error) = userdata::create_private_state_home_at(&home) {
            tracing::warn!(kind = ?error.kind(), "Cut data folder could not be prepared");
        }
    }
    match cli.command {
        Command::Connection { command } => connection_cli::run(command),
        Command::Serve {
            project,
            headless,
            addr,
            ui_dist,
        } => {
            let state = AppState::new();
            if let Some(session) = ui_bridge::editor_session() {
                state.connections.install_editor_session(session)?;
            }
            open_if_given(&state, project).await?;
            let dist = if headless {
                None
            } else {
                Some(packaged_resources::resolve_ui_dist(ui_dist))
            };
            match &dist {
                Some(d) if d.join("index.html").exists() => {
                    tracing::info!("serving UI from {}", d.display())
                }
                Some(d) => tracing::warn!(
                    "UI bundle missing at {} — run scripts/dev.sh to build; API still up",
                    d.display()
                ),
                None => tracing::info!("headless mode — API only"),
            }
            // Stamp the configured bind address onto Doctor reports.
            state.set_addr(&addr).await;
            // Refuse a non-loopback bind by default (server trust boundary).
            // BEFORE opening the socket — the header guard alone is not a network
            // boundary for a non-browser client on an exposed bind.
            if let Err(reason) = http::check_bind_addr(&addr) {
                anyhow::bail!(reason);
            }
            let router = http::build_router(state.clone(), dist);
            let (listener, bound) = desktop_port::bind(&addr).await?;
            let public = desktop_port::public_addr().unwrap_or_else(|| bound.clone());
            state.set_addr(&public).await;
            let shutdown = server_shutdown::wait_for_server_shutdown(state.clone());
            httpc::publish_listener(&public, &bound);
            desktop_port::report_bound(&bound, httpc::instance_id());
            tracing::info!("cutd listening on http://{public}/ (POST /api/verb/{{name}})");
            let startup_doctor = startup_tasks::spawn_post_ui_doctor(state.clone());
            drop(output_paths::spawn_folder_watch(state.events.clone()));
            // An export a kill or power cut stopped left its staging files in
            // exports/; remove them (only the engine's own names) at start.
            let _interrupted_cleanup =
                tokio::task::spawn_blocking(jobs::interrupted::interrupted_after_cleanup);
            let csp_timer = csp_diagnostic::start_timer();
            let service = router.into_make_service_with_connect_info::<http::EngineEndpoint>();
            let result = axum::serve(listener, service)
                .with_graceful_shutdown(shutdown)
                .await;
            csp_timer.abort();
            csp_diagnostic::flush();
            startup_doctor.abort();
            let _ = startup_doctor.await;
            httpc::clear_discovery();
            result?;
            Ok(())
        }
        Command::Mcp {
            project,
            standalone,
        } => {
            // The default proxy serves stdio immediately, even before Cut
            // starts. Each tools/call opens its own proved connection.
            let mode = if standalone {
                if let Some(addr) = httpc::locate() {
                    anyhow::bail!("--standalone refused: Cut is already running at {addr}. Drop --standalone to connect to it.");
                }
                mcp::McpMode::Standalone
            } else {
                mcp::McpMode::Proxy
            };
            let _writer = (mode == mcp::McpMode::Standalone)
                .then(desktop_port::claim_home)
                .transpose()?;
            let state = AppState::new();
            if mode == mcp::McpMode::Standalone {
                open_if_given(&state, project).await?;
            } else if project.is_some() {
                tracing::warn!("--project ignored in proxy mode — the server owns the project");
            }
            mcp::run_stdio(state, mode).await
        }
        Command::Verb {
            name,
            args,
            project,
            standalone,
        } => {
            let args: serde_json::Value = match args {
                Some(s) => serde_json::from_str(&s)
                    .map_err(|e| anyhow::anyhow!("args is not valid JSON: {e}"))?,
                None => serde_json::json!({}),
            };
            // Only explicit standalone commands open their own state.
            // A proxy failure must never turn into a local edit.
            let result_json = if !standalone {
                if project.is_some() {
                    tracing::warn!("--project ignored — verb proxied to the running server");
                }
                httpc::post_verb(&name, &args)
                    .unwrap_or_else(|e| serde_json::json!({"ok": false, "error": e}))
            } else {
                let _writer = desktop_port::claim_home()?;
                let state = AppState::new();
                state.doctor_cache.disable_background_enrichment();
                open_if_given(&state, project).await?;
                let actor = Actor {
                    kind: ActorKind::Agent,
                    name: "cli".into(),
                    via: "cli".into(),
                    request: None,
                };
                serde_json::to_value(dispatch::dispatch(&state, &name, args, actor).await)?
            };
            println!("{}", serde_json::to_string_pretty(&result_json)?);
            // Nonzero exit on verb failure so shell scripts can `set -e`.
            if !result_json
                .get("ok")
                .and_then(|o| o.as_bool())
                .unwrap_or(false)
            {
                std::process::exit(1);
            }
            Ok(())
        }
    }
}

/// Open a project into state when --project was passed (shared by all
/// subcommands). Side effect: attaches the job manager to the project dir.
async fn open_if_given(state: &AppState, project: Option<PathBuf>) -> anyhow::Result<()> {
    if let Some(path) = project {
        let store = ProjectStore::open(&path).map_err(|e| anyhow::anyhow!("{e}"))?;
        screen_record::recovery::startup(&store.dir).map_err(|e| anyhow::anyhow!("{e}"))?;
        state
            .jobs
            .attach_project(&store.dir)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        // Proxies, strips and title movies are checked as at any open.
        dispatch::open_at_start(state, store).await;
    }
    Ok(())
}

#[cfg(test)]
#[path = "main/tests.rs"]
mod tests;
