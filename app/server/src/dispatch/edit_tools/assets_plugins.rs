//! Effects catalogs, media search/index, plugin, asset-provider, generation, and agent-chat handlers.

use super::*;
use crate::dispatch::generated_assets::{
    copy_generation_references, generation_family_id, generation_id, normalize_variation,
    publish_generated_media, read_generation_provenance, resolve_generation_references,
    validate_generation_references, GenerationReference,
};
use crate::jobs::{run_owned, ProcessControl, ProcessTermination};
#[path = "assets_plugins/chat_review.rs"]
mod chat_review;
#[path = "assets_plugins/fetch.rs"]
mod fetch;
#[path = "assets_plugins/generation_workspace.rs"]
mod generation_workspace;
#[path = "assets_plugins/provider_chat.rs"]
mod provider_chat;

use chat_review::agent_chat_turn_review;
pub(in crate::dispatch) use fetch::assets_fetch;
pub(super) use fetch::assets_fetch_under_materialization;
#[cfg(test)]
pub(in crate::dispatch) use fetch::{
    install_assets_fetch_project_transition_gate, AssetsFetchProjectTransitionGate,
};

/// effects.list — the effects-as-data CATALOG: every `edit.effect` effect
/// with its track (video/audio), description, overlay-only flag, and parameter
/// schema (name/type/range/default). A pure read (no project needed) so a UI /
/// agent can DISCOVER effects + their params without hardcoding. Generated from
/// cut-core's `effect_specs()` (drift-guarded against ClipEffect), so it never
/// drifts from what `edit.effect` accepts.
pub(in crate::dispatch) async fn effects_list(
    _state: &AppState,
    _args: Value,
    _actor: Actor,
) -> Result<VerbResult, CutError> {
    let effects = cut_core::effect_specs();
    Ok(VerbResult::ok(json!({
        "count": effects.len(),
        "effects": serde_json::to_value(&effects)?,
    })))
}

/// transitions.list — the transitions-as-data CATALOG: every `edit.crossfade`
/// VIDEO-transition style (ffmpeg `xfade`) with its family + direction + a one-line
/// description, so a UI/agent can DISCOVER and pick a transition by look/direction
/// without hardcoding the names. A pure read (no project needed). Generated from
/// cut-core's `transition_specs()` (drift-guarded against the canonical TRANSITIONS
/// set), so it never drifts from what `edit.crossfade {transition}` accepts. Also
/// returns `categories` (the distinct families) for grouped UI.
pub(in crate::dispatch) async fn transitions_list(
    _state: &AppState,
    _args: Value,
    _actor: Actor,
) -> Result<VerbResult, CutError> {
    let specs = cut_core::transition_specs();
    let mut categories: Vec<&str> = specs.iter().map(|s| s.category).collect();
    categories.dedup(); // specs are grouped by family, so dedup gives the order
    Ok(VerbResult::ok(json!({
        "count": specs.len(),
        "categories": categories,
        "transitions": serde_json::to_value(&specs)?,
    })))
}

/// media.search — ON-DEVICE VISUAL SEARCH: find the MOMENTS in indexed
/// clips that match a query, by matching a query embedding against per-frame
/// SigLIP2 image embeddings and merging the best adjacent frames into time
/// ranges. Pass `query_vector` (an already-embedded query — the advanced/agent
/// path, and the one usable without the model) OR `query` text (which needs the
/// SigLIP2 TEXT encoder to embed). `asset` narrows to one clip; omitted searches
/// every indexed asset. Returns ranked {asset, start_ms, end_ms, peak_ms, score}.
pub(in crate::dispatch) async fn media_search(
    state: &AppState,
    args: Value,
    _actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct Args {
        query: Option<String>,
        query_vector: Option<Vec<f32>>,
        asset: Option<String>,
        top_k: Option<usize>,
        max_gap_ms: Option<u64>,
        rationale: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let top_k = a.top_k.unwrap_or(8).clamp(1, 50);
    let max_gap = a.max_gap_ms.unwrap_or(2000);

    let (proj_dir, all_assets) = {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        (
            store.dir.clone(),
            store.project.assets.keys().cloned().collect::<Vec<_>>(),
        )
    };

    // Resolve the query vector: a raw vector (advanced / no model needed) wins;
    // a text query needs the SigLIP2 text encoder (not available without the
    // indexer model) — fail with a clear, honest pointer instead of guessing.
    let (qvec, cache_runtime): (Vec<f32>, Option<crate::vissearch::Runtime>) = if let Some(v) =
        a.query_vector
    {
        // A prepared context has to validate its selected model before an
        // advanced caller can reuse a saved vector index.
        (v, crate::vissearch::native_runtime()?)
    } else if let Some(text) = a.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        // Embed the TEXT query with the SigLIP2 text tower (the same encoder the
        // index used) via the indexer's --embed-text mode. Needs the perception
        // runtime; absent → an honest setup pointer (or pass query_vector).
        let rt = crate::vissearch::runtime()?.ok_or_else(|| {
            crate::requirements::refusal(
                error_codes::UNIMPLEMENTED,
                "captions_runtime",
                "Searching by text needs Captions and transcription, which are not installed",
                "the text is turned into a search vector by the captions runtime's image-text model",
            )
            .with_suggested_action(format!(
                "{} Or pass `query_vector` for an already-embedded query.",
                cut_perception::captions_setup_action()
            ))
        })?;
        let (rt, q) = (rt, text.to_string());
        let run_rt = rt.clone();
        let outp = tokio::task::spawn_blocking(move || {
            let mut command = std::process::Command::new(&run_rt.python);
            run_rt.configure_command(&mut command);
            // One argument, so a query that starts with `-` stays the query.
            command.arg(format!("--embed-text={q}"));
            crate::dispatch::run_bounded_foreground_command(&mut command, "SigLIP2 text encoder")
        })
        .await
        .map_err(|e| {
            CutError::new(
                error_codes::SIDECAR,
                "text-embed task panicked",
                e.to_string(),
            ).with_suggested_action("Check system.doctor for the captions runtime, then retry media.search with query text or pass query_vector instead.")
        })?
        .map_err(|e| {
            CutError::new(
                error_codes::SIDECAR,
                "could not run the text encoder",
                e.to_string(),
            ).with_suggested_action("Check system.doctor for the captions runtime, then retry media.search with query text or pass query_vector instead.")
        })?;
        if !outp.status.success() {
            return Err(CutError::new(
                error_codes::SIDECAR,
                "the SigLIP2 text encoder failed",
                String::from_utf8_lossy(&outp.stderr)
                    .lines()
                    .last()
                    .unwrap_or("")
                    .to_string(),
            ).with_suggested_action("Check system.doctor for the captions runtime, then retry media.search with query text or pass query_vector instead."));
        }
        // Wire discipline: the JSON is the LAST {…} line on stdout.
        let stdout = String::from_utf8_lossy(&outp.stdout);
        let line = stdout
            .lines()
            .rev()
            .find(|l| l.trim_start().starts_with('{'))
            .unwrap_or("");
        let parsed: Value = serde_json::from_str(line).map_err(|e| {
            CutError::new(
                error_codes::SIDECAR,
                "text encoder returned non-JSON",
                e.to_string(),
            ).with_suggested_action("Retry media.search with query_vector, or check the captions runtime in system.doctor before searching by text again.")
        })?;
        let vector = parsed
            .get("v")
            .and_then(|x| x.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|n| n.as_f64().map(|f| f as f32))
                    .collect::<Vec<f32>>()
            })
            .filter(|vec| !vec.is_empty())
            .ok_or_else(|| {
                CutError::new(
                    error_codes::SIDECAR,
                    "text encoder returned no vector",
                    "expected {\"v\":[...]}",
                ).with_suggested_action("Retry media.search with query_vector, or check the captions runtime in system.doctor before searching by text again.")
            })?;
        (vector, Some(rt))
    } else {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "no query",
            "neither query nor query_vector was supplied",
        )
        .with_suggested_action("Pass query text or a query_vector to media.search."));
    };

    // When an asset is named, it MUST be a real project asset — both so the
    // result is meaningful and so `asset` can't traverse paths via the embeddings
    // filename (load_index joins it into <proj>/embeddings/<asset>.json).
    let targets: Vec<String> = match a.asset {
        Some(x) => {
            if !all_assets.iter().any(|id| id == &x) {
                return Err(CutError::new(
                    error_codes::NOT_FOUND,
                    format!("unknown asset '{x}'"),
                    "the asset id is not among the open project's imported media",
                ).with_suggested_action("Pass an asset id from project.state to media.search, or omit asset to search all imported media."));
            }
            vec![x]
        }
        None => all_assets,
    };
    let mut hits: Vec<Value> = Vec::new();
    let mut indexed_any = false;
    for aid in &targets {
        let Some(index) =
            crate::vissearch::load_index_for_runtime(&proj_dir, aid, cache_runtime.as_ref())
        else {
            continue;
        };
        indexed_any = true;
        let found = crate::vissearch::search(&index, &qvec, top_k, max_gap)
            .map_err(|e| CutError::new(error_codes::INVALID_ARGS, "visual search failed", e)
                .with_suggested_action("Call media.index_status for this asset, rebuild its index with media.index if needed, then retry media.search."))?;
        for h in found {
            hits.push(json!({
                "asset": aid, "start_ms": h.start_ms, "end_ms": h.end_ms,
                "peak_ms": h.peak_ms, "score": h.score,
            }));
        }
    }
    if !indexed_any {
        return Err(CutError::new(
            error_codes::NOT_FOUND,
            "no visual-search index for the requested asset(s)",
            "none of the requested assets has been prepared for visual search",
        )
        .with_suggested_action(
            "Call media.index with the asset id, then retry media.search after indexing finishes.",
        ));
    }
    // Rank across assets by score desc, keep top_k.
    hits.sort_by(|x, y| {
        let sx = x["score"].as_f64().unwrap_or(0.0);
        let sy = y["score"].as_f64().unwrap_or(0.0);
        sy.partial_cmp(&sx).unwrap_or(std::cmp::Ordering::Equal)
    });
    hits.truncate(top_k);
    Ok(VerbResult::ok(json!({ "count": hits.len(), "hits": hits })))
}

/// media.index_status — read which project assets already have persisted
/// visual-search indexes. This is intentionally model-free: reopening a project
/// should show prior indexes as searchable without reinstalling/rerunning the
/// SigLIP2 indexer.
pub(in crate::dispatch) async fn media_index_status(
    state: &AppState,
    args: Value,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        asset: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let (proj_dir, all_assets) = {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        (
            store.dir.clone(),
            store.project.assets.keys().cloned().collect::<Vec<_>>(),
        )
    };
    let targets: Vec<String> = match a.asset {
        Some(x) => {
            if !all_assets.iter().any(|id| id == &x) {
                return Err(CutError::new(
                    error_codes::NOT_FOUND,
                    format!("unknown asset '{x}'"),
                    "the asset id is not among the open project's imported media",
                ).with_suggested_action("Pass an asset id from project.state to media.index_status, or omit asset to inspect all indexes."));
            }
            vec![x]
        }
        None => all_assets,
    };
    let prepared_runtime = crate::vissearch::native_runtime()?;
    let mut assets = Vec::new();
    for aid in targets {
        let Some(index) =
            crate::vissearch::load_index_for_runtime(&proj_dir, &aid, prepared_runtime.as_ref())
        else {
            continue;
        };
        assets.push(json!({
            "asset": aid,
            "indexed_frames": index.frames.len(),
            "dim": index.dim,
            "model": index.model,
            "path": crate::vissearch::index_path(&proj_dir, &aid).display().to_string(),
        }));
    }
    Ok(VerbResult::ok(json!({
        "count": assets.len(),
        "assets": assets,
    })))
}

/// media.index — build the visual-search index for an asset: sample its
/// frames + embed each with the SigLIP2 image encoder → `embeddings/<asset>.json`
/// (then media.search can find moments by content). The indexer is optional: it
/// needs the local perception runtime and a SigLIP2 model. Absent → an actionable
/// setup error (core editing + search of an existing index work without it).
/// Requires an open project.
pub(in crate::dispatch) async fn media_index(
    state: &AppState,
    args: Value,
    _actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct Args {
        asset: String,
        /// Frames per second to sample for embedding (default ~1.0).
        fps: Option<f64>,
        rationale: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let fps = a.fps.unwrap_or(1.0).clamp(0.1, 8.0);
    let (proj_dir, src_path) = {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        let asset = store.project.assets.get(&a.asset).ok_or_else(|| {
            CutError::new(
                error_codes::NOT_FOUND,
                format!("unknown asset '{}'", a.asset),
                "the requested asset is not imported into this project",
            ).with_suggested_action("Pass an asset id from project.state to media.index, or import the media with media.import first.")
        })?;
        // Absolute, so the indexer never reads the path as one of its options.
        (
            store.dir.clone(),
            crate::dispatch::media::asset_source_path(&store.dir, asset),
        )
    };
    let rt = crate::vissearch::runtime()?.ok_or_else(|| {
        crate::requirements::refusal(
            error_codes::SIDECAR,
            "captions_runtime",
            "Building the visual search index needs Captions and transcription, which are not installed",
            "media.index runs the captions runtime's image model. Core editing and search of an already-built index work without it.",
        )
        .with_suggested_action(cut_perception::captions_setup_action())
    })?;
    let out = crate::vissearch::prepare_index_output_path(&proj_dir, &a.asset)
        .map_err(|e| CutError::new(error_codes::IO, "prepare embeddings index", e.to_string())
            .with_suggested_action("Check write access to the open project's folder, then retry media.index for this asset."))?;
    // One-shot indexer: python siglip_index.py <in> <out.json> --model M --fps F
    // --asset ID. Runs off the async runtime (frame extract + ONNX inference).
    let (in_s, out_s, asset_id) = (src_path.clone(), out.clone(), a.asset.clone());
    let run_rt = rt.clone();
    let status = tokio::task::spawn_blocking(move || {
        let mut command = std::process::Command::new(&run_rt.python);
        run_rt.configure_command(&mut command);
        command
            .arg(&in_s)
            .arg(&out_s)
            .arg("--fps")
            .arg(format!("{fps}"))
            .arg("--asset")
            .arg(&asset_id)
            .arg("--max-index-bytes")
            .arg(crate::vissearch::MAX_VISUAL_INDEX_BYTES.to_string());
        crate::dispatch::run_bounded_foreground_command(&mut command, "SigLIP2 indexer")
    })
    .await
    .map_err(|e| {
        CutError::new(error_codes::SIDECAR, "indexer task panicked", e.to_string())
            .with_suggested_action(
            "Check system.doctor for the captions runtime, then retry media.index for this asset.",
        )
    })?
    .map_err(|e| {
        CutError::new(
            error_codes::SIDECAR,
            "could not run the indexer",
            e.to_string(),
        )
        .with_suggested_action(
            "Check system.doctor for the captions runtime, then retry media.index for this asset.",
        )
    })?;
    if !status.status.success() {
        let stderr = String::from_utf8_lossy(&status.stderr);
        let detail = stderr
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .map(|line| line.chars().take(400).collect::<String>())
            .unwrap_or_else(|| format!("siglip_index.py exited with {}", status.status));
        return Err(CutError::new(
            error_codes::SIDECAR,
            "the visual-search indexer failed",
            detail,
        ).with_suggested_action("Check the captions runtime in system.doctor and the source asset in project.state, then retry media.index."));
    }
    let mut index =
        crate::vissearch::load_index_checked(&proj_dir, &a.asset).map_err(|detail| {
            CutError::new(
                error_codes::SIDECAR,
                "the indexer output is invalid",
                detail,
            )
            .with_suggested_action(
                "Run media.index again for this asset to rebuild its visual index.",
            )
        })?;
    if rt.is_native_context() {
        rt.stamp_index(&mut index).map_err(|error| {
            CutError::new(
                error_codes::SIDECAR,
                "native visual index provenance failed",
                error,
            ).with_suggested_action("Check the captions runtime in system.doctor, then rebuild this asset's index with media.index.")
        })?;
        crate::vissearch::save_index(&proj_dir, &index).map_err(|error| {
            CutError::new(
                error_codes::IO,
                "persist native visual index provenance",
                error.to_string(),
            ).with_suggested_action("Restore write access to the project's index folder, then run media.index again for this asset.")
        })?;
    }
    Ok(VerbResult::ok(json!({
        "asset": a.asset,
        "indexed_frames": index.frames.len(),
        "dim": index.dim,
        "model": index.model,
        "path": out.display().to_string(),
    })))
}

/// plugins.list — list the registered PLUGINS: each is a permission-
/// scoped subset of the verb registry {name, version, description, provides,
/// consumes, enabled}. A pure read. The asset providers + matte runtime are the
/// first capabilities re-expressed as plugins.
pub(in crate::dispatch) async fn plugins_list(
    _state: &AppState,
    _args: Value,
    _actor: Actor,
) -> Result<VerbResult, CutError> {
    Ok(VerbResult::ok(crate::plugins::list_json()))
}

/// plugins.enable — enable or disable a plugin, persisted. A disabled
/// plugin fails closed: every plugins.call under its name is rejected.
pub(in crate::dispatch) async fn plugins_enable(
    _state: &AppState,
    args: Value,
    _actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct Args {
        name: String,
        /// true = enable (default), false = disable.
        enabled: Option<bool>,
        rationale: Option<String>,
    }
    let a: Args = parse_args(args)?;
    if crate::plugins::find(&a.name).is_none() {
        return Err(CutError::new(
            error_codes::NOT_FOUND,
            format!("unknown plugin '{}'", a.name),
            "the named plugin is not registered in this Cut installation",
        )
        .with_suggested_action(
            "Call plugins.list and pass a listed plugin name to plugins.enable.",
        ));
    }
    let enabled = a.enabled.unwrap_or(true);
    let update = crate::plugins::set_enabled(&a.name, enabled).map_err(|e| {
        CutError::new(
            error_codes::IO,
            "could not persist the plugin state",
            e.to_string(),
        ).with_suggested_action("Check write access to Cut's settings folder, then retry plugins.enable with this plugin name.")
    })?;
    Ok(VerbResult::ok(json!({
        "name": a.name,
        "enabled": enabled,
        "permission_state": if update.recovered { "recovered" } else { "ready" },
    })))
}

/// plugins.call — the SCOPED-DISPATCH gateway: run `verb` with `args`
/// UNDER plugin `plugin`'s identity, ONLY if the plugin is enabled AND the verb
/// is within its declared scope (provides ∪ consumes). Out-of-scope or disabled
/// → rejected (guardrail). This is how "a plugin is callable only within its
/// scope" is enforced — the host re-dispatches through the SAME verb registry
/// (no parallel API), so the inner verb behaves identically, just permission-
/// fenced. Returns the inner verb's envelope under {plugin, verb, result}.
pub(in crate::dispatch) async fn plugins_call(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct Args {
        plugin: String,
        verb: String,
        args: Option<Value>,
        rationale: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let manifest = crate::plugins::find(&a.plugin).ok_or_else(|| {
        CutError::new(
            error_codes::NOT_FOUND,
            format!("unknown plugin '{}'", a.plugin),
            "the named plugin is not registered in this Cut installation",
        )
        .with_suggested_action("Call plugins.list and pass a listed plugin name to plugins.call.")
    })?;
    match crate::plugins::access(&a.plugin) {
        crate::plugins::PluginAccess::Enabled => {}
        crate::plugins::PluginAccess::Disabled => {
            return Err(CutError::new(
                error_codes::GUARDRAIL,
                format!("plugin '{}' is disabled", a.plugin),
                "the saved permission for this plugin is disabled",
            ).with_suggested_action("Call plugins.enable with this plugin name and enabled:true, then retry plugins.call."));
        }
        crate::plugins::PluginAccess::Blocked(problem) => {
            let state = match problem {
                crate::plugins::PermissionStateProblem::Corrupt => "corrupt",
                crate::plugins::PermissionStateProblem::Unavailable => "unavailable",
            };
            return Err(CutError::new(
                error_codes::GUARDRAIL,
                format!("plugin permission state is {state}; all plugins are blocked"),
                format!("saved plugin permissions are {state}, so no plugin is allowed"),
            ).with_suggested_action(format!("Call plugins.list, then repair the '{}' grant with plugins.enable using name:'{}' and enabled:true.", a.plugin, a.plugin)));
        }
    }
    // A plugin can never reach the plugin-control surface (no privilege games).
    if a.verb.starts_with("plugins.") {
        return Err(CutError::new(
            error_codes::GUARDRAIL,
            "plugins.* cannot be invoked through plugins.call",
            "plugins.call cannot list plugins or change their permissions",
        ).with_suggested_action("Call plugins.list or plugins.enable directly for plugin controls; use plugins.call only for scoped capability verbs."));
    }
    if !crate::plugins::in_scope(manifest, &a.verb) {
        return Err(CutError::new(
            error_codes::GUARDRAIL,
            format!("verb '{}' is outside plugin '{}' scope", a.verb, a.plugin),
            format!(
                "plugin '{}' provides {:?} and consumes {:?}",
                a.plugin, manifest.provides, manifest.consumes
            ),
        ).with_suggested_action("Call plugins.list and choose a verb listed for this plugin before calling plugins.call."));
    }
    // In scope + enabled → re-dispatch through the SAME registry (the inner verb
    // is fully arg-checked + routed exactly as a direct call). Box::pin breaks
    // the async-fn recursion (plugins.call → dispatch → … → plugins.call is
    // already blocked above, so this is bounded one level).
    let inner = Box::pin(dispatch(
        state,
        &a.verb,
        a.args.unwrap_or_else(|| json!({})),
        Actor {
            kind: cut_core::ActorKind::Agent,
            name: format!("plugin:{}", a.plugin),
            via: format!("plugins.call/{}", actor.via),
            request: actor.request.clone(),
        },
    ))
    .await;
    if !inner.ok {
        return Ok(inner);
    }
    Ok(VerbResult::ok(json!({
        "plugin": a.plugin,
        "verb": a.verb,
        "result": serde_json::to_value(&inner)?,
    })))
}

/// assets.providers — list the pluggable ASSET PROVIDERS: each entry is
/// {name, kinds, needs_key, network, note}. A pure read (no project needed) so a
/// UI / agent can discover where to search before calling assets.search.
pub(in crate::dispatch) async fn assets_providers(
    _state: &AppState,
    _args: Value,
    _actor: Actor,
) -> Result<VerbResult, CutError> {
    Ok(VerbResult::ok(
        json!({ "providers": crate::providers::provider_info() }),
    ))
}

/// assets.search — search a provider for media. Stateless (no project
/// needed). `kind` ∈ {audio,image,video} (default audio); `dir` is required for
/// local_folder. Returns normalized hits {provider,id,title,kind,creator,license,
/// license_url,source_url,download_url,filetype,duration_ms,filesize,attribution,
/// requires_attribution}. The blocking network/fs work runs off the async runtime.
pub(in crate::dispatch) async fn assets_search(
    state: &AppState,
    args: Value,
    _actor: Actor,
) -> Result<VerbResult, CutError> {
    let _ = state;
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct Args {
        provider: String,
        q: String,
        kind: Option<String>,
        limit: Option<usize>,
        /// local_folder only: the folder to search.
        dir: Option<String>,
        rationale: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let kind = a.kind.clone().unwrap_or_else(|| "audio".to_string());
    let limit = a.limit.unwrap_or(12);
    let (provider, q, kind_c, dir) = (a.provider.clone(), a.q.clone(), kind.clone(), a.dir.clone());
    let hits = tokio::task::spawn_blocking(move || {
        crate::providers::search(&provider, &q, &kind_c, limit, dir.as_deref())
    })
    .await
    .map_err(|e| CutError::new(error_codes::IO, "search task panicked", e.to_string())
        .with_suggested_action("Retry assets.search with this provider and query; if it fails again, choose another provider from assets.providers."))??;
    let hits_json: Vec<Value> = hits.iter().map(|h| h.to_json()).collect();
    Ok(VerbResult::ok(json!({
        "provider": a.provider,
        "kind": kind,
        "count": hits.len(),
        "hits": hits_json,
    })))
}

#[cfg(test)]
#[path = "assets_plugins/agent_chat_project_binding_tests.rs"]
mod agent_chat_project_binding_tests;

/// Natural-language editing through one verified local provider route. The
/// handler drops project locks before launch, attributes every MCP edit, echoes
/// validated asset/evidence identities, and always returns an explicit success
/// or structured failure. Provider containment details live in `chat::broker`.
pub(in crate::dispatch) async fn agent_chat(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        message: String,
        #[serde(default)]
        attachments: Vec<String>,
        #[serde(default)]
        evidence_ids: Vec<String>,
        evidence_index_id: Option<String>,
        target: Option<crate::chat::timeline_target::TimelineTarget>,
        agent: Option<String>,
        model: Option<String>,
        timeout_ms: Option<u64>,
        #[serde(default)]
        conversation_id: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let msg = a.message.trim().to_string();
    if msg.is_empty() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "empty chat message",
            "the message has no text after whitespace is removed",
        )
        .with_suggested_action(
            "Pass a nonempty message to agent.chat, such as 'add a marker at 1 second'.",
        ));
    }
    // A turn's attachments, baseline, MCP edits, and review must all refer to
    // the same open project. project.open/create/close take this same gate; hold
    // it until the provider exits and its attributed op-log tail is reviewed.
    let (project_dir, project_identity) = {
        let project = state.project.read().await;
        let store = project.as_ref().ok_or_else(no_project)?;
        (store.dir.clone(), path_free_project_identity(store)?)
    };
    let _project_transition = state.project_transition.lock().await;
    {
        let project = state.project.read().await;
        let store = project.as_ref().ok_or_else(no_project)?;
        if store.dir != project_dir || path_free_project_identity(store)? != project_identity {
            return Err(CutError::new(
                error_codes::CONFLICT,
                "Agent Chat project changed before the turn started",
                "the request belongs to a different open project",
            )
            .with_suggested_action(
                "Open the project where this Agent Chat turn began, then start a new turn there.",
            ));
        }
    }
    // Resolve references and the immutable target before the provider starts.
    let (attachments, timeline_target) =
        crate::chat::timeline_target_admission::validate_request_scope(
            state,
            &a.attachments,
            a.target,
        )
        .await?;
    let evidence_index_id = crate::dispatch::media_intelligence::validate_evidence_attachments(
        state,
        a.evidence_index_id.as_deref(),
        &a.evidence_ids,
    )
    .await?;
    let plan = json!({
        "request": &msg,
        "reference_ids": &attachments,
        "evidence_ids": &a.evidence_ids,
        "evidence_index_id": &evidence_index_id,
        "target": &timeline_target,
        "policy": ["inspect the open project", "apply only reversible editing verbs", "return op-log receipts"],
    });
    let suffix = {
        use std::sync::atomic::{AtomicU64, Ordering};
        static C: AtomicU64 = AtomicU64::new(0);
        C.fetch_add(1, Ordering::Relaxed)
    };
    let turn_id = format!("chat-{}-{suffix}", std::process::id());
    let target_json = timeline_target
        .as_ref()
        .and_then(|t| serde_json::to_value(t).ok());
    let (chat_session, history_context) = crate::chat::conversations::begin_turn(
        state,
        &project_dir,
        a.conversation_id.as_deref(),
        &actor,
        &turn_id,
        &msg,
        a.agent.as_deref(),
        a.model.as_deref(),
        &attachments,
        &a.evidence_ids,
        evidence_index_id.as_deref(),
        target_json.as_ref(),
    )
    .await?;
    let res = agent_chat_execute(
        state,
        actor,
        &msg,
        &attachments,
        &a.evidence_ids,
        &evidence_index_id,
        &timeline_target,
        a.agent.as_deref(),
        a.model.as_deref(),
        a.timeout_ms,
        &plan,
        &project_dir,
        &turn_id,
        history_context.as_deref(),
    )
    .await;
    match res {
        Ok(mut vr) => {
            if let Some(body) = vr.result.as_mut() {
                chat_session
                    .finish(a.agent.as_deref(), a.model.as_deref(), body)
                    .await?;
            }
            Ok(vr)
        }
        Err(err) => {
            let mut err_body = json!({
                "ok": false,
                "error": err.code,
                "reply": err.message,
            });
            let _ = chat_session
                .finish(a.agent.as_deref(), a.model.as_deref(), &mut err_body)
                .await;
            Err(err)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn agent_chat_execute(
    state: &AppState,
    actor: Actor,
    msg: &str,
    attachments: &[String],
    evidence_ids: &[String],
    evidence_index_id: &Option<String>,
    timeline_target: &Option<crate::chat::timeline_target::TimelineTarget>,
    requested_agent: Option<&str>,
    model: Option<&str>,
    timeout_ms: Option<u64>,
    plan: &Value,
    project_dir: &Path,
    turn_id: &str,
    history_context: Option<&str>,
) -> Result<VerbResult, CutError> {
    // Every non-success path is an explicit HTTP-200 result that the UI renders.
    let fail = |error: &str,
                reason: String,
                agent: Option<String>,
                actions: Vec<Value>,
                agent_message: Option<String>,
                detail: Option<String>,
                review: Option<Value>|
     -> Result<VerbResult, CutError> {
        Ok(VerbResult::ok(json!({
            "ok": false,
            "agent": agent,
            "reply": reason.clone(),
            "reason": reason,
            "error": error,
            "actions": actions,
            "attachments": attachments,
            "evidence_ids": evidence_ids,
            "evidence_index_id": evidence_index_id,
            "target": timeline_target,
            "agent_message": agent_message,
            "detail": detail,
            "plan": plan,
            "review": review,
            "cost_usd": Value::Null,
        })))
    };
    // Do not quietly fall through from an explicitly requested provider whose
    // Pick the first installed provider with an implemented Agent Chat route.
    let Some(agent) = crate::chat::pick_agent(requested_agent) else {
        // Detection is resolve_agent-based (process PATH first, THEN the explicit
        // install-dir ladder incl. grok's off-PATH ~/.grok/bin / a Finder-stripped
        // .app's Homebrew dirs) — so a detected-but-off-PATH agent is NOT
        // mis-reported as missing here.
        let installed: Vec<&str> = crate::chat::CHAT_AGENTS
            .iter()
            .copied()
            .filter(|x| crate::chat::detect(x))
            .collect();
        let reason = if let Some(req) = requested_agent {
            if crate::chat::CHAT_AGENTS.contains(&req) {
                format!(
                    "{req} is not available on this machine — install it and sign in to use it for \
                     chat (looked on PATH and in the standard install dirs). Detected agents: {installed:?}."
                )
            } else {
                format!(
                    "'{req}' is not a supported Agent Chat provider — choose Claude, Codex, Grok, or Antigravity. \
                     Detected agents: {installed:?}."
                )
            }
        } else if installed.is_empty() {
            "no supported coding-agent CLI was found (looked beyond PATH too: ~/.local/bin, \
             Homebrew, ~/.grok/bin). Install Claude Code, Codex, Grok, or Antigravity and sign in to use Agent Chat."
                .into()
        } else {
            format!(
                "no ready Claude, Codex, Grok, or Antigravity Agent Chat route is available. Detected CLIs: \
                 {installed:?}."
            )
        };
        return fail(
            "not_available",
            reason,
            requested_agent.map(String::from),
            vec![],
            None,
            None,
            None,
        );
    };
    let provider_child = match crate::chat::provider_child_command(agent) {
        Ok(command) if command.available() => command,
        Ok(_) => {
            return fail(
                "not_available",
                format!("{agent} is not available on this machine"),
                Some(agent.into()),
                vec![],
                None,
                None,
                None,
            );
        }
        Err(reason) => {
            return fail(
                "not_available",
                format!("{agent} was not admitted by the provider runtime context: {reason}"),
                Some(agent.into()),
                vec![],
                None,
                None,
                None,
            );
        }
    };
    // The cutd binary that will serve `cutd mcp` (same build as this serve).
    let cutd_exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "cutd".into());
    // The addr the spawned `cutd mcp` must proxy verbs to = THIS serve (so the
    // agent edits the project the UI shows, not whichever serve last wrote the
    // shared discovery file). The provider launch policy passes these values to
    // the Cut MCP child without changing the user's CLI credentials.
    let proxy_addr = state
        .addr
        .read()
        .await
        .clone()
        .unwrap_or_else(crate::httpc::server_addr);
    let turn_actor_name = turn_id.to_string();
    let proxy_actor = format!("agent:{turn_actor_name}:agent.chat");
    let workspace = match crate::chat::broker::IsolatedWorkspace::create() {
        Ok(workspace) => workspace,
        Err(reason) => {
            return fail(
                "not_available",
                reason,
                Some(agent.into()),
                vec![],
                None,
                None,
                None,
            );
        }
    };
    let ws = workspace.path().to_path_buf();
    let launch_env = match provider_chat::launch_environment(
        agent,
        &provider_child,
        &ws,
        &proxy_addr,
        &proxy_actor,
    ) {
        Ok(environment) => environment,
        Err(reason) => {
            return fail(
                "not_available",
                reason,
                Some(agent.into()),
                vec![],
                None,
                None,
                None,
            );
        }
    };
    let mcp_path = ws.join("mcp.json");
    if let Err(e) = std::fs::write(
        &mcp_path,
        serde_json::to_vec(&crate::chat::mcp_config(&cutd_exe)).unwrap_or_default(),
    ) {
        let _ = std::fs::remove_dir_all(&ws);
        return Err(
            CutError::new(error_codes::IO, "write mcp config", e.to_string())
                .with_suggested_action(
                "Check write access to Cut's temporary workspace, then retry the Agent Chat turn.",
            ),
        );
    }
    let agent_path = provider_child.executable().to_string_lossy().into_owned();
    if let Err(reason) =
        crate::chat::broker::verify_installed_agent(agent, &provider_child, &launch_env, &ws).await
    {
        // A probe that only ran out of time says nothing about the provider:
        // report it as a timeout with the action "try again", not as a
        // capability the provider lacks.
        let category = if reason.timed_out() {
            "timeout"
        } else {
            "unsupported_capability"
        };
        return fail(
            category,
            reason.to_string(),
            Some(agent.into()),
            vec![],
            None,
            None,
            None,
        );
    }
    let Some(cmd) = crate::chat::build_command(
        agent,
        &agent_path,
        &mcp_path.to_string_lossy(),
        &cutd_exe,
        &proxy_addr,
        &proxy_actor,
        model,
    ) else {
        let _ = std::fs::remove_dir_all(&ws);
        return fail(
            "not_available",
            format!("agent '{agent}' has no chat command construction"),
            Some(agent.into()),
            vec![],
            None,
            None,
            None,
        );
    };
    // Provider config files are workspace-local; canonical settings/login stay untouched.
    for (rel, contents) in &cmd.config_files {
        let cfg_path = ws.join(rel);
        if let Some(parent) = cfg_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(e) = std::fs::write(&cfg_path, contents) {
            let _ = std::fs::remove_dir_all(&ws);
            return Err(CutError::new(
                error_codes::IO,
                "write agent MCP config",
                e.to_string(),
            ).with_suggested_action("Check write access to Cut's temporary workspace, then retry the Agent Chat turn."));
        }
    }
    let prompt = crate::chat::build_prompt_with_history(
        msg,
        attachments,
        evidence_index_id.as_deref(),
        evidence_ids,
        timeline_target.as_ref(),
        history_context,
    );
    let timeout =
        std::time::Duration::from_millis(timeout_ms.unwrap_or(180_000).clamp(10_000, 600_000));
    // Claude and Codex receive the prompt on stdin. Grok reads a prompt file;
    // Antigravity's current CLI requires the prompt as the final --print value.
    let resolved_args: Vec<String> = if cmd.via_stdin {
        cmd.args.clone()
    } else {
        let needs_file = cmd.args.iter().any(|arg| arg == "__PROMPT_FILE__");
        let prompt_file = needs_file.then(|| ws.join("prompt.txt"));
        if let Some(path) = &prompt_file {
            if let Err(e) = std::fs::write(path, &prompt) {
                let _ = std::fs::remove_dir_all(&ws);
                return Err(CutError::new(
                    error_codes::IO,
                    "write prompt file",
                    e.to_string(),
                ).with_suggested_action("Check write access to Cut's temporary workspace, then retry the Agent Chat turn."));
            }
        }
        let pfs = prompt_file.map(|path| path.to_string_lossy().into_owned());
        cmd.args
            .iter()
            .map(|x| {
                if x == "__PROMPT_FILE__" {
                    pfs.clone().unwrap_or_default()
                } else if x == "__PROMPT_TEXT__" {
                    prompt.clone()
                } else {
                    x.clone()
                }
            })
            .collect()
    };
    let mut command = provider_child.tokio_command(&resolved_args).map_err(|e| {
        CutError::new(
            error_codes::INVALID_ARGS,
            format!("cannot launch the {agent} CLI safely: {e}"),
            "the resolved Windows batch shim received an unsafe path or argument",
        ).with_suggested_action("Move the project to a path without special shell characters, then start a new Agent Chat turn.")
    })?;
    launch_env.apply_with_admitted_environment(&mut command, provider_child.admitted_environment());
    command
        .current_dir(&ws)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    // A raw op id is a stable history reference for project.diff/revert, so the
    // normal case needs no synthetic checkpoint op. Only an empty log needs one
    // to create a valid baseline before the agent can edit.
    let existing_baseline = {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        store.log.read_all()?.last().map(|op| op.op_id.clone())
    };
    let (baseline, checkpoint) = if let Some(op_id) = existing_baseline {
        (op_id, None)
    } else {
        let checkpoint_result = Box::pin(dispatch(
            state,
            "project.checkpoint",
            json!({
                "name": format!("before-{turn_id}"),
                "rationale": "auto: establish an empty-project baseline for Agent Chat",
            }),
            actor.clone(),
        ))
        .await;
        if !checkpoint_result.ok {
            let _ = std::fs::remove_dir_all(&ws);
            return Ok(checkpoint_result);
        }
        let checkpoint = checkpoint_result
            .result
            .as_ref()
            .and_then(|result| result["checkpoint"]["id"].as_str())
            .unwrap_or_default()
            .to_string();
        let checkpoint_op = checkpoint_result
            .result
            .as_ref()
            .and_then(|result| result["checkpoint"]["at_op"].as_str())
            .unwrap_or_default()
            .to_string();
        (checkpoint_op, Some(checkpoint))
    };
    // Derive the tail boundary from the exact baseline op, never from a later
    // log length. A human edit can land between selecting the baseline and
    // spawning the agent; it must remain in the tail so revert_safe is false.
    let ops_before = {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        store
            .log
            .read_all()?
            .iter()
            .position(|op| op.op_id == baseline)
            .map(|index| index + 1)
            .ok_or_else(|| {
                CutError::new(
                    error_codes::CONFLICT,
                    "the project history changed before Agent Chat started",
                    format!("the selected baseline {baseline} is no longer in the open project"),
                )
                .with_suggested_action("retry the Agent Chat turn against the current project")
            })?
    };
    let control = ProcessControl::for_operation(timeout);
    let out = run_owned(
        &mut command,
        cmd.via_stdin.then_some(prompt.as_bytes()),
        &control,
    )
    .await;
    let _ = std::fs::remove_dir_all(&ws);

    let out = match out {
        Ok(output) => output,
        Err(error) => {
            let (actions, review) = agent_chat_turn_review(
                state,
                project_dir,
                ops_before,
                &baseline,
                &turn_actor_name,
                turn_id,
                checkpoint.as_deref(),
            )
            .await?;
            let (kind, reason) = match error.termination() {
                Some(ProcessTermination::DeadlineExceeded) => (
                    "timeout",
                    format!(
                        "the {agent} agent timed out after {}s — it may have been waiting for an \
                         approval or login that can't be given headlessly (a non-interactive run has \
                         no one to answer a prompt). Try a simpler request, raise timeout_ms, or \
                         confirm the agent is signed in.",
                        timeout.as_secs()
                    ),
                ),
                Some(ProcessTermination::Cancelled(reason)) => (
                    "cancelled",
                    format!("the {agent} agent was canceled ({})", reason.label()),
                ),
                None => (
                    "cli_error",
                    format!("the {} CLI could not be read to completion: {error}", cmd.cmd),
                ),
            };
            return fail(
                kind,
                reason,
                Some(agent.into()),
                actions,
                None,
                None,
                Some(review),
            );
        }
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let result = crate::chat::parse_result(&stdout);
    let (actions, review) = agent_chat_turn_review(
        state,
        project_dir,
        ops_before,
        &baseline,
        &turn_actor_name,
        turn_id,
        checkpoint.as_deref(),
    )
    .await?;

    // SUCCESS = the turn LANDED at least one edit (the op-log grew). This is the
    // proven path (claude split/fade/speed/title/fade-out, each landing + undoable);
    // Edits are receipts — if they landed, the turn worked, regardless of a noisy
    // exit code. The additive plan/review fields make the turn inspectable and
    // group-revertible without changing the established reply/actions contract.
    if !actions.is_empty() {
        return Ok(VerbResult::ok(json!({
            "ok": true,
            "agent": agent,
            "reply": result.reply,
            "actions": actions,
            "attachments": attachments,
            "evidence_ids": evidence_ids,
            "evidence_index_id": evidence_index_id,
            "target": timeline_target,
            "plan": plan,
            "review": review,
            "cost_usd": result.cost_usd,
        })));
    }

    // NO edit landed → never report a silent success. Classify WHY (blocked / auth /
    // cli_error / ran-but-no-change) and return a structured error the UI renders,
    // carrying the agent's OWN final message on the no-change path so the user sees
    // the reason (a refusal, "couldn't find a clip at 2s", an answer to a question…).
    let (error_kind, reason) =
        crate::chat::classify_failure(agent, &stdout, &stderr, out.status.success(), &result.reply);
    let agent_message = {
        let r = result.reply.trim();
        if r.is_empty()
            || r == "(the agent returned no message)"
            || r == "(no output from the agent CLI)"
        {
            None
        } else {
            Some(result.reply.clone())
        }
    };
    let detail = {
        let t = stderr.trim();
        if t.is_empty() {
            None
        } else {
            let n = t.chars().count();
            Some(t.chars().skip(n.saturating_sub(400)).collect::<String>())
        }
    };
    fail(
        error_kind,
        reason,
        Some(agent.into()),
        actions,
        agent_message,
        detail,
        Some(review),
    )
}

struct GenerationScratch(PathBuf);

impl Drop for GenerationScratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// On Windows a plain Grok image_gen failed from the deep project-cache cwd and
/// completed from a short cwd in a controlled direct comparison. Keep the
/// prompt and output in GenerationScratch; move only the provider cwd to an
/// empty OS temp directory that this guard removes when the scope ends.
struct GenerationProviderWorkingDirectory {
    path: PathBuf,
    _temporary: Option<tempfile::TempDir>,
}

impl GenerationProviderWorkingDirectory {
    fn new(
        provider: &str,
        kind: &str,
        has_references: bool,
        project_workspace: &Path,
    ) -> std::io::Result<Self> {
        if provider == "grok" && kind == "image" && !has_references {
            let temporary = tempfile::Builder::new().prefix("cut-grok-").tempdir()?;
            return Ok(Self {
                path: temporary.path().to_path_buf(),
                _temporary: Some(temporary),
            });
        }
        Ok(Self {
            path: project_workspace.to_path_buf(),
            _temporary: None,
        })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod generation_provider_working_directory_tests {
    use super::*;

    #[test]
    fn plain_grok_image_uses_empty_temporary_cwd_and_cleans_it_on_drop() {
        let project = tempfile::tempdir().unwrap();
        let workspace = project.path().join("cache/gen/runs/owned");
        std::fs::create_dir_all(&workspace).unwrap();
        let output = workspace.join("generated.png");
        let prompt_file = workspace.join("prompt.txt");
        let temporary_path = {
            let working =
                GenerationProviderWorkingDirectory::new("grok", "image", false, &workspace)
                    .unwrap();
            assert!(working.path().is_absolute());
            assert_ne!(working.path(), workspace);
            assert_eq!(std::fs::read_dir(working.path()).unwrap().count(), 0);
            let command = crate::gen::build_command(
                "grok",
                "image",
                false,
                working.path().to_str().unwrap(),
                None,
            )
            .unwrap();
            assert_eq!(
                command
                    .args
                    .windows(2)
                    .find(|args| args[0] == "--cwd")
                    .unwrap()[1],
                working.path().to_str().unwrap()
            );
            // The provider cwd changes; both durable generation paths stay project-local.
            assert!(output.starts_with(project.path()));
            assert!(prompt_file.starts_with(project.path()));
            working.path().to_path_buf()
        };
        assert!(!temporary_path.exists());
        assert!(workspace.exists());
    }

    #[test]
    fn other_generation_routes_keep_the_project_workspace() {
        let project = tempfile::tempdir().unwrap();
        let workspace = project.path().join("runs");
        std::fs::create_dir_all(&workspace).unwrap();
        for (provider, kind, has_references) in [
            ("grok", "video", false),
            ("grok", "image", true),
            ("codex", "image", false),
            ("antigravity", "image", false),
        ] {
            let working =
                GenerationProviderWorkingDirectory::new(provider, kind, has_references, &workspace)
                    .unwrap();
            assert_eq!(working.path(), workspace);
            assert!(working._temporary.is_none());
        }
    }
}

fn generation_metadata(
    id: &str,
    family_id: &str,
    provider: &str,
    kind: &str,
    model: Option<&str>,
    prompt: &str,
    variation: Option<&str>,
    references: &[GenerationReference],
    created_at_ms: Option<u64>,
    reused: bool,
    provenance_path: &Path,
) -> Value {
    let references = references
        .iter()
        .map(|reference| {
            json!({
                "asset_id": reference.asset_id,
                "content_hash": reference.content_hash,
                "kind": reference.kind,
            })
        })
        .collect::<Vec<_>>();
    json!({
        "schema": "shellx-cut/generated-asset/2",
        "generation_id": id,
        "family_id": family_id,
        "provider": provider,
        "kind": kind,
        "model": model,
        "prompt": prompt,
        "variation": variation,
        "references": references,
        "created_at_ms": created_at_ms,
        "reused": reused,
        "cost_usd": null,
        "cost_note": if reused { "reused existing generated media; provider CLI was not run" } else { "provider price is not reported by this CLI; check the provider account" },
        "provenance_path": provenance_path.display().to_string(),
    })
}

fn write_generation_provenance(path: &Path, metadata: &Value, hash: &str) -> Result<(), CutError> {
    let mut document = metadata.clone();
    document["content_hash"] = json!(hash);
    crate::output_paths::write_output_atomic(path, serde_json::to_vec_pretty(&document)?)
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
enum GenerationPlacementArgs {
    Insert {
        track: String,
        at_ms: u64,
        duration_ms: u64,
    },
    Replace {
        target_clip: String,
    },
}

#[derive(Clone)]
enum PreparedGenerationPlacement {
    Insert {
        target_clip: String,
        track: String,
        at_ms: u64,
        duration_ms: u64,
        placeholder_asset: String,
        placeholder_path: PathBuf,
    },
    Replace {
        target_clip: String,
        track: String,
        duration_ms: u64,
    },
}

impl PreparedGenerationPlacement {
    fn target_clip(&self) -> &str {
        match self {
            Self::Insert { target_clip, .. } | Self::Replace { target_clip, .. } => target_clip,
        }
    }

    fn duration_ms(&self) -> u64 {
        match self {
            Self::Insert { duration_ms, .. } | Self::Replace { duration_ms, .. } => *duration_ms,
        }
    }

    fn public_json(&self, state: &str) -> Value {
        match self {
            Self::Insert {
                target_clip,
                track,
                at_ms,
                duration_ms,
                ..
            } => json!({
                "mode": "insert",
                "target_clip": target_clip,
                "track": track,
                "at_ms": at_ms,
                "duration_ms": duration_ms,
                "state": state,
            }),
            Self::Replace {
                target_clip,
                track,
                duration_ms,
            } => json!({
                "mode": "replace",
                "target_clip": target_clip,
                "track": track,
                "duration_ms": duration_ms,
                "state": state,
            }),
        }
    }
}

#[derive(serde::Deserialize)]
struct AssetsGenerateArgs {
    prompt: String,
    kind: Option<String>,
    provider: String,
    model: Option<String>,
    #[serde(default)]
    references: Vec<String>,
    variation: Option<String>,
    placement: Option<GenerationPlacementArgs>,
    timeout_ms: Option<u64>,
    #[allow(dead_code)]
    rationale: Option<String>,
}

async fn wait_for_internal_import(state: &AppState, job_id: &str) -> Result<(), CutError> {
    for _ in 0..200 {
        let Some(job) = state.jobs.get(job_id) else {
            return Err(CutError::new(
                error_codes::NOT_FOUND,
                "pending placeholder import job disappeared",
                job_id.to_string(),
            ).with_suggested_action("Check jobs.list for the placeholder import, then start assets.generate again if it is absent."));
        };
        match job.state {
            crate::jobs::JobState::Done => return Ok(()),
            crate::jobs::JobState::Failed => {
                return Err(job.error.unwrap_or_else(|| {
                    CutError::new(
                        error_codes::IO,
                        "pending placeholder could not be prepared",
                        "the placeholder import failed without an error record",
                    ).with_suggested_action("Check jobs.status for the placeholder import job, then retry assets.generate placement in the open project.")
                }))
            }
            crate::jobs::JobState::Queued | crate::jobs::JobState::Running => {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
    }
    let _ = state.jobs.abort(job_id).await;
    Err(CutError::new(
        error_codes::IO,
        "pending placeholder import timed out",
        "the local placeholder did not become editable within 10 seconds",
    ).with_suggested_action("Check jobs.status for the placeholder import, then retry assets.generate placement after it finishes."))
}

fn unlink_generation_placeholder(project_dir: &Path, path: &Path) -> Result<bool, String> {
    let metadata = std::fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
        return Err("placeholder source is no longer a regular file".into());
    }
    let root = project_dir
        .join("assets/placeholders")
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let source = path.canonicalize().map_err(|error| error.to_string())?;
    if source.parent() != Some(root.as_path()) {
        return Err("placeholder source escaped the project placeholder directory".into());
    }
    std::fs::remove_file(&source).map_err(|error| error.to_string())?;
    Ok(true)
}

async fn remove_generation_placeholder(
    state: &AppState,
    project_dir: &Path,
    asset: &str,
    path: &Path,
    actor: Actor,
) -> (Value, Vec<String>) {
    match media_remove(
        state,
        json!({
            "asset": asset,
            "rationale": "remove replaced generated-media placeholder",
        }),
        actor,
    )
    .await
    {
        Ok(removed) if removed.ok => {
            let op_ids = removed.op_ids.unwrap_or_default();
            match unlink_generation_placeholder(project_dir, path) {
                Ok(true) => (json!({"removed": true, "source_deleted": true}), op_ids),
                Ok(false) => (json!({"removed": true, "source_deleted": false}), op_ids),
                Err(error) => (
                    json!({"removed": true, "source_deleted": false, "warning": error}),
                    op_ids,
                ),
            }
        }
        Ok(removed) => {
            let warning = removed
                .error
                .as_ref()
                .map(|error| error.message.as_str())
                .unwrap_or("placeholder asset cleanup failed");
            (
                json!({"removed": false, "warning": warning, "error": removed.error}),
                vec![],
            )
        }
        Err(error) => (
            json!({"removed": false, "warning": error.message, "error": error}),
            vec![],
        ),
    }
}

async fn cleanup_abandoned_generation_placeholder(
    state: &AppState,
    project_dir: &Path,
    placement: &PreparedGenerationPlacement,
    actor: Actor,
) -> (Value, Vec<String>) {
    let PreparedGenerationPlacement::Insert {
        target_clip,
        placeholder_asset,
        placeholder_path,
        ..
    } = placement
    else {
        return (Value::Null, vec![]);
    };
    let still_reserved = {
        let guard = state.project.read().await;
        guard.as_ref().is_some_and(|store| {
            store
                .project
                .find_clip(target_clip)
                .and_then(|(track_id, index)| store.project.track(track_id).map(|track| &track.clips[index]))
                .is_some_and(|clip| {
                    matches!(clip, cut_core::Clip::Media(media) if media.asset == *placeholder_asset)
                })
        })
    };
    if still_reserved {
        return (
            json!({"removed": false, "retained_for_retry": true}),
            vec![],
        );
    }
    remove_generation_placeholder(
        state,
        project_dir,
        placeholder_asset,
        placeholder_path,
        actor,
    )
    .await
}

async fn prepare_generation_placement(
    state: &AppState,
    requested: Option<&GenerationPlacementArgs>,
    generation_id: &str,
    actor: Actor,
) -> Result<Option<PreparedGenerationPlacement>, CutError> {
    let Some(requested) = requested else {
        return Ok(None);
    };
    let (project, _, project_dir, _) = snapshot(state).await?;
    // Reserving a placeholder spans its import job and the timeline insert.
    // Keep the captured project current across both commits and cleanup.
    let project_transition = state.project_transition.lock().await;
    require_generation_project(state, &project_dir).await?;
    match requested {
        GenerationPlacementArgs::Replace { target_clip } => {
            let (track_id, index) = project.find_clip(target_clip).ok_or_else(|| {
                CutError::new(
                    error_codes::NOT_FOUND,
                    format!("no replacement target clip '{target_clip}'"),
                    "the replacement clip id is absent from the timeline",
                ).with_suggested_action("Choose an existing video media clip id from project.state for placement.target_clip, then retry assets.generate.")
                .with_clip(target_clip)
            })?;
            let track = project.track(track_id).expect("find_clip track exists");
            if track.kind != cut_core::TrackKind::Video {
                return Err(CutError::new(
                    error_codes::INVALID_ARGS,
                    format!("replacement target '{target_clip}' is not on a video track"),
                    "generated image/video placement requires a video media clip",
                )
                .with_suggested_action("Choose a clip on a video track for placement.target_clip, then retry assets.generate.")
                .with_clip(target_clip));
            }
            cut_core::locked_track::require_unlocked(track)?;
            let cut_core::Clip::Media(clip) = &track.clips[index] else {
                return Err(CutError::new(
                    error_codes::INVALID_ARGS,
                    format!("replacement target '{target_clip}' is not a media clip"),
                    "the selected target is a gap or another non-media clip",
                ).with_suggested_action("Choose a video or image media clip from project.state for placement.target_clip, then retry assets.generate.")
                .with_clip(target_clip));
            };
            Ok(Some(PreparedGenerationPlacement::Replace {
                target_clip: target_clip.clone(),
                track: track.id.clone(),
                duration_ms: cut_core::Clip::Media(clip.clone()).timeline_duration_ms(),
            }))
        }
        GenerationPlacementArgs::Insert {
            track,
            at_ms,
            duration_ms,
        } => {
            if *duration_ms == 0 || *duration_ms > 3_600_000 {
                return Err(CutError::new(
                    error_codes::INVALID_ARGS,
                    "generated-media insertion duration must be between 1ms and 1 hour",
                    format!("duration_ms was {duration_ms}"),
                )
                .with_suggested_action(
                    "Pass placement.duration_ms from 1 to 3600000 to assets.generate.",
                ));
            }
            let target = project.track(track).ok_or_else(|| {
                CutError::new(
                    error_codes::NOT_FOUND,
                    format!("no target track '{track}'"),
                    "the requested placement track is absent from this project",
                ).with_suggested_action("Choose an existing video track id from project.state for placement.track, then retry assets.generate.")
            })?;
            if target.kind != cut_core::TrackKind::Video {
                return Err(CutError::new(
                    error_codes::INVALID_ARGS,
                    format!("track '{track}' is not a video track"),
                    "generated image/video placement requires a video track",
                ).with_suggested_action("Choose a video track id from project.state for placement.track, then retry assets.generate."));
            }
            cut_core::locked_track::require_unlocked(target)?;

            let placeholder_dir = crate::output_paths::ensure_plain_project_relative_dir(
                &project_dir,
                Path::new("assets/placeholders"),
            )?;
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let placeholder_path =
                placeholder_dir.join(format!("pending-{generation_id}-{nonce}.png"));
            let scale = (1920.0 / f64::from(project.settings.width.max(1)))
                .min(1080.0 / f64::from(project.settings.height.max(1)))
                .min(1.0);
            let width = (f64::from(project.settings.width) * scale).round().max(1.0) as u32;
            let height = (f64::from(project.settings.height) * scale)
                .round()
                .max(1.0) as u32;
            let cx = width / 2;
            let cy = height / 2;
            let ring = width.min(height).saturating_div(9).max(28);
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">
<rect width="{width}" height="{height}" fill="#17191d"/>
<path d="M0 {cy}H{width}M{cx} 0V{height}" stroke="#2b3038" stroke-width="2"/>
<rect x="3" y="3" width="{}" height="{}" rx="8" fill="none" stroke="#4b5563" stroke-width="6"/>
<circle cx="{cx}" cy="{cy}" r="{ring}" fill="#20242a" stroke="#8b97a8" stroke-width="8" stroke-dasharray="18 14"/>
<path d="M{cx} {}V{cy}L{} {}" fill="none" stroke="#d9e0ea" stroke-width="10" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"##,
                width.saturating_sub(6),
                height.saturating_sub(6),
                cy.saturating_sub(ring / 2),
                cx.saturating_add(ring / 3),
                cy.saturating_add(ring / 5),
            );
            let stage = tempfile::Builder::new()
                .prefix(".cut-placeholder-")
                .suffix(".png")
                .tempfile_in(&placeholder_dir)?;
            let (_, staged_path) = stage.keep().map_err(|error| error.error)?;
            if let Err(error) = cut_media::mask::render_svg_png(&svg, width, height, &staged_path) {
                let _ = std::fs::remove_file(&staged_path);
                return Err(error);
            }
            crate::output_paths::publish_output_atomic(&staged_path, &placeholder_path)?;

            let imported: VerbResult = crate::dispatch::media::media_import_under_transition(
                state,
                json!({
                    "path": placeholder_path.display().to_string(),
                    "proxy": false,
                    "expected_project_dir": project_dir.display().to_string(),
                    "rationale": format!("pending generated media {generation_id}"),
                }),
                actor.clone(),
                &project_transition,
            )
            .await
            .into();
            if !imported.ok {
                let _ = std::fs::remove_file(&placeholder_path);
                return Err(imported.error.unwrap_or_else(|| {
                    CutError::new(
                        error_codes::IO,
                        "pending placeholder import failed",
                        "media.import returned no error detail",
                    ).with_suggested_action("Check jobs.list for the import job, then retry assets.generate placement if no placeholder was imported.")
                }));
            }
            let imported_result = imported.result.unwrap_or_default();
            let placeholder_asset = imported_result
                .get("asset_id")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    CutError::new(
                        error_codes::IO,
                        "pending placeholder import returned no asset id",
                        "the media.import result was incomplete",
                    ).with_suggested_action("Check project.state for the placeholder asset, then retry assets.generate placement if it is absent.")
                })?
                .to_string();
            let import_job = imported_result
                .get("job_id")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    CutError::new(
                        error_codes::IO,
                        "pending placeholder import returned no job id",
                        "the media.import result was incomplete",
                    ).with_suggested_action("Check jobs.list for the placeholder import, then retry assets.generate placement if no import job exists.")
                })?;
            if let Err(error) = wait_for_internal_import(state, import_job).await {
                let _ =
                    media_remove(state, json!({"asset": placeholder_asset}), actor.clone()).await;
                let _ = unlink_generation_placeholder(&project_dir, &placeholder_path);
                return Err(error);
            }

            let inserted = edit_insert(
                state,
                json!({
                    "asset": placeholder_asset,
                    "track": track,
                    "at_ms": at_ms,
                    "duration_ms": duration_ms,
                    "rationale": format!("reserve timeline slot for generated media {generation_id}"),
                }),
                actor.clone(),
            )
            .await;
            let inserted = match inserted {
                Ok(result) if result.ok => result,
                Ok(result) => {
                    let _ = media_remove(state, json!({"asset": placeholder_asset}), actor).await;
                    let _ = unlink_generation_placeholder(&project_dir, &placeholder_path);
                    return Err(result.error.unwrap_or_else(|| {
                        CutError::new(
                            error_codes::IO,
                            "pending placeholder could not be inserted",
                            "edit.insert returned no error detail",
                        ).with_suggested_action("Check project.state for the placeholder clip, then retry assets.generate placement if it is absent.")
                    }));
                }
                Err(error) => {
                    let _ = media_remove(state, json!({"asset": placeholder_asset}), actor).await;
                    let _ = unlink_generation_placeholder(&project_dir, &placeholder_path);
                    return Err(error);
                }
            };
            let target_clip = inserted
                .result
                .as_ref()
                .and_then(|result| result.get("clip_id"))
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    CutError::new(
                        error_codes::IO,
                        "pending placeholder insert returned no clip id",
                        "the edit.insert result was incomplete",
                    ).with_suggested_action("Check project.state for the placeholder clip before retrying assets.generate placement.")
                })?
                .to_string();
            Ok(Some(PreparedGenerationPlacement::Insert {
                target_clip,
                track: track.clone(),
                at_ms: *at_ms,
                duration_ms: *duration_ms,
                placeholder_asset,
                placeholder_path,
            }))
        }
    }
}

async fn apply_generated_placement(
    state: &AppState,
    mut outcome: VerbResult,
    placement: Option<&PreparedGenerationPlacement>,
    kind: &str,
    expected_project_dir: &Path,
    actor: Actor,
) -> VerbResult {
    let Some(placement) = placement else {
        return outcome;
    };
    let Some(asset_id) = outcome
        .result
        .as_ref()
        .and_then(|result| result.get("asset_id"))
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return outcome;
    };

    // Probe, replacement, and placeholder cleanup form one project-bound
    // materialization. The expected owner check and edits share this gate.
    let project_transition = state.project_transition.lock().await;

    let placement_result = async {
        require_generation_project(state, expected_project_dir).await?;
        if kind == "video" {
            crate::dispatch::media::media_probe_under_transition(
                state,
                json!({"asset": asset_id}),
                &project_transition,
            )
            .await?;
        }
        #[cfg(test)]
        wait_for_generated_placement_gate(placement.target_clip()).await;
        let mut replace_args = json!({
            "target_clip": placement.target_clip(),
            "asset": asset_id,
            "link_audio": false,
            "rationale": "place completed generated media into its reserved timeline slot",
        });
        if kind == "image" {
            replace_args["source_out_ms"] = json!(placement.duration_ms());
        }
        edit_replace(state, replace_args, actor.clone()).await
    }
    .await;

    match placement_result {
        Ok(applied) if applied.ok => {
            let mut op_ids = outcome.op_ids.take().unwrap_or_default();
            op_ids.extend(applied.op_ids.clone().unwrap_or_default());
            let cleanup = if let PreparedGenerationPlacement::Insert {
                placeholder_asset,
                placeholder_path,
                ..
            } = placement
            {
                let (cleanup, cleanup_ops) = remove_generation_placeholder(
                    state,
                    expected_project_dir,
                    placeholder_asset,
                    placeholder_path,
                    actor,
                )
                .await;
                op_ids.extend(cleanup_ops);
                cleanup
            } else {
                Value::Null
            };
            if let Some(result) = outcome.result.as_mut() {
                let mut placed = placement.public_json("applied");
                placed["edit"] = applied.result.unwrap_or(Value::Null);
                placed["cleanup"] = cleanup;
                result["placement"] = placed;
            }
            if !op_ids.is_empty() {
                outcome.op_ids = Some(op_ids);
            }
        }
        Ok(applied) => {
            let (cleanup, cleanup_ops) = cleanup_abandoned_generation_placeholder(
                state,
                expected_project_dir,
                placement,
                actor,
            )
            .await;
            if !cleanup_ops.is_empty() {
                outcome
                    .op_ids
                    .get_or_insert_with(Vec::new)
                    .extend(cleanup_ops);
            }
            if let Some(result) = outcome.result.as_mut() {
                let mut placed = placement.public_json("failed");
                placed["error"] = serde_json::to_value(applied.error).unwrap_or(Value::Null);
                placed["cleanup"] = cleanup;
                result["placement"] = placed;
            }
        }
        Err(error) => {
            let (cleanup, cleanup_ops) = cleanup_abandoned_generation_placeholder(
                state,
                expected_project_dir,
                placement,
                actor,
            )
            .await;
            if !cleanup_ops.is_empty() {
                outcome
                    .op_ids
                    .get_or_insert_with(Vec::new)
                    .extend(cleanup_ops);
            }
            if let Some(result) = outcome.result.as_mut() {
                let mut placed = placement.public_json("failed");
                placed["error"] = serde_json::to_value(error).unwrap_or(Value::Null);
                placed["cleanup"] = cleanup;
                result["placement"] = placed;
            }
        }
    }
    outcome
}

#[cfg(test)]
#[derive(Clone)]
struct GeneratedPlacementGate {
    clip: String,
    before_edit: std::sync::Arc<tokio::sync::Notify>,
    resume: std::sync::Arc<tokio::sync::Notify>,
}

#[cfg(test)]
fn generated_placement_gate() -> &'static std::sync::Mutex<Option<GeneratedPlacementGate>> {
    static GATE: std::sync::OnceLock<std::sync::Mutex<Option<GeneratedPlacementGate>>> =
        std::sync::OnceLock::new();
    GATE.get_or_init(|| std::sync::Mutex::new(None))
}

#[cfg(test)]
async fn wait_for_generated_placement_gate(clip: &str) {
    let gate = generated_placement_gate()
        .lock()
        .unwrap()
        .as_ref()
        .filter(|gate| gate.clip == clip)
        .cloned();
    if let Some(gate) = gate {
        gate.before_edit.notify_one();
        gate.resume.notified().await;
    }
}

async fn require_generation_project(state: &AppState, expected_dir: &Path) -> Result<(), CutError> {
    let guard = state.project.read().await;
    let store = guard.as_ref().ok_or_else(no_project)?;
    if store.dir != expected_dir {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "the project changed while generated media was queued or running",
            format!(
                "generation belongs to {}; the open project is {}",
                expected_dir.display(),
                store.dir.display()
            ),
        )
        .with_suggested_action("return to the original project and submit the generation again"));
    }
    Ok(())
}

/// assets.generate{prompt, kind? = "image", provider, model?, timeout_ms?,
/// rationale?} — enqueue image/video generation through the user's OWN agent CLI
/// Provider work is serialized and cancellable through the shared job system;
/// the completed job imports validated output like a normal upload.
pub(in crate::dispatch) async fn assets_generate(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    let a: AssetsGenerateArgs = parse_args(args)?;
    let kind = a.kind.clone().unwrap_or_else(|| "image".to_string());
    let provider = a.provider.clone();
    let variation = normalize_variation(a.variation.as_deref())?;
    let (project, _, project_dir, _) = snapshot(state).await?;
    let references = resolve_generation_references(&project, &a.references)?;
    let family_id = generation_family_id(
        &a.provider,
        &kind,
        a.model.as_deref(),
        a.prompt.trim(),
        &references,
    );
    let generation_id = generation_id(&family_id, variation.as_deref());
    let extension = if kind == "video" { "mp4" } else { "png" };
    let reusable_candidate = project_dir
        .join("assets/generated")
        .join(format!("{generation_id}.{extension}"))
        .is_file();
    if !reusable_candidate {
        if let Some(cli) = crate::gen::cli_for(&provider) {
            let child = provider_chat::generation_provider(&provider, cli)?;
            if !child.available() {
                return Err(provider_chat::generation_provider_refusal_with_ready(
                    state, &provider, &kind, false,
                )
                .await);
            }
            let cached_auth = state.doctor_cache.peek().await.as_ref().and_then(|report| {
                report
                    .cards
                    .iter()
                    .find(|card| card.id == format!("judge.{provider}"))
                    .and_then(|card| card.details.get("chat"))
                    .filter(|chat| {
                        chat.get("resolved").and_then(Value::as_str) == child.executable().to_str()
                    })
                    .and_then(|chat| chat.get("authenticated"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
            let probe_child = child.clone();
            let probe_provider = provider.clone();
            let auth = tokio::task::spawn_blocking(move || {
                crate::doctor::generation_auth_state(&probe_provider, &probe_child)
            })
            .await
            .unwrap_or("unknown");
            if auth == "no" || (auth == "unknown" && cached_auth.as_deref() == Some("no")) {
                return Err(provider_chat::generation_provider_refusal_with_ready(
                    state, &provider, &kind, true,
                )
                .await);
            }
        }
    }
    let placement =
        prepare_generation_placement(state, a.placement.as_ref(), &generation_id, actor.clone())
            .await?;
    let queued_placement = placement
        .as_ref()
        .map(|placement| placement.public_json("pending"));
    let task_references = references.clone();
    let task_variation = variation.clone();
    let task_placement = placement.clone();
    let job = state.jobs.create("asset_generate");
    let job_id = job.job_id.clone();
    let task_job_id = job_id.clone();
    let task_state = state.clone();
    state
        .jobs
        .spawn_limited(&job_id, "asset_generate", 1, async move {
            task_state.jobs.progress(
                &task_job_id,
                0.05,
                Some("starting generated-media provider".into()),
            );
            match assets_generate_run(
                &task_state,
                a,
                actor,
                project_dir,
                task_references,
                task_variation,
                task_placement,
                &task_job_id,
            )
            .await
            {
                Ok(outcome) if outcome.ok => {
                    let result = outcome.result.unwrap_or_else(|| json!({"ok": false}));
                    if result.get("ok").and_then(Value::as_bool) == Some(false) {
                        let reason = result
                            .get("reason")
                            .and_then(Value::as_str)
                            .unwrap_or("generation did not produce an asset");
                        task_state.jobs.fail(
                            &task_job_id,
                            CutError::new(
                                "generation_failed",
                                reason,
                                "the provider did not produce reusable media",
                            ).with_suggested_action("Check this assets.generate job's result, then revise its prompt or provider and submit a new generation."),
                        );
                    } else if result["placement"]["state"] == "failed" {
                        // Generated, but not placed: never a plain "done".
                        let mut result = result;
                        let why = result["placement"]["error"]["message"]
                            .as_str()
                            .unwrap_or("the generated asset could not be placed on the timeline")
                            .to_string();
                        result["warnings"] =
                            json!([format!("The asset was generated but not placed: {why}")]);
                        task_state.jobs.finish_with_warnings(&task_job_id, result);
                    } else {
                        task_state.jobs.finish(&task_job_id, result);
                    }
                }
                Ok(outcome) => task_state.jobs.fail(
                    &task_job_id,
                    outcome.error.unwrap_or_else(|| {
                        CutError::new(
                            "generation_failed",
                            "generation failed",
                            "the generation worker returned no error detail",
                        ).with_suggested_action("Check jobs.status for this assets.generate job, then submit a new generation with a revised prompt or provider.")
                    }),
                ),
                Err(error) => task_state.jobs.fail(&task_job_id, error),
            }
        });
    Ok(VerbResult::ok(json!({
        "job_id": job_id,
        "generation_id": generation_id,
        "family_id": family_id,
        "provider": provider,
        "kind": kind,
        "variation": variation,
        "placement": queued_placement,
        "state": "queued",
    })))
}

async fn assets_generate_run(
    state: &AppState,
    a: AssetsGenerateArgs,
    actor: Actor,
    expected_project_dir: PathBuf,
    references: Vec<GenerationReference>,
    variation: Option<String>,
    placement: Option<PreparedGenerationPlacement>,
    generation_job_id: &str,
) -> Result<VerbResult, CutError> {
    let kind = a.kind.clone().unwrap_or_else(|| "image".to_string());

    // --- cost-free guards (NO spawn) ------------------------------------------
    let degrade = |reason: String| {
        Ok(VerbResult::ok(json!({
            "ok": false, "provider": a.provider, "kind": kind, "reason": reason,
        })))
    };
    if a.prompt.trim().is_empty() {
        return degrade("describe what to generate (prompt is empty)".into());
    }
    if crate::gen::cli_for(&a.provider).is_none() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("unknown generation provider '{}'", a.provider),
            "provider is codex (gpt-image) | grok (grok-imagine) | antigravity (image)",
        )
        .with_suggested_action(
            "Pass provider:codex, provider:grok, or provider:antigravity to assets.generate.",
        ));
    }
    if !crate::gen::supports_kind(&a.provider, &kind) {
        return degrade(format!(
            "provider '{}' does not generate {kind}",
            a.provider
        ));
    }
    let provider_cli = crate::gen::cli_for(&a.provider).expect("provider was validated above");
    let provider_child = provider_chat::generation_provider(&a.provider, provider_cli)?;
    if !provider_child.available() {
        return Err(provider_chat::generation_provider_refusal_with_ready(
            state,
            &a.provider,
            &kind,
            false,
        )
        .await);
    }

    // --- scratch workspace + exact output path under the project --------------
    let (project, _edl, dir, _at) = snapshot(state).await?;
    require_generation_project(state, &expected_project_dir).await?;
    validate_generation_references(&project, &references, &dir)?;
    let family_id = generation_family_id(
        &a.provider,
        &kind,
        a.model.as_deref(),
        a.prompt.trim(),
        &references,
    );
    let generation_id = generation_id(&family_id, variation.as_deref());
    let durable_dir = dir.join("assets/generated");
    crate::output_paths::ensure_plain_project_relative_dir(
        &dir,
        std::path::Path::new("assets/generated"),
    )?;
    let extension = if kind == "video" { "mp4" } else { "png" };
    let durable_output = durable_dir.join(format!("{generation_id}.{extension}"));
    let provenance_path = durable_dir.join(format!("{generation_id}.json"));
    if durable_output.is_file() {
        let path_is_symlink = match std::fs::symlink_metadata(&durable_output) {
            Ok(metadata) => metadata.file_type().is_symlink(),
            Err(error) => {
                provider_chat::log_generation_detail(&a.provider, &error.to_string());
                return Err(CutError::new(
                    "generation_failed",
                    "The existing generated media could not be checked. Try again or choose another provider.",
                    "the existing generated media could not be checked",
                ).with_suggested_action("Try again or choose another provider."));
            }
        };
        if path_is_symlink {
            return degrade(format!(
                "generated media {generation_id} is not reusable because its immutable path is a symlink"
            ));
        }
        let existing_hash = cut_core::hash_file(&durable_output)?;
        let same_path_asset = project
            .assets
            .iter()
            .find(|(_, asset)| Path::new(&asset.path) == durable_output);
        if let Some((_, asset)) = same_path_asset {
            if asset.hash != existing_hash {
                return degrade(format!(
                    "generated media {generation_id} changed after import; restore the original content or remove the old asset before generating again"
                ));
            }
        }
        let provenance = match read_generation_provenance(&provenance_path) {
            Ok(provenance)
                if provenance.generation_id == generation_id
                    && provenance.content_hash == existing_hash =>
            {
                provenance
            }
            Ok(_) => {
                return degrade(format!(
                    "generated media {generation_id} is not reusable because its provenance does not match the immutable file"
                ));
            }
            Err(issue) => {
                return degrade(format!(
                    "generated media {generation_id} is not reusable because its provenance is {}",
                    issue.description()
                ));
            }
        };
        let metadata = generation_metadata(
            &generation_id,
            &family_id,
            &a.provider,
            &kind,
            a.model.as_deref(),
            a.prompt.trim(),
            variation.as_deref(),
            &references,
            provenance.created_at_ms,
            true,
            &provenance_path,
        );
        if let Some((asset_id, _)) = same_path_asset {
            state.jobs.progress(
                generation_job_id,
                0.9,
                Some("reusing generated media".into()),
            );
            let reused = VerbResult::ok(json!({
                "ok": true,
                "asset_id": asset_id,
                "job_id": null,
                "generated": metadata,
            }));
            return Ok(apply_generated_placement(
                state,
                reused,
                placement.as_ref(),
                &kind,
                &expected_project_dir,
                actor,
            )
            .await);
        }

        require_generation_project(state, &expected_project_dir).await?;
        state.jobs.progress(
            generation_job_id,
            0.85,
            Some("importing reusable generated media".into()),
        );
        let import: VerbResult = media_import(
            state,
            json!({
                "path": durable_output.display().to_string(),
                "expected_project_dir": expected_project_dir.display().to_string(),
                "rationale": format!("reuse generated media {generation_id} via {}", a.provider),
            }),
            actor.clone(),
        )
        .await
        .into();
        if import.ok {
            let mut reused = import;
            if let Some(result) = reused.result.as_mut() {
                result["ok"] = json!(true);
                result["generated"] = metadata;
            }
            return Ok(apply_generated_placement(
                state,
                reused,
                placement.as_ref(),
                &kind,
                &expected_project_dir,
                actor,
            )
            .await);
        }
        if let Some(mut error) = import.error {
            error.message = format!(
                "Existing generated media {generation_id} could not be imported. {}",
                error.message
            );
            return Err(error);
        }
        return degrade(format!(
            "existing generated media {generation_id} is not reusable: import failed"
        ));
    }

    let run_nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let ws = generation_workspace::create(&dir, &format!("{generation_id}-{run_nonce}"))?;
    let _scratch = GenerationScratch(ws.clone());
    let output = ws.join(crate::gen::output_filename(&kind));
    let out_str = output.to_string_lossy().into_owned();
    let reference_paths = copy_generation_references(&project, &references, &dir, &ws)?;
    let provider_working_directory = GenerationProviderWorkingDirectory::new(
        &a.provider,
        &kind,
        !reference_paths.is_empty(),
        &ws,
    )
    .map_err(|error| {
        CutError::new(
            error_codes::IO,
            "create provider working directory",
            error.to_string(),
        )
        .with_suggested_action(
            "Check write access to Cut's temporary folder, then submit assets.generate again.",
        )
    })?;
    let provider_cwd = provider_working_directory.path();
    let provider_cwd_str = provider_cwd.to_string_lossy().into_owned();

    let cmd = crate::gen::build_command(
        &a.provider,
        &kind,
        !reference_paths.is_empty(),
        &provider_cwd_str,
        a.model.as_deref(),
    )
    .ok_or_else(|| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "no command for provider",
            "this provider and media kind have no generation command in this build",
        ).with_suggested_action("Choose provider:grok for image or video, or provider:codex or provider:antigravity for image, then retry assets.generate.")
    })?;
    let prompt =
        crate::gen::build_prompt(&a.provider, &kind, &a.prompt, &out_str, &reference_paths);
    let timeout = std::time::Duration::from_millis(
        a.timeout_ms
            .unwrap_or_else(|| crate::gen::default_timeout_ms(&a.provider))
            .clamp(10_000, 1_800_000),
    );

    state.jobs.progress(
        generation_job_id,
        0.15,
        Some(format!("running the {} provider", a.provider)),
    );

    // Codex takes the prompt on stdin, Grok through a prompt file, and
    // Antigravity through its final non-interactive --print argument.
    let mut prompt_file: Option<PathBuf> = None;
    let resolved_args: Vec<String> = match cmd.prompt_transport {
        crate::gen::PromptTransport::Stdin => cmd.args.clone(),
        crate::gen::PromptTransport::PromptFile => {
            let pf = ws.join("prompt.txt");
            std::fs::write(&pf, &prompt)
                .map_err(|e| CutError::new(error_codes::IO, "write prompt file", e.to_string())
                    .with_suggested_action("Check write access to Cut's temporary folder, then submit assets.generate again."))?;
            let pfs = pf.to_string_lossy().into_owned();
            prompt_file = Some(pf);
            cmd.args
                .iter()
                .map(|x| {
                    if x == "__PROMPT_FILE__" {
                        pfs.clone()
                    } else {
                        x.clone()
                    }
                })
                .collect()
        }
        crate::gen::PromptTransport::Argument => cmd
            .args
            .iter()
            .map(|x| {
                if x == "__PROMPT_TEXT__" {
                    prompt.clone()
                } else {
                    x.clone()
                }
            })
            .collect(),
    };

    // --- spawn the agent CLI (bounded) ----------------------------------------
    // Reuse the existing Antigravity capability probe before a potentially paid
    // request. It receives the selected child environment when admission is
    // active; Cut does not inspect, copy, or mutate auth/settings.
    if a.provider == "antigravity" {
        let environment = if provider_child.admitted_environment().is_some() {
            match crate::chat::broker::native_environment("", "")
                .with_owned_temporary_directory(&ws.join("tmp"))
            {
                Ok(environment) => environment,
                Err(reason) => return degrade(reason),
            }
        } else {
            crate::chat::broker::native_environment("", "")
        };
        if let Err(reason) = crate::chat::broker::verify_installed_agent(
            "antigravity",
            &provider_child,
            &environment,
            &ws,
        )
        .await
        {
            provider_chat::log_generation_detail(&a.provider, &reason.to_string());
            // The probe returns string diagnostics; the managed job retains
            // its typed cancellation reason independently of that diagnostic.
            if let Some(cancellation) = crate::jobs::current_job_cancellation().reason() {
                state
                    .jobs
                    .cancel_from_worker(generation_job_id, cancellation);
                return Err(CutError::new(
                    "job_cancelled",
                    format!("generation canceled ({})", cancellation.label()),
                    "the owning background job stopped the capability probe",
                ).with_suggested_action("Check jobs.status for this assets.generate job; submit a new generation if you still need the media."));
            }
            if reason.timed_out() {
                // Not a verdict on the CLI; nothing is remembered, so the next
                // request probes again.
                return degrade(reason.to_string());
            }
            return Err(CutError::new(
                "generation_failed",
                "Antigravity is not ready to generate media on this computer. Check its installation or choose another provider.",
                "Antigravity could not be prepared for generation",
            ).with_suggested_action("Check its installation or choose another provider."));
        }
    }
    let mut command = provider_child.tokio_command(&resolved_args).map_err(|e| {
        provider_chat::log_generation_detail(&a.provider, &e);
        CutError::new(
            error_codes::INVALID_ARGS,
            "The selected provider could not be started safely. Check the provider installation and project location, then try again.",
            "the selected provider could not be started safely",
        )
        .with_suggested_action(
            "Check the provider installation and project location, then try again.",
        )
    })?;
    provider_child
        .apply_admitted_environment(&mut command, &ws)
        .map_err(|error| {
            CutError::new(
                error_codes::IO,
                "prepare admitted provider temporary directory",
                error,
            )
            .with_suggested_action(
                "Check write access to Cut's temporary folder, then submit assets.generate again.",
            )
        })?;
    command.current_dir(provider_cwd);
    let control = ProcessControl::for_operation(timeout);
    let out = run_owned(
        &mut command,
        matches!(cmd.prompt_transport, crate::gen::PromptTransport::Stdin)
            .then_some(prompt.as_bytes()),
        &control,
    )
    .await;
    if let Some(pf) = &prompt_file {
        let _ = std::fs::remove_file(pf);
    }
    let out = match out {
        Ok(output) => output,
        Err(error) => {
            provider_chat::log_generation_detail(&a.provider, &error.to_string());
            match error.termination() {
            Some(ProcessTermination::DeadlineExceeded) => {
                return degrade(format!(
                    "generation timed out after {}ms",
                    timeout.as_millis()
                ))
            }
            Some(ProcessTermination::Cancelled(reason)) => {
                return Err(CutError::new(
                    "job_cancelled",
                    format!("generation canceled ({})", reason.label()),
                    "the owning background job stopped this external worker",
                ).with_suggested_action("Check jobs.status for this assets.generate job; submit a new generation if you still need the media."))
            }
            None => return Err(provider_chat::generation_no_picture(&a.provider)),
            }
        }
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let parsed_failure = crate::gen::parse_output_json(&stdout).is_some_and(|result| !result.ok);
    if !out.status.success() || !output.exists() || parsed_failure {
        let (class, _) =
            crate::chat::classify_failure(&a.provider, &stdout, &stderr, out.status.success(), "");
        provider_chat::log_generation_detail(&a.provider, &format!("{stdout}\n{stderr}"));
        if class == "auth" {
            return Err(provider_chat::generation_provider_refusal_with_ready(
                state,
                &a.provider,
                &kind,
                true,
            )
            .await);
        }
    }

    // --- parse the CLI's result + validate the file ---------------------------
    if a.provider == "grok" && kind == "image" && reference_paths.is_empty() {
        if !out.status.success() {
            let diagnostic = crate::gen::grok_image_exit_diagnostic(
                &out.stdout,
                &out.stderr,
                out.stdout_truncated,
                out.stderr_truncated,
            );
            tracing::warn!(detail = %diagnostic, "Grok generation failed");
            return Err(provider_chat::generation_no_picture(&a.provider));
        }
        let native_path = match crate::gen::grok_image_tool_path(&stdout) {
            Ok(path) => path,
            Err(reason) => {
                provider_chat::log_generation_detail(&a.provider, &reason);
                return Err(provider_chat::generation_no_picture(&a.provider));
            }
        };
        let sessions_root =
            match crate::gen::grok_sessions_root(provider_child.admitted_environment()) {
                Ok(root) => root,
                Err(reason) => {
                    provider_chat::log_generation_detail(&a.provider, &reason);
                    return Err(provider_chat::generation_no_picture(&a.provider));
                }
            };
        if let Err(reason) =
            crate::gen::copy_grok_image_tool_output(&native_path, &output, &sessions_root)
        {
            provider_chat::log_generation_detail(&a.provider, &reason);
            return Err(provider_chat::generation_no_picture(&a.provider));
        }
    } else if let Some(parsed) = crate::gen::parse_output_json(&stdout) {
        if !parsed.ok {
            return Err(provider_chat::generation_no_picture(&a.provider));
        }
    }
    if !output.exists() {
        return Err(provider_chat::generation_no_picture(&a.provider));
    }

    let probe_path = output.clone();
    let generated_probe = match run_blocking("assets.generate.probe", move || {
        cut_media::probe(&probe_path)
    })
    .await
    {
        Ok(probe) => probe,
        Err(error) => {
            provider_chat::log_generation_detail(&a.provider, &error.message);
            return Err(provider_chat::generation_no_picture(&a.provider));
        }
    };
    if generated_probe.kind != kind {
        return degrade(format!(
            "the generator returned {} media when {kind} was requested",
            generated_probe.kind
        ));
    }

    state.jobs.progress(
        generation_job_id,
        0.7,
        Some("validating generated media".into()),
    );
    require_generation_project(state, &expected_project_dir).await?;
    let (current_project, _current_edl, current_dir, _current_at) = snapshot(state).await?;
    if current_dir != expected_project_dir {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "the project changed while generated media was running",
            "return to the original project and submit the generation again",
        ).with_suggested_action("Open the project where assets.generate started, then submit the generation there again."));
    }
    validate_generation_references(&current_project, &references, &current_dir)?;

    let content_hash = publish_generated_media(&output, &durable_output)?;
    let metadata = generation_metadata(
        &generation_id,
        &family_id,
        &a.provider,
        &kind,
        a.model.as_deref(),
        a.prompt.trim(),
        variation.as_deref(),
        &references,
        Some(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        ),
        false,
        &provenance_path,
    );
    if let Err(error) = write_generation_provenance(&provenance_path, &metadata, &content_hash) {
        let _ = std::fs::remove_file(&durable_output);
        return Err(error);
    }

    // --- import the synchronously validated file; the import chain enriches it --
    require_generation_project(state, &expected_project_dir).await?;
    state.jobs.progress(
        generation_job_id,
        0.85,
        Some("importing generated media".into()),
    );
    let import: VerbResult = media_import(
        state,
        json!({
            "path": durable_output.display().to_string(),
            "expected_project_dir": expected_project_dir.display().to_string(),
            "rationale": format!("generated media {generation_id} via {}", a.provider),
        }),
        actor.clone(),
    )
    .await
    .into();
    if !import.ok {
        let _ = std::fs::remove_file(&durable_output);
        let _ = std::fs::remove_file(&provenance_path);
        if let Some(mut error) = import.error {
            error.message = format!(
                "The generated file could not be imported. {}",
                error.message
            );
            return Err(error);
        }
        return degrade(format!(
            "the generated file failed to import/probe (not valid {kind})"
        ));
    }
    let mut res = import;
    if let Some(r) = res.result.as_mut() {
        r["ok"] = json!(true);
        r["generated"] = metadata;
    }
    Ok(apply_generated_placement(
        state,
        res,
        placement.as_ref(),
        &kind,
        &expected_project_dir,
        actor,
    )
    .await)
}
