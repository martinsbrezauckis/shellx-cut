use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

static SCREENSHOT_SEQ: AtomicU64 = AtomicU64::new(0);

fn screenshot_name(prefix: &str) -> String {
    format!(
        "{prefix}_{}_{}.png",
        chrono::Utc::now().timestamp_millis(),
        SCREENSHOT_SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

// ---------------------------------------------------------------------------
// ui.* handlers — WS relay to the connected UI client (ui_bridge.rs)
// ---------------------------------------------------------------------------

/// ui.state{} — selected window's last push, or a plain waiting message.
pub(super) async fn ui_state(state: &AppState) -> Result<VerbResult, CutError> {
    let snapshot = state.ui_bridge.selected_state();
    if snapshot.get("ui_clients").is_none() {
        return Err(no_ui_client());
    }
    Ok(VerbResult::ok(snapshot))
}

/// Shared actionable "no UI connected" error (public verb contract ui.screenshot).
fn no_ui_client() -> CutError {
    CutError::new(
        error_codes::NO_UI_CLIENT,
        "no UI client is connected",
        "ui.* relay verbs need a browser tab running the app, connected over WS",
    )
    .with_requirement("ui_client")
    .with_suggested_action(
        "call system.doctor to read the live loopback address, then open it in a browser (or use render.frame for composed pixels)",
    )
}

/// Build the verb error for a screenshot_result that carried no png_base64.
/// The UI client sends a STRUCTURED failure frame —
/// `error: {code, stage, message, attempts, first_attempt?}` (lib/capture.ts +
/// lib/events.ts, one bounded client-side retry) — so the verb error names the
/// failing capture stage and the human cause instead of an opaque
/// `"[object Event]"` passthrough. Legacy
/// string errors and error-less replies still produce an honest message.
fn screenshot_capture_error(reply: &Value) -> CutError {
    let err = reply.get("error");
    let stage = err
        .and_then(|e| e.get("stage"))
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let message = err
        .and_then(|e| e.get("message"))
        .and_then(|v| v.as_str())
        // Compat: an older UI client sent `error` as a plain string.
        .or_else(|| err.and_then(|e| e.as_str()));
    let attempts = err.and_then(|e| e.get("attempts")).and_then(|v| v.as_u64());
    let (headline, cause) = match message {
        Some(m) => (
            format!("UI screenshot capture failed at stage '{stage}'"),
            match attempts {
                Some(n) => format!("{m} (after {n} attempt(s))"),
                None => m.to_string(),
            },
        ),
        None => (
            "UI client returned no image".to_string(),
            format!("screenshot_result lacked png_base64: {reply}"),
        ),
    };
    CutError::new(error_codes::JOB_FAILED, headline, cause).with_suggested_action(
        "retry ui.screenshot; if it keeps failing, debug.screenshot captures real screen pixels and render.frame composes output frames",
    )
}

fn relay_failure(window: Value, error: CutError) -> VerbResult {
    VerbResult {
        ok: false,
        result: Some(json!({"window": window})),
        op_ids: None,
        warnings: None,
        project_revision: None,
        error: Some(error),
    }
}

fn early_relay_failure(
    refusal: crate::ui_bridge::UiRequestError,
    verb: &str,
) -> Result<VerbResult, CutError> {
    let error = if refusal.error.code == error_codes::NO_UI_CLIENT && verb != "ui.update" {
        no_ui_client()
    } else {
        refusal.error
    };
    if let Some(window) = refusal.window {
        Ok(relay_failure(json!(window), error))
    } else {
        Err(error)
    }
}

/// ui.screenshot{inline?} — ask the UI client to capture its own app root
/// and relay the PNG back (UI contract: a verification PRIMITIVE).
pub(super) async fn ui_screenshot(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {
        #[serde(default)]
        inline: bool,
    }
    let a: Args = parse_args(args)?;
    let reply = match state
        .ui_bridge
        .request_visible(json!({"type": "screenshot_request"}))
        .await
    {
        Ok(reply) => reply,
        Err(refusal) => return early_relay_failure(refusal, "ui.screenshot"),
    };
    let window = reply["window"].clone();
    let outcome: Result<VerbResult, CutError> = async {
        let b64 = reply
            .get("png_base64")
            .and_then(|v| v.as_str())
            .ok_or_else(|| screenshot_capture_error(&reply))?;
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|e| {
                CutError::new(
                error_codes::JOB_FAILED,
                "The screenshot could not be read",
                e.to_string(),
            )
            .with_suggested_action(
                "Try ui.screenshot again; if it still fails, report the problem with its details.",
            )
            })?;
        // Persist next to the project (frames/) or tmp when nothing is open.
        // Inside a project the folder is created only through
        // plain folders and the file is replaced by name, never written in place.
        let name = screenshot_name("ui");
        let path = match project_paths(state).await {
            Ok((dir, _r, _p)) => {
                let frames = crate::output_paths::ensure_plain_project_relative_dir(
                    &dir,
                    Path::new("frames"),
                )?;
                let path = frames.join(&name);
                crate::output_paths::write_output_atomic(&path, &bytes)?;
                path
            }
            Err(_) => {
                let dir = state.screenshot_temp_dir()?;
                let path = dir.join(&name);
                std::fs::write(&path, &bytes)?;
                path
            }
        };
        let mut result = json!({"path": path, "mime": "image/png", "window": reply["window"]});
        if a.inline {
            result["base64"] = json!(b64);
        }
        // UI contract: panels the DOM-capture lib can't render (e.g. <video>) are
        // composited client-side from live pixels and NOTED in the metadata —
        // pass the client's notes through so the caller sees what was composited.
        if let Some(notes) = reply.get("notes") {
            result["notes"] = notes.clone();
        }
        Ok(VerbResult::ok(result))
    }
    .await;
    Ok(match outcome {
        Ok(result) => result,
        Err(error) => relay_failure(window, error),
    })
}

/// debug.screenshot{monitor?, window?, inline?} — SERVER-SIDE screenshot of the actual
/// display via the in-process recorder. Works HEADLESS / regardless of UI-client state,
/// unlike ui.screenshot (which relays to the WebView and fails with no client). Returns
/// {path, width, height, mime} and, when `inline` (default true), the base64 PNG — so an
/// agent can SEE the app, menus and dialogs while driving cutd over the debug API.
pub(super) async fn debug_screenshot(
    state: &AppState,
    args: Value,
) -> Result<VerbResult, CutError> {
    fn default_true() -> bool {
        true
    }
    #[derive(serde::Deserialize, Default)]
    struct Args {
        monitor: Option<u32>,
        window: Option<String>,
        #[serde(default = "default_true")]
        inline: bool,
    }
    let a: Args = parse_args(args)?;
    let dir = state.screenshot_temp_dir()?;
    let path = dir.join(screenshot_name("debug_shot"));
    // The capture backend BLOCKS (and on Linux spins up its own tokio runtime for the XDG
    // portal), so it must run OFF cutd's async runtime — calling it inline panics with
    // "cannot start a runtime from within a runtime" (screen_record.start uses a thread for
    // the same reason). spawn_blocking moves it to the blocking pool.
    let path_c = path.clone();
    let monitor = a.monitor;
    let window = a.window.clone();
    let (w, h) = tokio::task::spawn_blocking(move || {
        crate::screen_record::capture_screenshot_png(&path_c, monitor, window)
    })
    .await
    .map_err(|e| {
        CutError::new(
            error_codes::IO,
            "The screenshot failed unexpectedly",
            e.to_string(),
        )
        .with_suggested_action(
            "Try debug.screenshot again; if it still fails, report the problem with its details.",
        )
    })??;
    let mut result = json!({"path": path, "width": w, "height": h, "mime": "image/png"});
    if a.inline {
        let bytes = std::fs::read(&path).map_err(|e| {
            CutError::new(
                error_codes::IO,
                "The screenshot could not be read",
                e.to_string(),
            )
            .with_suggested_action(format!(
                "Check access to {}, then try debug.screenshot again.",
                path.display()
            ))
        })?;
        use base64::Engine;
        result["png_base64"] = json!(base64::engine::general_purpose::STANDARD.encode(&bytes));
        result["bytes"] = json!(bytes.len());
    }
    Ok(VerbResult::ok(result))
}

fn bounded_ui_message(value: Option<&Value>, fallback: &str) -> String {
    value
        .and_then(Value::as_str)
        .map(|message| message.chars().take(500).collect())
        .filter(|message: &String| !message.trim().is_empty())
        .unwrap_or_else(|| fallback.to_owned())
}

/// ui.open / ui.playhead / ui.select / ui.highlight — request the selected UI
/// client, then return only after that exact socket reports committed,
/// observable state. A rejection remains a universal `ok:false` envelope but
/// carries the structured `applied:false` result for diagnosis.
pub(super) async fn ui_forward(
    state: &AppState,
    verb: &str,
    args: Value,
) -> Result<VerbResult, CutError> {
    let reply = match state
        .ui_bridge
        .request_visible(json!({"type": "ui_command", "verb": verb, "args": args.clone()}))
        .await
    {
        Ok(reply) => reply,
        Err(refusal) => return early_relay_failure(refusal, verb),
    };
    let request_id = match reply.get("request_id").and_then(Value::as_u64) {
        Some(id) => id,
        None => return Ok(relay_failure(reply["window"].clone(), CutError::new(
                error_codes::JOB_FAILED,
                "The command returned an incomplete response",
                "the response did not include a valid request id",
            )
            .with_suggested_action("Try the command again; if it still fails, report the problem with the command name."))),
    };
    let applied = match reply.get("applied").and_then(Value::as_bool) {
        Some(applied) => applied,
        None => return Ok(relay_failure(reply["window"].clone(), CutError::new(
                error_codes::JOB_FAILED,
                "The command returned an incomplete response",
                "the response did not say whether the command was applied",
            )
            .with_suggested_action("Check the screen before retrying; if the problem continues, report it with the command name."))),
    };
    let mut result = json!({
        "applied": applied,
        "verb": verb,
        "request_id": request_id,
        "requested": args,
        "state": reply.get("state").cloned().unwrap_or(Value::Null),
        "window": reply["window"],
    });
    for field in ["surface", "selector", "changed", "keymap", "update"] {
        if let Some(value) = reply.get(field) {
            result[field] = value.clone();
        }
    }
    if applied {
        return Ok(VerbResult::ok(result));
    }

    let ui_error = reply.get("error").and_then(Value::as_object);
    let code = ui_error
        .and_then(|error| error.get("code"))
        .and_then(Value::as_str)
        .filter(|code| {
            matches!(
                *code,
                error_codes::INVALID_ARGS
                    | error_codes::NOT_FOUND
                    | error_codes::CONFLICT
                    | error_codes::NO_UI_CLIENT
            )
        })
        .unwrap_or(error_codes::JOB_FAILED);
    let message = bounded_ui_message(
        ui_error.and_then(|error| error.get("message")),
        "UI did not apply the requested state change",
    );
    let suggested_action = bounded_ui_message(
        ui_error.and_then(|error| error.get("suggested_action")),
        "inspect ui.state and available_surface_ids, then retry a valid visible target",
    );
    // The page may name the plain reason (a greyed control's sentence); without
    // one the cause says where the refusal came from, as before.
    let cause = bounded_ui_message(
        ui_error.and_then(|error| error.get("cause")),
        &format!("the connected UI returned applied:false for {verb} request {request_id}"),
    );
    let error = CutError::new(code, message, cause).with_suggested_action(suggested_action);
    result["error"] = serde_json::to_value(&error)?;
    Ok(VerbResult {
        ok: false,
        result: Some(result),
        op_ids: None,
        warnings: None,
        project_revision: None,
        error: Some(error),
    })
}

// ---------------------------------------------------------------------------
// system.* — environment doctor + consented tool fetch
// ---------------------------------------------------------------------------

/// `system.doctor {refresh?}` — return the cached environment capability report
/// (the start wizard / Settings>Environment / agent source of truth). Fast:
/// `refresh:false` (default) returns the cached scan (or runs ONE scan if the
/// server somehow never scanned at startup); `refresh:true` re-scans and
/// re-emits `doctor_updated` on a capability change. No project required — the
/// environment is global, not project-scoped.
pub(super) async fn system_doctor(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {
        #[serde(default)]
        refresh: bool,
        #[serde(default)]
        feature: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let report = if a.refresh {
        state.doctor_rescan().await
    } else {
        state.doctor_cached().await
    };
    // What needs what (schema/requirements.json), read from these cards and
    // the engine's own state; nothing is probed a second time.
    let facts = crate::requirements::EngineFacts {
        open_project: state.project.read().await.is_some(),
        export_folder: crate::output_paths::output_folder_status(),
        ui_clients: state.ui_bridge.client_count(),
        os: report.os.clone(),
    };
    if let Some(feature) = a.feature.as_deref() {
        return Ok(VerbResult::ok(crate::requirements::feature_check(
            feature, &report, &facts,
        )?));
    }
    let section = crate::requirements::doctor_section(&report, &facts);
    let mut answer = serde_json::to_value(report)?;
    if let Value::Object(map) = &mut answer {
        map.insert("requirements".into(), section);
    }
    Ok(VerbResult::ok(answer))
}

/// `system.motion_status {}` — bounded, read-only Motion discovery and
/// distribution-management posture.  This does not join Doctor's synchronous
/// cached scan: Motion discovery owns an async child-process runner and must
/// stay on the async route to avoid blocking the shared environment report.
///
/// The route never installs, repairs, updates, removes, logs in, or executes a
/// connector.  Until MOTION-DIST-01 supplies an immutable verified manifest and
/// a platform artifact, every lifecycle action is explicitly unavailable.
pub(super) async fn system_motion_status(args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {}
    let _: Args = parse_args(args)?;
    Ok(VerbResult::ok(
        crate::motion_discovery::motion_management_status().await,
    ))
}

/// `system.fetch_tool {tool, rationale?}` — consented download+install of a
/// built-in tool as a job (the background-job contract: returns {job_id}). The tool id is
/// validated against the fetch registry HERE (fail fast, before a job exists),
/// then a background job streams the download, verifies sha256, atomically
/// installs into the app-data tools dir, and re-scans the doctor (which fires
/// `doctor_updated` flipping the ffmpeg card). Progress flows through the jobs
/// domain + WS job_progress. SECURITY: see fetch.rs — registry-only, no caller
/// URL, checksum-before-install.
pub(super) async fn system_fetch_tool(
    state: &AppState,
    args: Value,
    _actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        tool: String,
        #[serde(default)]
        rationale: Option<String>,
        /// Legacy optional flag (ignored; no longer required to download `ffmpeg`).
        #[allow(dead_code)]
        #[serde(default)]
        accept_license: Option<bool>,
    }
    let a: Args = parse_args(args)?;
    // Windows: Microsoft's Visual C++ runtime (vc_runtime.rs owns it).
    if a.tool == crate::vc_runtime::TOOL_ID {
        return fetch_vc_runtime(state, a.rationale.as_deref()).await;
    }
    // Fail fast on an unknown tool id (the registry is the allow-list; the verb
    // schema also enum-restricts it, but we never trust only the schema).
    if a.tool != "ffmpeg" {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("unknown tool '{}'", a.tool),
            "system.fetch_tool serves a BUILT-IN registry only (\"ffmpeg\", and \"vc-runtime\" on Windows); there is no caller-supplied URL",
        )
        .with_suggested_action("pass tool:\"ffmpeg\" or tool:\"vc-runtime\", or install other tools manually onto PATH"));
    }
    // No job for a platform without a built-in download: answer now, with the
    // platform's way to get ffmpeg, instead of an ok:true job that then fails.
    if !cut_media::tool_setup::builtin_ffmpeg_download_available() {
        return Err(crate::fetch::no_builtin_download(
            &a.tool,
            std::env::consts::OS,
            std::env::consts::ARCH,
        ));
    }
    let offer =
        cut_media::tool_setup::download_offer_for(std::env::consts::OS, std::env::consts::ARCH);
    crate::doctor::setup_disk::check_destination_space(
        "Video processing",
        vec![(
            cut_media::toolpath::appdata_tools_dir(),
            crate::doctor::setup_disk::FFMPEG_MIN_FREE_BYTES,
        )],
    )
    .await?;

    let job = state
        .jobs
        .create_with_rationale("fetch_tool", a.rationale.as_deref());
    let job_id = job.job_id.clone();
    let tool = a.tool.clone();
    let st = state.clone();
    let jobs = state.jobs.clone();
    jobs.spawn(&job_id, async move {
        let jid = job.job_id.clone();
        st.jobs
            .progress(&jid, 0.01, Some(format!("fetch {tool}: starting")));
        // The install is blocking (sync HTTPS + subprocess extract); run it off
        // the async executor. A channel relays progress back so we can publish
        // WS job_progress from the async side (JobManager::progress is sync but
        // cheap; we call it directly from the blocking closure via a clone).
        let jobs = st.jobs.clone();
        let jid_cl = jid.clone();
        let tool_cl = tool.clone();
        let outcome = run_blocking("system.fetch_tool", move || {
            let progress = move |frac: f32, msg: &str| {
                // Map install stages into the 0.01..0.99 band (we keep 1.0 for
                // the post-install doctor re-scan completion).
                jobs.progress(
                    &jid_cl,
                    (0.01 + frac * 0.98).min(0.99),
                    Some(format!("fetch {tool_cl}: {msg}")),
                );
            };
            crate::fetch::install_tool(&tool, &progress)
        })
        .await;
        match outcome {
            Ok(install) => {
                // If the user reached Download because a previously chosen FFmpeg
                // went missing, clear the stale override so the newly downloaded
                // app-data build takes effect at the re-scan below.
                let mut warnings: Vec<cut_core::VerbWarning> = Vec::new();
                if crate::doctor::chosen_ffmpeg::missing_chosen_path().is_some() {
                    warnings.extend(stale_ffmpeg_choice_warning(
                        cut_media::toolpath::write_override_setting(None),
                    ));
                }
                // Re-scan so the doctor card flips missing→bundled-or-appdata and
                // doctor_updated fires (the wizard updates live).
                st.jobs
                    .progress(&jid, 0.99, Some("fetch: re-scanning environment".into()));
                let report = st.doctor_rescan().await;
                // Usable counts: a build without an optional filter is
                // "degraded" but imports, previews and exports.
                let ffmpeg_ok = report
                    .cards
                    .iter()
                    .find(|c| c.id == "ffmpeg")
                    .map(|c| {
                        matches!(
                            c.status,
                            crate::doctor::CardStatus::Ok | crate::doctor::CardStatus::Degraded
                        )
                    })
                    .unwrap_or(false);
                let mut result = json!({
                    "tool": install.tool,
                    "installed_dir": install.installed_dir,
                    "version": install.version,
                    "sha256": install.sha256,
                    "source_url": install.source_url,
                    "bytes": install.bytes,
                    "ffmpeg_ok_after": ffmpeg_ok,
                    "limitation": offer.as_ref().and_then(|o| o.limitation.clone()),
                });
                if warnings.is_empty() {
                    st.jobs.finish(&jid, result);
                } else {
                    result["warnings"] = json!(warnings);
                    st.jobs.finish_with_warnings(&jid, result);
                }
            }
            Err(e) => st.jobs.fail(&jid, e),
        }
    });
    Ok(VerbResult::ok(json!({"job_id": job_id, "tool": a.tool})))
}

/// The warning for a stale FFmpeg choice that could not be cleared after a
/// download: the new build may then not be the one used. `None` when it cleared.
pub(super) fn stale_ffmpeg_choice_warning(
    cleared: std::io::Result<()>,
) -> Option<cut_core::VerbWarning> {
    let error = cleared.err()?;
    Some(cut_core::VerbWarning {
        code: "ffmpeg_choice_not_cleared".into(),
        message: format!(
            "FFmpeg was downloaded, but your earlier FFmpeg choice, which no longer exists, could not be cleared ({error}), so the new download may not be used. Reset the video tool to automatic (system.set_ffmpeg with path null, or the video tool setting in Settings)."
        ),
        detail: Default::default(),
    })
}

/// `system.fetch_tool {tool:"vc-runtime"}`: install
/// Microsoft's Visual C++ Redistributable as a job (Windows only). The job
/// downloads Microsoft's installer, runs it only after Windows' signature check
/// accepts it as Microsoft's, and waits while Windows asks the PERSON for
/// administrator permission; the result says installed, declined, cannot be
/// approved by this account, download failed, signature failed or restart needed.
async fn fetch_vc_runtime(
    state: &AppState,
    rationale: Option<&str>,
) -> Result<VerbResult, CutError> {
    let current = crate::vc_runtime::status();
    if !current.applicable {
        return Err(CutError::new(
            error_codes::UNSUPPORTED_PLATFORM,
            "The Microsoft Visual C++ runtime is only needed on Windows",
            format!("this is {}", std::env::consts::OS),
        )
        .with_suggested_action(
            "Continue without installing this Windows runtime on this computer.",
        ));
    }
    crate::doctor::setup_disk::check_destination_space(
        "Microsoft Visual C++ runtime",
        vec![(
            cut_media::toolpath::appdata_tools_dir(),
            crate::doctor::setup_disk::VC_RUNTIME_MIN_FREE_BYTES,
        )],
    )
    .await?;
    let job = state.jobs.create_with_rationale("fetch_tool", rationale);
    let job_id = job.job_id.clone();
    let st = state.clone();
    state.jobs.spawn(&job_id, async move {
        let jid = job.job_id.clone();
        let jobs = st.jobs.clone();
        let jid_cl = jid.clone();
        let cancellation = crate::jobs::current_job_cancellation();
        let worker_cancellation = cancellation.clone();
        let outcome = run_blocking("system.fetch_tool", move || {
            let progress = move |frac: f32, msg: &str| {
                jobs.progress(
                    &jid_cl,
                    (0.01 + frac * 0.97).min(0.98),
                    Some(format!("Microsoft Visual C++ runtime: {msg}")),
                );
            };
            crate::vc_runtime::install(&progress, &|| worker_cancellation.is_cancelled())
        })
        .await;
        if outcome.is_err() {
            if let Some(reason) = cancellation.reason() {
                return st.jobs.cancel_from_worker(&jid, reason);
            }
        }
        // The doctor card flips and doctor_updated fires either way.
        let _ = st.doctor_rescan().await;
        match outcome {
            Ok(result) => st.jobs.finish(&jid, result),
            Err(e) => st.jobs.fail(&jid, e),
        }
    });
    Ok(VerbResult::ok(json!({
        "job_id": job_id,
        "tool": crate::vc_runtime::TOOL_ID,
        "approval": "Windows asks the person for administrator permission while this job runs; poll the job for the outcome",
    })))
}

/// serde default for `setup_perception.warm_model` (pre-fetch the model by default
/// so the first transcription is instant).
fn default_true() -> bool {
    true
}

/// `system.setup_perception {warm_model?, rationale?}` — consented provisioning of
/// the Python perception venv as a job (the background-job contract: returns {job_id}). Downloads uv
/// (sha256-verified via the fetch registry), selects a compatible CPython 3.12 patch,
/// resolves its concrete executable, builds the app-data sidecar venv from that path,
/// and `uv pip install`s the bundled perception requirements (onnx-asr Parakeet/Canary
/// STT + the perception stack). This closes the cold-install gap — the bundle ships
/// only instruments.py + requirements.txt, and system python is too old on real
/// desktops (macOS 3.9 < onnx-asr's 3.10 floor).
/// On success the doctor `perception` card flips missing→ready. SECURITY: see
/// perception_setup.rs (uv via the fetch allow-list; bundled requirements only).
pub(super) async fn system_setup_perception(
    state: &AppState,
    args: Value,
    _actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        /// Pre-download the default Parakeet model so the first transcription is instant.
        #[serde(default = "default_true")]
        warm_model: bool,
        #[serde(default)]
        rationale: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let warm = a.warm_model;
    // Windows: no doomed install without Microsoft's Visual C++ runtime; the
    // refusal points at its tools-list entry and its install verb.
    crate::vc_runtime::require_for("Captions and transcription")?;
    // Bind the estimate, runtime check and download to one selection snapshot.
    // A later change is reported as a warning after the job finishes.
    let selection = cut_perception::effective_stt_selection();
    let probe_selection = selection.clone();
    let missing_bytes = if warm {
        tokio::task::spawn_blocking(move || {
            let installation =
                cut_perception::captions_installation::inspect_captions_installation();
            if installation.state != cut_perception::captions_installation::InstallationState::Ready
            {
                return None;
            }
            let python = installation.python?;
            if !crate::doctor::perception_card::selected_runtime_ready(&python, &probe_selection) {
                return None;
            }
            cut_perception::ordinary_stt::missing_download_bytes(
                probe_selection.model.as_deref(),
                probe_selection.language.as_deref(),
            )
        })
        .await
        .ok()
        .flatten()
    } else {
        None
    };
    let targets = match missing_bytes {
        Some(bytes) => vec![(
            cut_perception::appdata_sidecar_dir(),
            bytes.saturating_add(256 * 1024 * 1024),
        )],
        None => vec![
            (
                cut_perception::appdata_sidecar_dir(),
                crate::doctor::setup_disk::PERCEPTION_MIN_FREE_BYTES,
            ),
            (
                cut_media::toolpath::appdata_tools_dir(),
                crate::doctor::setup_disk::UV_MIN_FREE_BYTES,
            ),
        ],
    };
    crate::doctor::setup_disk::check_destination_space("Captions and transcription", targets)
        .await?;

    let job = state
        .jobs
        .create_with_rationale("setup_perception", a.rationale.as_deref());
    let job_id = job.job_id.clone();
    let st = state.clone();
    let jobs = state.jobs.clone();
    jobs.spawn(&job_id, async move {
        // Keep this owner alive until an explicit rollback has been reported.
        let _cooperative = crate::jobs::hold_cooperative_cancellation();
        let jid = job.job_id.clone();
        st.jobs
            .progress(&jid, 0.01, Some("perception setup: starting".into()));
        let jobs = st.jobs.clone();
        let jid_cl = jid.clone();
        let cancellation = crate::jobs::current_job_cancellation();
        let worker_cancellation = cancellation.clone();
        let outcome = run_blocking("system.setup_perception", move || {
            let progress = move |frac: f32, msg: &str| {
                // Reserve 1.0 for the post-install doctor re-scan.
                jobs.progress(
                    &jid_cl,
                    (0.01 + frac * 0.97).min(0.99),
                    Some(format!("perception setup: {msg}")),
                );
            };
            crate::perception_setup::report_recovery_on_panic(|| {
                crate::perception_setup::setup_perception_for(warm, &progress, &worker_cancellation, selection)
            })
        })
        .await;
        // A restoration failure takes precedence over cancellation: the job
        // must report where the old tools are and how to recover them.
        if let Err(error) = &outcome {
            st.doctor_cache.invalidate();
            if let Some(result) = crate::perception_setup::restoration_failure_result(error) {
                st.jobs.fail_with_result(&jid, error.clone(), result);
                return;
            }
            if let Some(reason) = cancellation.reason() {
                let message = if error.message.contains("Existing captions tools were kept.") {
                    "Existing captions tools were kept."
                } else {
                    "The previous captions tools were not confirmed to run."
                };
                return st.jobs.cancel_from_worker_with_result(&jid, reason, json!({"preservation_message": message}));
            }
        }
        match outcome {
            Ok(mut o) => {
                #[cfg(test)]
                if let Some(path) = std::env::var_os("SHELLX_CUT_TEST_PAUSE_CAPTIONS_AFTER_WORKER") {
                    let dir = std::path::PathBuf::from(path);
                    let _ = std::fs::write(dir.join("after_worker_started"), b"1");
                    while !dir.join("after_worker_release").exists() && !cancellation.is_cancelled() {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                }
                if let Some(reason) = cancellation.reason() {
                    return cancel_perception_with_rollback(&st, &jid, o, reason).await;
                }
                st.jobs.progress(
                    &jid,
                    0.99,
                    Some("perception setup: re-scanning environment".into()),
                );
                let report = st.doctor_rescan().await;
                #[cfg(test)]
                if let Some(path) = std::env::var_os("SHELLX_CUT_TEST_PAUSE_CAPTIONS_AFTER_SCAN") {
                    let dir = std::path::PathBuf::from(path);
                    let _ = std::fs::write(dir.join("after_scan_started"), b"1");
                    while !dir.join("after_scan_release").exists() && !cancellation.is_cancelled() {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                }
                if let Some(reason) = cancellation.reason() {
                    return cancel_perception_with_rollback(&st, &jid, o, reason).await;
                }
                let card = report.cards.iter().find(|c| c.id == "perception");
                let sidecar_ok = card
                    .is_some_and(|c| matches!(c.status, crate::doctor::CardStatus::Ok));
                let online_ready = card.is_some_and(|c| c.details.get("stt_online_transcription_ready").and_then(Value::as_bool) == Some(true));
                let runtime_ready = card.is_some_and(|c| c.details.get("stt_runtime_ready").and_then(Value::as_bool) == Some(true));
                let current_model = card.and_then(|c| c.details.get("stt_model")).and_then(Value::as_str);
                let selection_changed = o.prepared_model.as_deref().zip(current_model)
                    .is_some_and(|(prepared, current)| prepared != current);
                let runtime_ready_awaiting_model =
                    o.onnx_asr_ready && perception_runtime_ready_awaiting_model(&report.cards);
                if !selection_changed && !runtime_ready_awaiting_model && !online_ready {
                    if let Some(mut error) = setup_readiness_error(&report.cards, "perception") {
                        let restored = run_blocking("restore captions tools", move || o.rollback_runtime()).await;
                        st.doctor_cache.invalidate();
                        match restored {
                            Ok(true) => error.message.push_str(" Existing captions tools were kept."),
                            Ok(false) => {},
                            Err(restore) => {
                                if let Some(result) = crate::perception_setup::restoration_failure_result(&restore) {
                                    st.jobs.fail_with_result(&jid, restore, result);
                                } else {
                                    st.jobs.fail(&jid, restore);
                                }
                                return;
                            }
                        }
                        st.jobs.fail(&jid, error);
                        return;
                    }
                }
                o.write_record(online_ready && !selection_changed);
                let model_preparation_failed = o.model_warm_error.is_some();
                let installation_record_failed = o.installation_record_error.is_some();
                // The full tools (beyond base transcription) failed to install or
                // to import: a partial setup, said as such, never a plain "done".
                let extras_missing = !o.full_perception_ready;
                let mut warnings: Vec<String> = o
                    .extras_note
                    .iter()
                    .chain(o.model_warm_error.iter().map(|e| &e.message))
                    .chain(o.installation_record_error.iter().map(|e| &e.message))
                    .cloned()
                    .collect();
                for error in o.model_warm_error.iter().chain(o.installation_record_error.iter()) {
                    if let Some(action) = error.suggested_action.as_deref().filter(|action| !action.trim().is_empty()) {
                        warnings.push(action.to_string());
                    }
                }
                if selection_changed {
                    let describe = |model: &str| {
                        let name = crate::doctor::perception_card::display_model_name(model);
                        if name == model { model.to_string() } else { format!("{name} ({model})") }
                    };
                    warnings.push(format!(
                        "Prepared {}, but the current caption model is {}.",
                        describe(o.prepared_model.as_deref().unwrap_or_default()),
                        describe(current_model.unwrap_or_default())
                    ));
                }
                let current_model_unready = warm && !sidecar_ok && !online_ready;
                if current_model_unready && !model_preparation_failed {
                    warnings.push(if runtime_ready {
                        "The current caption model is not ready. Download it before transcribing.".to_string()
                    } else {
                        "The current caption model needs its captions tools. Choose Install captions to repair them.".to_string()
                    });
                }
                let result = json!({
                    "venv_python": o.venv_python,
                    "managed_python": o.managed_python,
                    "python_version": o.python_version,
                    "uv_version": o.uv_version,
                    "package_versions": o.package_versions,
                    "onnx_asr_ready": o.onnx_asr_ready,
                    "model_warmed": o.model_warmed,
                    "prepared_model": o.prepared_model,
                    "current_model": current_model,
                    "model_warm_error": o.model_warm_error,
                    "installation_record_error": o.installation_record_error,
                    // Extras and model readiness are distinct from successful
                    // base dependency installation.
                    "full_perception_ready": o.full_perception_ready,
                    "extras_note": o.extras_note,
                    "perception_ok_after": sidecar_ok,
                    "warnings": warnings,
                });
                if let Some(reason) = cancellation.reason() {
                    cancel_perception_with_rollback(&st, &jid, o, reason).await;
                    return;
                }
                // This commit and terminal publication are synchronous. A
                // cleanup error must be recorded before the job can report done.
                if let Err(error) = o.commit_runtime() {
                    st.doctor_cache.invalidate();
                    if let Some(result) = crate::perception_setup::restoration_failure_result(&error) {
                        st.jobs.fail_with_result(&jid, error, result);
                    } else {
                        st.jobs.fail(&jid, error);
                    }
                    return;
                }
                if model_preparation_failed
                    || extras_missing
                    || installation_record_failed
                    || current_model_unready
                    || selection_changed
                {
                    st.jobs.finish_with_warnings(&jid, result);
                } else {
                    st.jobs.finish(&jid, result);
                }
            }
            Err(e) => st.jobs.fail(&jid, e),
        }
    });
    Ok(VerbResult::ok(json!({"job_id": job_id})))
}

async fn cancel_perception_with_rollback(
    state: &crate::state::AppState,
    job_id: &str,
    mut outcome: crate::perception_setup::SetupOutcome,
    reason: crate::jobs::JobCancellationReason,
) {
    let restored = run_blocking("restore captions tools", move || outcome.rollback_runtime()).await;
    state.doctor_cache.invalidate();
    match restored {
        Ok(verified) => {
            let message = if verified {
                "Existing captions tools were kept."
            } else {
                "The previous captions tools were not confirmed to run."
            };
            state.jobs.cancel_from_worker_with_result(
                job_id,
                reason,
                json!({"preservation_message": message}),
            );
        }
        Err(error) => {
            if let Some(result) = crate::perception_setup::restoration_failure_result(&error) {
                state.jobs.fail_with_result(job_id, error, result);
            } else {
                state.jobs.fail(job_id, error);
            }
        }
    }
}

// Shared setup decisions, kept together so a completed download and the
// readiness reported to the person cannot drift apart.
fn matte_setup_prerequisites(cards: &[crate::doctor::Card]) -> Result<(), CutError> {
    for id in ["ffmpeg", "ffprobe"] {
        if cards
            .iter()
            .any(|card| card.id == id && card.status == crate::doctor::CardStatus::Missing)
        {
            return Err(CutError::new(
                error_codes::TOOL_MISSING,
                "Background removal needs the video tools before it can be set up.",
                format!("The required video tool {id} is missing."),
            ).with_requirement(id).with_suggested_action(
                "Install or select Video processing in Settings, then try background removal again.",
            ));
        }
    }
    Ok(())
}

fn perception_runtime_ready_awaiting_model(cards: &[crate::doctor::Card]) -> bool {
    cards.iter().any(|card| {
        card.id == "perception"
            && card.status == crate::doctor::CardStatus::Degraded
            && card
                .details
                .get("stt_runtime_ready")
                .and_then(Value::as_bool)
                == Some(true)
            && card.details.get("stt_model_ready").and_then(Value::as_bool) == Some(false)
    })
}

fn setup_readiness_error(cards: &[crate::doctor::Card], card_id: &str) -> Option<CutError> {
    let missing_video = matches!(card_id, "matte" | "matte_premium")
        .then(|| matte_setup_prerequisites(cards).err())
        .flatten();
    if missing_video.is_some() {
        return missing_video;
    }
    let card = cards.iter().find(|card| card.id == card_id);
    if card.is_some_and(|card| card.status == crate::doctor::CardStatus::Ok) {
        return None;
    }
    let (name, action) = match card_id {
        "perception" => ("Captions and transcription", "Re-scan in Settings > AI & transcription, then repair or install captions again."),
        "matte_premium" => ("Cleaner background removal", "Re-scan in Settings > AI & transcription, then repair the tool or use standard background removal."),
        _ => ("Background removal", "Re-scan in Settings > AI & transcription, then install or repair the required tools and try again."),
    };
    let cause = card
        .and_then(|card| card.hint.clone())
        .unwrap_or_else(|| format!("The readiness check for {name} did not confirm it is ready."));
    Some(
        CutError::new(
            error_codes::JOB_FAILED,
            format!("{name} is not ready. {cause}"),
            cause,
        )
        .with_suggested_action(action),
    )
}

fn save_ready_matte_choice(
    cards: &[crate::doctor::Card],
    card_id: &str,
    path: &str,
    save: fn(Option<&str>) -> Result<(), CutError>,
) -> Result<(), CutError> {
    if let Some(error) = setup_readiness_error(cards, card_id) {
        return Err(error);
    }
    save(Some(path))
}

fn finish_setup_after_scan(
    jobs: &crate::jobs::JobManager,
    job_id: &str,
    cards: &[crate::doctor::Card],
    card_id: &str,
    result: Value,
) {
    if let Some(error) = setup_readiness_error(cards, card_id) {
        jobs.fail(job_id, error);
    } else {
        jobs.finish(job_id, result);
    }
}

/// `system.setup_matte {path?, rationale?}` — make AI background removal usable
/// LOCALLY (the ffmpeg pattern, SEAMLESS — the user never runs pip / sees a
/// terminal). NO `path` → one-click DOWNLOAD of the 14 MB RVM model (onnxruntime
/// rides the perception venv, so the install is just the model); WITH `path` →
/// BROWSE-to-existing, point at an rvm `.onnx` already on disk. On success the
/// doctor `matte` card flips missing→ready. The runtime is invisible plumbing
/// cutd manages — one app.
pub(super) async fn system_setup_matte(
    state: &AppState,
    args: Value,
    _actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {
        /// `rvm` (default — automatic, license-clean, CPU-ok) or `matanyone` (the
        /// PREMIUM opt-in — NVIDIA, separate non-commercial licence, target-assigned, cleaner edges).
        #[serde(default)]
        model: Option<cut_core::MatteModel>,
        /// Browse-to-existing: a model file already on disk (rvm `.onnx` /
        /// matanyone `.pth`). Omit to download.
        #[serde(default)]
        path: Option<String>,
        /// Legacy optional flag (ignored; no longer required to install `matanyone`).
        #[allow(dead_code)]
        #[serde(default)]
        accept_noncommercial: Option<bool>,
        #[serde(default)]
        rationale: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let rationale = a.rationale.clone();
    let model = a.model.unwrap_or_default();
    let browse = a.path.as_deref().map(str::trim).filter(|s| !s.is_empty());

    let setup_report = state.doctor_rescan().await;
    matte_setup_prerequisites(&setup_report.cards)?;

    // A supplied prepared runtime owns the standard RVM path. It is already
    // hash-verified by Cut, so setup must report readiness without writing into
    // the immutable tree or consulting a mutable browse/app-data/download path.
    if let Some(runtime) = crate::matte::native_runtime::prepared_rvm_runtime()? {
        if matches!(model, cut_core::MatteModel::Matanyone) {
            return Err(CutError::new(
                error_codes::SIDECAR,
                "prepared native runtime does not admit the MatAnyone2/SAM2 matte stack",
                "the prepared runtime contains RVM and cannot run the selected MatAnyone2 model",
            )
            .with_suggested_action("Choose model:rvm in system.setup_matte."));
        }
        if browse.is_some() {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "prepared native runtime fixes the RVM model identity",
                "the prepared runtime fixes the matte model file, so path cannot override it",
            )
            .with_suggested_action(
                "Omit path from system.setup_matte to use the prepared RVM model.",
            ));
        }
        let report = state.doctor_rescan().await;
        let ready = report
            .cards
            .iter()
            .find(|card| card.id == "matte")
            .map(|card| matches!(card.status, crate::doctor::CardStatus::Ok))
            .unwrap_or(false);
        if let Some(error) = setup_readiness_error(&report.cards, "matte") {
            return Err(error);
        }
        return Ok(VerbResult::ok(json!({
            "model": "rvm",
            "source": "prepared-native-runtime",
            "path": runtime.model.display().to_string(),
            "matte_ready": ready,
            "prepared_runtime": {
                "contract": runtime.binding.contract,
                "manifest_sha256": runtime.binding.manifest_sha256,
                "receipt_sha256": runtime.binding.receipt_sha256,
                "model_id": runtime.binding.model_id,
                "model_sha256": runtime.binding.model_sha256,
            },
            "doctor": serde_json::to_value(report)?,
        })));
    }

    match model {
        // ---- the PREMIUM tier: MatAnyone2 (NVIDIA, non-commercial) -----------
        cut_core::MatteModel::Matanyone => {
            // Browse-to-existing: validate + persist a matanyone2 .pth (instant).
            if let Some(p) = browse {
                if !std::path::Path::new(p).is_file() {
                    return Err(CutError::new(
                        error_codes::NOT_FOUND,
                        format!("'{p}' is not a file"),
                        "the selected MatAnyone2 model file does not exist at path",
                    ).with_suggested_action("Pass path to an existing MatAnyone2 .pth file, or omit path in system.setup_matte to download it."));
                }
                let candidate = std::path::PathBuf::from(p);
                let addr = setup_report.addr.clone();
                let report = run_blocking("check chosen background removal model", move || {
                    Ok(crate::doctor::scan_with_matte_candidate(
                        addr, &candidate, true,
                    ))
                })
                .await?;
                let doctor = serde_json::to_value(&report)?;
                save_ready_matte_choice(
                    &report.cards,
                    "matte_premium",
                    p,
                    crate::matte::write_matanyone_model_setting,
                )?;
                state.doctor_cache.invalidate();
                let st = state.clone();
                tokio::spawn(async move {
                    st.doctor_rescan().await;
                });
                return Ok(VerbResult::ok(json!({
                    "model": "matanyone", "source": "browse", "path": p,
                    "doctor": doctor,
                })));
            }
            // Refuse only the measured dropped generation, before a job,
            // runtime prerequisite or any large download. Unknown is admitted.
            run_blocking("check premium graphics card", || {
                crate::perception_setup::require_premium_gpu_generation(
                    cut_media::hwencode::cuda_compute_capability(),
                )
            })
            .await?;
            // Windows: torch needs Microsoft's Visual C++ runtime first.
            crate::vc_runtime::require_for("Cleaner background removal")?;
            crate::doctor::setup_disk::check_destination_space(
                "Cleaner background removal",
                vec![
                    (
                        crate::matte::matanyone_dir(),
                        crate::doctor::setup_disk::MATANYONE_MIN_FREE_BYTES,
                    ),
                    (
                        cut_media::toolpath::appdata_tools_dir(),
                        crate::doctor::setup_disk::UV_MIN_FREE_BYTES,
                    ),
                ],
            )
            .await?;
            // Install: several GB of tools + 141 MB MatAnyone2 + 646 MB SAM2 weights.
            let job = state
                .jobs
                .create_with_rationale("setup_matte", rationale.as_deref());
            let job_id = job.job_id.clone();
            let st = state.clone();
            let jobs = state.jobs.clone();
            jobs.spawn(&job_id, async move {
                let jid = job.job_id.clone();
                st.jobs.progress(
                    &jid,
                    0.01,
                    Some("premium background removal: starting".into()),
                );
                let jobs = st.jobs.clone();
                let jid_cl = jid.clone();
                let cancellation = crate::jobs::current_job_cancellation();
                let worker_cancellation = cancellation.clone();
                let outcome = run_blocking("system.setup_matte", move || {
                    let progress = move |frac: f32, msg: &str| {
                        jobs.progress(
                            &jid_cl,
                            (0.01 + frac * 0.97).min(0.99),
                            Some(format!("premium background removal: {msg}")),
                        );
                    };
                    crate::perception_setup::setup_matanyone(&progress, &worker_cancellation)
                })
                .await;
                // A cancelled install ends as cancelled, whatever step it was
                // in; the unfinished premium environment is already removed.
                if outcome.is_err() {
                    if let Some(reason) = cancellation.reason() {
                        return st.jobs.cancel_from_worker(&jid, reason);
                    }
                }
                match outcome {
                    Ok(o) => {
                        st.jobs.progress(
                            &jid,
                            0.99,
                            Some("premium background removal: re-scanning".into()),
                        );
                        let report = st.doctor_rescan().await;
                        let ready = report
                            .cards
                            .iter()
                            .find(|c| c.id == "matte_premium")
                            .map(|c| matches!(c.status, crate::doctor::CardStatus::Ok))
                            .unwrap_or(false);
                        finish_setup_after_scan(
                            &st.jobs,
                            &jid,
                            &report.cards,
                            "matte_premium",
                            json!({
                                "model": "matanyone",
                                "venv_python": o.venv_python,
                                "uv_version": o.uv_version,
                                "checkpoint": o.checkpoint,
                                "matanyone_ready": o.matanyone_ready,
                                "cuda_available": o.cuda_available,
                                "matte_premium_ready": ready,
                            }),
                        );
                    }
                    Err(e) => st.jobs.fail(&jid, e),
                }
            });
            Ok(VerbResult::ok(json!({"job_id": job_id})))
        }

        // ---- the DEFAULT tier: RVM (automatic, license-clean, CPU-ok) ---------
        cut_core::MatteModel::Rvm => {
            // Browse-to-existing: validate + persist, synchronous (instant).
            if let Some(p) = browse {
                if !std::path::Path::new(p).is_file() {
                    return Err(CutError::new(
                        error_codes::NOT_FOUND,
                        format!("'{p}' is not a file"),
                        "the selected RVM model file does not exist at path",
                    ).with_suggested_action("Pass path to an existing RVM .onnx file, or omit path in system.setup_matte to download it."));
                }
                let candidate = std::path::PathBuf::from(p);
                let addr = setup_report.addr.clone();
                let report = run_blocking("check chosen background removal model", move || {
                    Ok(crate::doctor::scan_with_matte_candidate(
                        addr, &candidate, false,
                    ))
                })
                .await?;
                let doctor = serde_json::to_value(&report)?;
                save_ready_matte_choice(
                    &report.cards,
                    "matte",
                    p,
                    crate::matte::write_model_setting,
                )?;
                state.doctor_cache.invalidate();
                let st = state.clone();
                tokio::spawn(async move {
                    st.doctor_rescan().await;
                });
                return Ok(VerbResult::ok(json!({
                    "model": "rvm", "source": "browse", "path": p,
                    "doctor": doctor,
                })));
            }
            // This setup supplies only the model; captions setup supplies its runtime.
            if setup_report
                .cards
                .iter()
                .find(|card| card.id == "matte")
                .is_some_and(|card| {
                    ["onnxruntime", "numpy", "pillow"]
                        .iter()
                        .any(|key| card.details.get(*key).and_then(Value::as_bool) == Some(false))
                })
            {
                return Err(CutError::new(
                    error_codes::TOOL_MISSING,
                    "Background removal needs the captions tools before it can be set up.",
                    "The tools needed to run background removal are not installed completely.",
                )
                .with_requirement("captions_runtime")
                .with_suggested_action("Install or repair captions in Settings > AI & transcription, then try background removal again."));
            }
            // One-click download: a progress job (the model is ~14 MB).
            crate::doctor::setup_disk::check_destination_space(
                "Background removal",
                vec![(
                    crate::matte::appdata_matte_dir(),
                    crate::doctor::setup_disk::RVM_MIN_FREE_BYTES,
                )],
            )
            .await?;
            let job = state
                .jobs
                .create_with_rationale("setup_matte", rationale.as_deref());
            let job_id = job.job_id.clone();
            let st = state.clone();
            let jobs = state.jobs.clone();
            jobs.spawn(&job_id, async move {
                let jid = job.job_id.clone();
                st.jobs
                    .progress(&jid, 0.01, Some("background removal: starting".into()));
                let jobs = st.jobs.clone();
                let jid_cl = jid.clone();
                let outcome = run_blocking("system.setup_matte", move || {
                    let progress = move |frac: f32, msg: &str| {
                        jobs.progress(
                            &jid_cl,
                            (0.01 + frac * 0.97).min(0.99),
                            Some(format!("background removal: {msg}")),
                        );
                    };
                    crate::matte::install_model(&progress)
                })
                .await;
                match outcome {
                    Ok(model) => {
                        st.jobs.progress(
                            &jid,
                            0.99,
                            Some("background removal: re-scanning".into()),
                        );
                        let report = st.doctor_rescan().await;
                        let ready = report
                            .cards
                            .iter()
                            .find(|c| c.id == "matte")
                            .map(|c| matches!(c.status, crate::doctor::CardStatus::Ok))
                            .unwrap_or(false);
                        finish_setup_after_scan(
                            &st.jobs,
                            &jid,
                            &report.cards,
                            "matte",
                            json!({ "model": model.display().to_string(), "matte_ready": ready }),
                        );
                    }
                    Err(e) => st.jobs.fail(&jid, e),
                }
            });
            Ok(VerbResult::ok(json!({"job_id": job_id})))
        }
    }
}

#[cfg(test)]
mod screenshot_error_tests {
    use super::*;
    use serde_json::json;

    /// Structured client failure → verb error names the stage, the human
    /// cause, and the attempt count.
    #[test]
    fn structured_capture_failure_names_stage_cause_and_attempts() {
        let reply = json!({
            "type": "screenshot_result",
            "error": {
                "code": "capture_failed",
                "stage": "dom-rasterize",
                "message": "capture failed at dom-rasterize: error event on <link> (app.css)",
                "attempts": 2,
            }
        });
        let e = screenshot_capture_error(&reply);
        assert_eq!(e.code, error_codes::JOB_FAILED);
        assert!(
            e.message.contains("stage 'dom-rasterize'"),
            "message: {}",
            e.message
        );
        assert!(
            e.cause.contains("error event on <link> (app.css)"),
            "cause: {}",
            e.cause
        );
        assert!(e.cause.contains("after 2 attempt(s)"), "cause: {}", e.cause);
        assert!(
            !format!("{e:?}").contains("[object Event]"),
            "the opaque pre-hardening string must never appear"
        );
    }

    /// Compat: an old UI client that sent `error` as a plain string still
    /// yields its text (stage honestly 'unknown').
    #[test]
    fn legacy_string_error_still_surfaces_its_text() {
        let reply = json!({"type": "screenshot_result", "error": "capture blew up"});
        let e = screenshot_capture_error(&reply);
        assert!(
            e.message.contains("stage 'unknown'"),
            "message: {}",
            e.message
        );
        assert!(e.cause.contains("capture blew up"), "cause: {}", e.cause);
    }

    /// No error field at all (malformed reply) → the original honest fallback.
    #[test]
    fn errorless_reply_keeps_the_no_image_fallback() {
        let reply = json!({"type": "screenshot_result", "notes": []});
        let e = screenshot_capture_error(&reply);
        assert_eq!(e.message, "UI client returned no image");
        assert!(e.cause.contains("lacked png_base64"), "cause: {}", e.cause);
    }
}

#[cfg(test)]
mod setup_readiness_tests {
    use super::*;
    use crate::doctor::{Card, CardStatus};

    fn card(id: &str, status: CardStatus, hint: &str) -> Card {
        Card {
            id: id.into(),
            kind: id.into(),
            status,
            source: None,
            version: None,
            hint: Some(hint.into()),
            details: json!({}),
        }
    }

    #[test]
    fn missing_video_tool_refuses_before_creating_a_job() {
        let jobs = crate::jobs::JobManager::new(crate::events::EventBus::new());
        let cards = [card("ffmpeg", CardStatus::Missing, "Video tool is missing")];
        let error = matte_setup_prerequisites(&cards).expect_err("missing video tool must refuse");
        assert!(!error.cause.is_empty());
        assert!(error
            .suggested_action
            .as_ref()
            .is_some_and(|s| !s.is_empty()));
        assert!(jobs.list().is_empty());
    }

    #[tokio::test]
    async fn matte_verb_with_missing_video_tool_creates_no_job() {
        const CHILD: &str = "CUT_MATTE_MISSING_VIDEO_TEST";
        if std::env::var_os(CHILD).is_none() {
            let home = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "dispatch::ui_system::setup_readiness_tests::matte_verb_with_missing_video_tool_creates_no_job", "--nocapture"])
                .env(CHILD, "1")
                .env("SHELLX_CUT_HOME", home.path())
                .env("HOME", home.path())
                .env("XDG_DATA_HOME", home.path())
                .env("SHELLX_CUT_FFMPEG", home.path().join("missing-video-tool"))
                .output().unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let state = AppState::new();
        let actor = Actor {
            kind: cut_core::ActorKind::Agent,
            name: "test".into(),
            via: "test".into(),
            request: None,
        };
        let error = system_setup_matte(&state, json!({}), actor)
            .await
            .expect_err("missing video tool must refuse");
        assert!(error.cause.contains("ffmpeg"), "{error:?}");
        assert!(error
            .suggested_action
            .as_ref()
            .is_some_and(|s| !s.is_empty()));
        assert!(state.jobs.list().is_empty());
    }

    #[tokio::test]
    async fn refused_browse_keeps_previous_model_choice() {
        const CHILD: &str = "CUT_BROWSE_REFUSAL_TEST";
        if std::env::var_os(CHILD).is_none() {
            let home = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "dispatch::ui_system::setup_readiness_tests::refused_browse_keeps_previous_model_choice", "--nocapture"])
                .env(CHILD, "1")
                .env("SHELLX_CUT_HOME", home.path())
                .env("HOME", home.path())
                .env("XDG_DATA_HOME", home.path())
                .output().unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
        let chosen = home.join("chosen.model");
        let previous = home.join("previous.model");
        std::fs::write(&chosen, b"candidate").unwrap();
        std::fs::write(&previous, b"previous").unwrap();
        let state = AppState::new();
        for premium in [false, true] {
            for prior in [None, previous.to_str()] {
                let write = if premium {
                    crate::matte::write_matanyone_model_setting
                } else {
                    crate::matte::write_model_setting
                };
                let read = if premium {
                    crate::matte::read_matanyone_model_setting
                } else {
                    crate::matte::read_model_setting
                };
                write(prior).unwrap();
                let actor = Actor {
                    kind: cut_core::ActorKind::Agent,
                    name: "test".into(),
                    via: "test".into(),
                    request: None,
                };
                let args =
                    json!({"model": if premium { "matanyone" } else { "rvm" }, "path": chosen});
                let error = system_setup_matte(&state, args, actor)
                    .await
                    .expect_err("unavailable runtime must refuse");
                assert_eq!(
                    error.code,
                    error_codes::JOB_FAILED,
                    "must reach the final readiness check: {error:?}"
                );
                assert!(!error.cause.is_empty());
                assert!(error
                    .suggested_action
                    .as_ref()
                    .is_some_and(|s| !s.is_empty()));
                assert_eq!(
                    read(),
                    prior.map(std::path::PathBuf::from),
                    "refusal changed saved choice for premium={premium}"
                );
                let id = if premium { "matte_premium" } else { "matte" };
                save_ready_matte_choice(
                    &[card(id, CardStatus::Ok, "")],
                    id,
                    chosen.to_str().unwrap(),
                    write,
                )
                .unwrap();
                assert_eq!(read(), Some(chosen.clone()), "ready choice must be saved");
                write(prior).unwrap();
                let job = state.jobs.create("setup_matte");
                finish_setup_after_scan(
                    &state.jobs,
                    &job.job_id,
                    &[card(
                        id,
                        CardStatus::Degraded,
                        "The installation is incomplete",
                    )],
                    id,
                    json!({}),
                );
                let failure = state.jobs.get(&job.job_id).unwrap();
                assert_eq!(failure.state, crate::jobs::JobState::Failed);
                let failure = failure.error.unwrap();
                assert!(!failure.cause.is_empty());
                assert!(failure
                    .suggested_action
                    .as_ref()
                    .is_some_and(|s| !s.is_empty()));
                assert_eq!(
                    read(),
                    prior.map(std::path::PathBuf::from),
                    "failed job changed saved choice"
                );
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn ready_browse_saves_both_model_choices() {
        use std::os::unix::fs::PermissionsExt;
        const CHILD: &str = "CUT_BROWSE_READY_TEST";
        if std::env::var_os(CHILD).is_none() {
            let home = tempfile::tempdir().unwrap();
            let python = home.path().join("python");
            std::fs::write(&python, "#!/bin/sh\nprintf '%s\n' 'cuda True' '__cut_import_probe:{\"onnxruntime\":true,\"numpy\":true,\"PIL\":true}'\n").unwrap();
            std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
            let runner = home.path().join("runner.py");
            std::fs::write(&runner, "# test runner").unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "dispatch::ui_system::setup_readiness_tests::ready_browse_saves_both_model_choices", "--nocapture"])
                .env(CHILD, "1").env("HOME", home.path()).env("XDG_DATA_HOME", home.path())
                .env("SHELLX_CUT_HOME", home.path()).env("SHELLX_CUT_PYTHON", &python)
                .env("MATTE_RUNNER_PY", &python).env("MATTE_RUNNER_SCRIPT", &runner)
                .env("MATANYONE_PY", &python).env("MATANYONE_RUNNER", &runner)
                .output().unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
        let chosen = home.join("ready.model");
        std::fs::write(&chosen, b"candidate").unwrap();
        let state = AppState::new();
        state.set_addr("test-address").await;
        for premium in [false, true] {
            let actor = Actor {
                kind: cut_core::ActorKind::Agent,
                name: "test".into(),
                via: "test".into(),
                request: None,
            };
            let args = json!({"model": if premium { "matanyone" } else { "rvm" }, "path": chosen});
            let result = system_setup_matte(&state, args, actor)
                .await
                .expect("ready model should be accepted");
            let read = if premium {
                crate::matte::read_matanyone_model_setting
            } else {
                crate::matte::read_model_setting
            };
            assert_eq!(read(), Some(chosen.clone()));
            let report = state.doctor_cached().await;
            let id = if premium { "matte_premium" } else { "matte" };
            let card = report.cards.iter().find(|card| card.id == id).unwrap();
            let path_key = if premium {
                "checkpoint_path"
            } else {
                "model_path"
            };
            assert_eq!(card.details[path_key].as_str(), chosen.to_str());
            assert!(format!("{result:?}").contains("test-address"));
        }
    }

    #[test]
    fn other_optional_setup_cards_must_be_ready() {
        for id in ["perception", "matte_premium"] {
            for status in [
                CardStatus::Missing,
                CardStatus::Degraded,
                CardStatus::Unknown,
            ] {
                let error =
                    setup_readiness_error(&[card(id, status, "A required part could not run")], id)
                        .unwrap();
                assert!(error.cause.contains("could not run"));
                assert!(error.suggested_action.is_some());
            }
            assert!(setup_readiness_error(&[card(id, CardStatus::Ok, "")], id).is_none());
        }
    }

    #[test]
    fn installed_but_unready_setup_fails_and_ready_setup_succeeds() {
        let jobs = crate::jobs::JobManager::new(crate::events::EventBus::new());
        for (status, expected) in [
            (CardStatus::Degraded, crate::jobs::JobState::Failed),
            (CardStatus::Ok, crate::jobs::JobState::Done),
        ] {
            let job = jobs.create("setup_matte");
            let cards = [card("matte", status, "Background removal needs repair")];
            finish_setup_after_scan(&jobs, &job.job_id, &cards, "matte", json!({}));
            let result = jobs.get(&job.job_id).unwrap();
            assert_eq!(result.state, expected);
            if status != CardStatus::Ok {
                let error = result.error.unwrap();
                assert!(!error.cause.is_empty());
                assert!(error
                    .suggested_action
                    .as_ref()
                    .is_some_and(|s| !s.is_empty()));
            }
        }
    }
}
