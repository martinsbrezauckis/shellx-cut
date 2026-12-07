use super::adapter_python::{apply_adapter_python_policy, resolve_adapter_runtime, AdapterRuntime};
use super::*;
use crate::jobs::{run_owned, ProcessControl, ProcessTermination};

#[path = "verify_handlers/adapter_result.rs"]
mod adapter_result;
pub(super) mod export_checks_collect;
mod judge_files;
mod judge_inputs;
pub(super) mod on_request_cache;
use judge_files::RenderReport;
pub(super) mod receipt_file;
mod rerun;
mod scope_outputs;
#[cfg(test)]
mod scopes_admission_tests;
pub(super) use rerun::{retry_verify_rerun, verify_rerun};

/// Resolve `receipts/<render_id>.json` — the explicit id, or the LATEST
/// render receipt when omitted (highest render_NNN number). Shared by every
/// render-receipt consumer; read the file with
/// [`receipt_file::render_receipt_bytes`].
pub(super) fn resolve_receipt_path(
    receipts: &Path,
    render_id: Option<&str>,
) -> Result<PathBuf, CutError> {
    let project_dir = receipts.parent().ok_or_else(|| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "invalid receipts directory",
            format!("{} has no parent project folder", receipts.display()),
        )
        .with_suggested_action("Open the project again, then repeat the render check.")
    })?;
    if super::rendering::checked_internal_dir(project_dir, Path::new("receipts"))? != receipts {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "invalid receipts directory",
            format!(
                "{} is not this project's receipts folder",
                receipts.display()
            ),
        )
        .with_suggested_action("Open the intended project and repeat the render check."));
    }
    let path = match render_id {
        Some(id) => {
            validate_receipt_id(id)?;
            receipts.join(format!("{id}.json"))
        }
        None => match receipt_file::latest_render_receipt_name(receipts)? {
            Some(n) => receipts.join(n),
            None => {
                return Err(CutError::new(
                    error_codes::NOT_FOUND,
                    "no render receipts exist yet",
                    "verify reads the receipt render.final produces",
                )
                .with_suggested_action("run render.final first"))
            }
        },
    };
    if !std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file()) {
        return Err(CutError::new(
            error_codes::NOT_FOUND,
            format!("no receipt for '{}'", render_id.unwrap_or_default()),
            format!("expected {}", path.display()),
        )
        .with_suggested_action("jobs.list shows render jobs; receipts appear when one finishes"));
    }
    Ok(path)
}

fn safe_receipt_id(id: &str) -> bool {
    !id.is_empty()
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn validate_receipt_id(id: &str) -> Result<(), CutError> {
    if safe_receipt_id(id) {
        return Ok(());
    }
    Err(CutError::new(
        error_codes::INVALID_ARGS,
        format!("invalid render_id '{id}'"),
        "render_id must be a receipt id, not a path",
    )
    .with_suggested_action("use a render id such as render_001"))
}

/// verify.checks{render_id?} — return the persisted check battery of a
/// render's receipt (render.final auto-runs the battery; this verb reads the
/// evidence). No render_id → the latest receipt.
pub(super) async fn verify_checks(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {
        render_id: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let guard = state.project.read().await;
    let store = guard.as_ref().ok_or_else(no_project)?;
    let receipts = store.receipts_dir();
    let path = resolve_receipt_path(&receipts, a.render_id.as_deref())?;
    let receipt: Value =
        serde_json::from_slice(&receipt_file::render_receipt_bytes(&receipts, &path)?)?;
    Ok(VerbResult::ok(receipt))
}

/// verify.pacing{} — on-demand pacing report for the CURRENT timeline:
/// in-editor retention/pacing critique nobody integrates). Pure structural
/// analysis of the base video track's shots (no render, no model): shot count,
/// mean/median/shortest/longest shot length, internal cuts, cuts-per-minute.
/// Advisory — the agent/editor reads it to judge pacing; never pass/fail.
pub(super) async fn verify_pacing(state: &AppState) -> Result<VerbResult, CutError> {
    let guard = state.project.read().await;
    let store = guard.as_ref().ok_or_else(no_project)?;
    let edl = cut_core::edl_from_project(&store.project);
    Ok(VerbResult::ok(cut_perception::pacing(&edl)))
}

/// verify.pregate{} — PRE-render predictive quality gate (a
/// "pre-render gate + refuse-to-present", made rigorous on our op-log). Reasons
/// over the OPEN project's CURRENT EDL + whatever per-asset perception reports
/// are ALREADY CACHED (loaded the same way score.clip/render.qc load them, but
/// MISSING reports are skipped rather than erroring — the gate works on whatever
/// facts exist) and PREDICTS the render problems with a known structural
/// signature, WITHOUT spending a render. Returns {pass, risks:[{kind, severity,
/// detail, range_ms?}], summary, ...}. pass=false IFF any high-severity risk.
/// HONEST: these are PREDICTIONS (structure + cached facts), not guarantees — a
/// clean pregate is "no KNOWN structural problem", a flagged risk is a strong
/// predictor (an intentional black outro trips empty_tail; a long single take
/// trips slideshow_risk). Read-only — no op, no render, no model.
pub(super) async fn verify_pregate(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    // No args today; parse to reject typos / unknown keys (the parse_args guard).
    #[derive(serde::Deserialize, Default)]
    struct Args {}
    let _a: Args = parse_args(args)?;

    // Snapshot the EDL + fps + referenced asset ids under a SHORT read lock, then
    // release it before loading the (disk-cached) perception reports — each
    // load_perception_report takes its own lock.
    let (edl, fps, asset_ids, project, receipts_dir, at_op) = {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        let edl = cut_core::edl_from_project(&store.project);
        let fps = store.project.settings.fps;
        let asset_ids: std::collections::BTreeSet<String> = edl
            .segments
            .iter()
            .filter_map(|s| s.asset.clone())
            .collect();
        (
            edl,
            fps,
            asset_ids,
            store.project.clone(),
            store.receipts_dir(),
            export_checks_collect::current_at_op(store),
        )
    };

    // Load whatever perception reports are CACHED; a missing/never-analyzed asset
    // is simply absent from the map (pregate degrades to EDL-only facts for it
    // and reports it as uninstrumented — never an error, never a fake fact).
    let mut reports: std::collections::BTreeMap<String, cut_perception::PerceptionReport> =
        std::collections::BTreeMap::new();
    for id in asset_ids {
        if let Ok(rep) = speech_text::load_perception_report(state, &id).await {
            reports.insert(id, rep);
        }
    }

    let report = cut_perception::pregate_with_project(
        &project,
        &edl,
        fps,
        &reports,
        cut_perception::PregateOpts::default(),
    );
    // The list of every check and its state: information beside the verdict,
    // never a reason to refuse an export.
    let list_report = report.clone();
    let export_checks = run_blocking("verify.pregate.list", move || {
        Ok::<_, CutError>(export_checks_collect::collect(
            export_checks_collect::Inputs {
                project: &project,
                edl: &edl,
                receipts: &receipts_dir,
                at_op,
                phase: cut_core::export_checks::ExportCheckPhase::BeforeExport,
                render_id: None,
                pregate: Some(&list_report),
                before_snapshot: None,
                receipt_checks: &[],
                source_errors: &Default::default(),
                memory: cut_perception::export_check_list::ResourceFact::NotEstimated,
                disk: cut_perception::export_check_list::ResourceFact::NotEstimated,
            },
        ))
    })
    .await?;
    let mut value = serde_json::to_value(report)?;
    value["export_checks"] = serde_json::to_value(export_checks)?;
    Ok(VerbResult::ok(value))
}

/// verify.captions{max_cps?, min_duration_ms?, max_duration_ms?, min_gap_ms?,
/// max_chars?} — caption-QC receipt. Reads the caption track's cues and
/// measures each against the timed-text standards (reading speed / display
/// duration / inter-cue gap / line length); thresholds default to the
/// BBC/Netflix values and are overridable per call. Read-only measurement.
pub(super) async fn verify_captions(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct Args {
        max_cps: Option<f64>,
        min_duration_ms: Option<u64>,
        max_duration_ms: Option<u64>,
        min_gap_ms: Option<u64>,
        max_chars: Option<usize>,
    }
    let a: Args = parse_args(args)?;
    let d = cut_perception::CaptionQcOpts::default();
    let opts = cut_perception::CaptionQcOpts {
        max_cps: a.max_cps.unwrap_or(d.max_cps),
        min_duration_ms: a.min_duration_ms.unwrap_or(d.min_duration_ms),
        max_duration_ms: a.max_duration_ms.unwrap_or(d.max_duration_ms),
        min_gap_ms: a.min_gap_ms.unwrap_or(d.min_gap_ms),
        max_chars: a.max_chars.unwrap_or(d.max_chars),
    };
    let guard = state.project.read().await;
    let store = guard.as_ref().ok_or_else(no_project)?;
    let cues: Vec<cut_core::CaptionClip> = store
        .project
        .tracks
        .iter()
        .filter(|t| t.kind == cut_core::TrackKind::Caption)
        .flat_map(|t| t.clips.iter())
        .filter_map(|c| match c {
            cut_core::Clip::Caption(cc) => Some(cc.clone()),
            _ => None,
        })
        .collect();
    Ok(VerbResult::ok(cut_perception::caption_qc(&cues, opts)))
}

/// verify.brand{fonts?, colors?, position?, min_size?, max_size?, aspect?} —
/// PROVE the project's stored caption styles + output
/// geometry conform to a brand spec (font allow-list, colour palette, caption
/// position, font-size bounds, output aspect). Read-only receipt; pass=true only
/// when nothing the brand pins is violated. The agent resolves against this
/// instead of overwriting brand with defaults.
pub(super) async fn verify_brand(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    #[allow(dead_code)]
    struct Args {
        fonts: Option<Vec<String>>,
        colors: Option<Vec<String>>,
        position: Option<String>,
        min_size: Option<u32>,
        max_size: Option<u32>,
        aspect: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let explicit = cut_core::BrandKit {
        fonts: a.fonts,
        colors: a.colors,
        position: a.position,
        min_size: a.min_size,
        max_size: a.max_size,
        aspect: a.aspect,
    };
    let guard = state.project.read().await;
    let store = guard.as_ref().ok_or_else(no_project)?;
    let (brand, source) = if explicit.has_constraints() {
        (
            super::brand::normalize_brand(explicit, "explicit")?,
            "explicit",
        )
    } else {
        let stored = store.project.brand.clone().ok_or_else(|| {
            CutError::new(
                error_codes::NOT_FOUND,
                "no brand kit is saved for this project",
                "verify.brand received no explicit constraints and project.brand is empty",
            )
            .with_suggested_action("save a kit with project.brand or pass explicit constraints")
        })?;
        (super::brand::normalize_brand(stored, "stored")?, "stored")
    };
    Ok(VerbResult::ok(super::brand::check_project_brand(
        &store.project,
        &brand,
        source,
    )))
}

/// verify.delivery{asset?, lexicon?, min_wpm?, max_wpm?, max_fillers_per_min?,
/// pause_gap_ms?} — verbal-pacing receipt: speaking rate (WPM), filler density,
/// longest unbroken stretch, measured over the SOURCE transcript(s). Complements
/// verify.pacing (visual). `asset` narrows to one asset; omitted aggregates
/// every asset that has a transcript. Read-only measurement.
pub(super) async fn verify_delivery(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct Args {
        asset: Option<String>,
        lexicon: Option<Vec<String>>,
        min_wpm: Option<f64>,
        max_wpm: Option<f64>,
        max_fillers_per_min: Option<f64>,
        pause_gap_ms: Option<u64>,
    }
    let a: Args = parse_args(args)?;
    let d = cut_perception::DeliveryOpts::default();
    let opts = cut_perception::DeliveryOpts {
        min_wpm: a.min_wpm.unwrap_or(d.min_wpm),
        max_wpm: a.max_wpm.unwrap_or(d.max_wpm),
        max_fillers_per_min: a.max_fillers_per_min.unwrap_or(d.max_fillers_per_min),
        pause_gap_ms: a.pause_gap_ms.unwrap_or(d.pause_gap_ms),
    };
    let lexicon: Vec<String> = a
        .lexicon
        .unwrap_or_else(|| speech_text::FILLERS.iter().map(|s| s.to_string()).collect())
        .iter()
        .map(|w| w.to_lowercase())
        .collect();
    // Which assets to measure: the named one, else every asset in the project.
    let (project_dir, at_op, asset_ids, asset_hashes) = {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        let at_op = store
            .log
            .read_all()
            .ok()
            .and_then(|ops| ops.last().map(|o| o.op_id.clone()))
            .unwrap_or_else(|| "op_000000".into());
        let ids = if let Some(id) = &a.asset {
            speech_text::check_scope(&store.project, Some(id.as_str()), None)?;
            vec![id.clone()]
        } else {
            store.project.assets.keys().cloned().collect()
        };
        let mut hashes = std::collections::BTreeMap::new();
        for id in &ids {
            if let Some(asset) = store.project.assets.get(id) {
                hashes.insert(id.clone(), asset.hash.clone());
            }
        }
        (store.dir.clone(), at_op, ids, hashes)
    };
    let mut per_asset: Vec<Vec<cut_perception::WordSpan>> = Vec::new();
    let mut load_error: Option<CutError> = None;
    for id in &asset_ids {
        match load_transcript(state, id).await {
            Ok(t) => per_asset.push(t.words),
            Err(err) if err.code != error_codes::NOT_FOUND && load_error.is_none() => {
                load_error = Some(err);
            }
            Err(_) => {}
        }
    }
    if let Some(err) = load_error {
        on_request_cache::record_delivery(
            &project_dir,
            on_request_cache::DeliveryCache {
                ts: OpRecord::now_ts(),
                at_op,
                asset: a.asset.clone(),
                asset_hashes,
                word_count: 0,
                pass: false,
                flags: Value::Null,
                wpm: None,
                filler_pct: None,
                error: Some(err.clone()),
            },
        );
        return Err(err);
    }
    // No transcript in scope: say why, never a delivery report of nothing.
    if per_asset.is_empty() {
        return Err(super::transcript_load::no_transcript_reason(
            a.asset.as_deref(),
        ));
    }
    let slices: Vec<&[cut_perception::WordSpan]> = per_asset.iter().map(|v| v.as_slice()).collect();
    let result = cut_perception::delivery(&slices, &lexicon, opts);
    on_request_cache::record_delivery(
        &project_dir,
        on_request_cache::DeliveryCache {
            ts: OpRecord::now_ts(),
            at_op,
            asset: a.asset,
            asset_hashes,
            word_count: result
                .get("word_count")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize,
            pass: result.get("pass").and_then(Value::as_bool).unwrap_or(false),
            flags: result.get("flags").cloned().unwrap_or(Value::Null),
            wpm: result.get("wpm").and_then(Value::as_f64),
            filler_pct: result.get("filler_pct").and_then(Value::as_f64),
            error: None,
        },
    );
    Ok(VerbResult::ok(result))
}

/// The one-line advice for a measured source loudness, built only from the
/// numbers. A ledger loaded from disk is rebuilt through this too, so text
/// stored in a received file is never shown. Empty when the numbers it needs
/// are missing.
pub(super) fn loudness_recommendation(
    target: f64,
    integrated_lufs: Option<f64>,
    true_peak_dbtp: Option<f64>,
    within: bool,
    tp_ok: bool,
) -> String {
    let Some(integrated) = integrated_lufs.filter(|v| v.is_finite()) else {
        return String::new();
    };
    if within && tp_ok {
        format!("ok — {integrated:.1} LUFS is within 1 LU of the {target:.0} target")
    } else if !within {
        let gap = integrated - target; // negative = quieter than target
        let dir = if gap < 0.0 { "quieter" } else { "louder" };
        format!(
            "render.final {{normalize_loudness: {target:.0}}} — source is {:.1} LU {dir} than the target",
            gap.abs()
        )
    } else if let Some(tp) = true_peak_dbtp.filter(|v| v.is_finite()) {
        format!(
            "true peak {tp:.1} dBTP exceeds -1 dBTP — render.final {{normalize_loudness: {target:.0}}} (loudnorm targets -1.5 dBTP before encoding)"
        )
    } else {
        String::new()
    }
}

/// verify.loudness{asset, target_lufs?=-14} — integrated-loudness RECEIPT for one
/// audio-bearing asset: integrated LUFS, true peak (dBTP), LRA, gating threshold,
/// the gap to `target_lufs`, and a one-line recommendation. The MEASURE half of the
/// loudness loop (the NORMALIZE half is render.final's `normalize_loudness`; a
/// rendered output's loudness is already checked by verify.checks/render.qc). A
/// fast ffmpeg `loudnorm` analysis pass — ffmpeg-only, no perception venv.
/// Read-only. Standard targets: -14 social, -16 long-form/podcast, -23 EBU R128.
pub(super) async fn verify_loudness(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct Args {
        asset: String,
        target_lufs: Option<f64>,
    }
    let a: Args = parse_args(args)?;
    let target = a.target_lufs.unwrap_or(-14.0);
    let (src, asset_hash) = asset_info(state, &a.asset).await?;
    let (project_dir, at_op) = {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        let at_op = store
            .log
            .read_all()
            .ok()
            .and_then(|ops| ops.last().map(|o| o.op_id.clone()))
            .unwrap_or_else(|| "op_000000".into());
        (store.dir.clone(), at_op)
    };
    let measured = run_blocking("verify.loudness", move || {
        cut_media::loudness::measure(&src)
    })
    .await;
    let m = match measured {
        Ok(m) => m,
        Err(err) => {
            on_request_cache::record_source_loudness(
                &project_dir,
                on_request_cache::SourceLoudnessEntry {
                    asset_id: a.asset,
                    asset_hash,
                    target_lufs: target,
                    integrated_lufs: None,
                    true_peak_dbtp: None,
                    within_tolerance: false,
                    true_peak_ok: false,
                    recommendation: String::new(),
                    error: Some(err.clone()),
                    ts: OpRecord::now_ts(),
                    at_op,
                },
            );
            return Err(err);
        }
    };
    // Tolerance: EBU R128 compliance is conventionally ±1 LU of the target.
    let gap = m.integrated_lufs - target; // negative = quieter than target
    let within = gap.abs() <= 1.0;
    // True peak should sit at or below -1 dBTP for safe delivery (no inter-sample
    // clipping after lossy encode). NaN (unmeasurable) → treat as a non-blocking ok.
    let tp_ok = !(m.true_peak_dbtp.is_finite() && m.true_peak_dbtp > -1.0);
    let integrated_r = (m.integrated_lufs * 100.0).round() / 100.0;
    let tp_r = m
        .true_peak_dbtp
        .is_finite()
        .then(|| (m.true_peak_dbtp * 100.0).round() / 100.0);
    let recommendation = loudness_recommendation(target, Some(integrated_r), tp_r, within, tp_ok);
    on_request_cache::record_source_loudness(
        &project_dir,
        on_request_cache::SourceLoudnessEntry {
            asset_id: a.asset.clone(),
            asset_hash,
            target_lufs: target,
            integrated_lufs: Some(integrated_r),
            true_peak_dbtp: tp_r,
            within_tolerance: within,
            true_peak_ok: tp_ok,
            recommendation: recommendation.clone(),
            error: None,
            ts: OpRecord::now_ts(),
            at_op,
        },
    );
    Ok(VerbResult::ok(json!({
        "asset": a.asset,
        "integrated_lufs": integrated_r,
        "true_peak_dbtp": tp_r.map(|v| json!(v)).unwrap_or(Value::Null),
        "lra": (m.lra * 100.0).round() / 100.0,
        "threshold_lufs": if m.threshold_lufs.is_finite() { json!((m.threshold_lufs * 100.0).round() / 100.0) } else { Value::Null },
        "target_lufs": target,
        "gap_lu": (gap * 100.0).round() / 100.0,
        "within_tolerance": within,
        "true_peak_ok": tp_ok,
        "recommendation": recommendation,
        "reference_targets": {"social": -14, "podcast": -16, "ebu_r128": -23},
    })))
}

/// verify.scopes{at_ms?, asset?, scope_images?, kinds?} — VIDEO-SCOPES receipt for
/// one frame: objective signal data (luma min/avg/max, clipping, broadcast-range
/// legality, saturation, white-balance cast, hue) measured with ffmpeg signalstats,
/// so the agent reads NUMBERS instead of guessing colour from a thumbnail (the
/// verify.* philosophy applied to the picture). Source: the COMPOSED timeline frame
/// at `at_ms` (default 0), or a source `asset`'s frame at `at_ms`. `scope_images:true`
/// also renders the classic scope PNGs (vectorscope/waveform/histogram — `kinds`
/// filters which) under exports/scopes/ for a human/VLM to eyeball. ffmpeg-only, no
/// perception venv. Read-only.
pub(super) async fn verify_scopes(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct Args {
        at_ms: Option<u64>,
        asset: Option<String>,
        scope_images: Option<bool>,
        kinds: Option<Vec<String>>,
        rationale: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let at_ms = a.at_ms.unwrap_or(0);
    let want_images = a.scope_images.unwrap_or(false);
    // Which scope images to render (default all three); validate names early.
    let kinds: Vec<cut_media::scopes::ScopeKind> = match &a.kinds {
        Some(ks) => ks
            .iter()
            .map(|k| {
                cut_media::scopes::ScopeKind::parse(k).ok_or_else(|| {
                    CutError::new(
                        error_codes::INVALID_ARGS,
                        format!("unknown scope kind '{k}'"),
                        format!("'{k}' is not one of the available picture scopes"),
                    )
                    .with_suggested_action("Choose vectorscope, waveform, or histogram in kinds, then check the picture again.")
                })
            })
            .collect::<Result<_, _>>()?,
        None => vec![
            cut_media::scopes::ScopeKind::Vectorscope,
            cut_media::scopes::ScopeKind::Waveform,
            cut_media::scopes::ScopeKind::Histogram,
        ],
    };
    let generation = state.frame_generation();
    let (asset_path, asset_hash, project, edl, dir, at_op) = match &a.asset {
        Some(id) => {
            let (p, h) = asset_info(state, id).await?;
            let (project, edl, dir, at_op) = snapshot(state).await?;
            if state.frame_generation() != generation {
                return Err(CutError::new(
                    cut_core::error_codes::RENDER_CANCELLED,
                    "The picture is no longer needed",
                    "The project changed while the picture was being prepared",
                )
                .with_suggested_action("Request the picture again in the open project."));
            }
            (Some(p), Some(h), project, edl, dir, at_op)
        }
        None => {
            let (project, edl, dir, at_op) =
                snapshot_for_media_io(state, "verify.scopes.nests").await?;
            super::rendering::admit_snapshot_sources(state, &project, &edl, &dir).await?;
            (None, None, project, edl, dir, at_op)
        }
    };
    let scope_outputs = scope_outputs::image_paths(&dir, at_ms, want_images, &kinds)?;
    // The frame the scopes describe is written here (kept as evidence); scope images
    // land beside it. `fence_output_path` creates the literal project-relative
    // parent after rejecting links/reparse points, so do not pre-create through
    // an untrusted project component here.
    let frame_path = fence_output_path(
        &dir,
        Some(&format!("exports/scopes/frame_{at_ms}ms.jpg")),
        "exports/scopes/frame.jpg",
        OutputPathPolicy::JPEG,
    )?;
    let source_label = if asset_path.is_some() {
        "asset"
    } else {
        "timeline"
    };
    let frame_for_receipt = frame_path.clone();
    let scope_dir = dir.clone();
    let measured = super::rendering::process::run_frame(state, &scope_dir, generation, "verify.scopes", move || {
        // 1. Materialize the frame to analyze.
        if let Some(src) = &asset_path {
            // A source asset's frame at at_ms (seek-then-decode one frame).
            let secs = format!("{:.3}", at_ms as f64 / 1000.0);
            cut_media::ffmpeg::run_ffmpeg_atomic_output(
                &[
                    "-y".into(),
                    "-ss".into(),
                    secs,
                    "-i".into(),
                    src.to_string_lossy().into_owned(),
                    "-frames:v".into(),
                    "1".into(),
                    "-update".into(),
                    "1".into(),
                    frame_path.to_string_lossy().into_owned(),
                ],
                &frame_path,
            )?;
        } else {
            // The COMPOSED timeline frame at at_ms (full project geometry, raw source).
            let jpeg = cut_media::extract_frame(&project, &edl, &dir, at_ms, None)?;
            cut_media::write_bytes_privately_and_publish(&frame_path, &jpeg).map_err(|e| {
                CutError::new(
                    cut_core::error_codes::FFMPEG,
                    "failed to write the scope frame",
                    format!("{}: {e}", frame_path.display()),
                ).with_outside_cause()
                .with_suggested_action("Check free space and write access in this project's exports folder, then check the picture again.")
            })?;
        }
        // 2. Measure signal stats.
        let scopes = cut_media::scopes::measure(&frame_path)?;
        // 3. Optionally render the scope IMAGES.
        let mut images: Vec<(String, String)> = Vec::new();
        for (kind, out) in scope_outputs {
            cut_media::scopes::render_scope(&frame_path, kind, &out)?;
            images.push((kind.key().to_string(), out.to_string_lossy().into_owned()));
        }
        Ok::<_, CutError>((scopes, images))
    })
    .await;
    let project_dir = frame_for_receipt
        .ancestors()
        .nth(3)
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let (scopes, images) = match measured {
        Ok(res) => res,
        Err(err) => {
            on_request_cache::record_signal_scopes(
                &project_dir,
                on_request_cache::SignalScopesCache {
                    ts: OpRecord::now_ts(),
                    at_op,
                    scope: source_label.into(),
                    asset_id: a.asset,
                    asset_hash,
                    at_ms,
                    pass: false,
                    flags: vec![],
                    frame: Some(frame_for_receipt.display().to_string()),
                    error: Some(err.clone()),
                },
            );
            return Err(err);
        }
    };

    // Actionable flags (the agent reads these to decide a grade fix).
    let mut flags: Vec<&str> = Vec::new();
    if scopes.clip_highlights {
        flags.push("clipped_highlights");
    }
    if scopes.clip_shadows {
        flags.push("crushed_shadows");
    }
    if !scopes.broadcast_legal {
        flags.push("illegal_levels");
    }
    if scopes.white_balance != "neutral" {
        flags.push("colour_cast");
    }
    if scopes.sat_max > 118.0 {
        flags.push("over_saturated");
    }
    let pass = scopes.broadcast_legal && !scopes.clip_highlights && !scopes.clip_shadows;
    on_request_cache::record_signal_scopes(
        &project_dir,
        on_request_cache::SignalScopesCache {
            ts: OpRecord::now_ts(),
            at_op,
            scope: source_label.into(),
            asset_id: a.asset,
            asset_hash,
            at_ms,
            pass,
            flags: flags.iter().map(|s| (*s).to_string()).collect(),
            frame: Some(frame_for_receipt.display().to_string()),
            error: None,
        },
    );
    let r2 = |x: f64| (x * 100.0).round() / 100.0;
    let mut out = json!({
        "at_ms": at_ms,
        "source": source_label,
        "frame": frame_for_receipt,
        "luma": {"min": scopes.y_min, "avg": r2(scopes.y_avg), "max": scopes.y_max},
        "clipping": {"highlights": scopes.clip_highlights, "shadows": scopes.clip_shadows},
        "broadcast_legal": scopes.broadcast_legal,
        "saturation": {"avg": r2(scopes.sat_avg), "max": r2(scopes.sat_max)},
        "white_balance": {"u_avg": r2(scopes.u_avg), "v_avg": r2(scopes.v_avg), "cast": scopes.white_balance},
        "hue": {"avg": r2(scopes.hue_avg), "med": r2(scopes.hue_med)},
        "flags": flags,
        "pass": pass,
    });
    if !images.is_empty() {
        let imgs: serde_json::Map<String, Value> = images
            .into_iter()
            .map(|(k, p)| (k, Value::String(p)))
            .collect();
        out["scopes"] = Value::Object(imgs);
    }
    Ok(VerbResult::ok(out))
}

// ---------------------------------------------------------------------------
// verify.judge — bundled subscription-CLI judge adapter wire-in. The adapter
// drives the user's own coding-agent CLI as a subprocess judge: frames and
// instrument facts in, post-filtered structured verdict out, using the user's
// existing subscription rather than API keys. CUTD_JUDGE_ADAPTER is only the
// explicit operator/test override.
// ---------------------------------------------------------------------------

/// Envelope schema tag the adapter emits and the receipt stores.
const JUDGE_SCHEMA: &str = "shellx-cut/judge-review/1";

const JUDGE_ADAPTER_REL: &str = "judge/adapters/ladder_judge.py";

fn judge_adapter_from(explicit: Option<PathBuf>, sidecar_entrypoint: &Path) -> Option<PathBuf> {
    // An explicit override is authoritative (a typo must not silently fall
    // through to a different bundled implementation) and must be absolute.
    super::adapter_location::configured_or_bundled_adapter_from(
        explicit,
        sidecar_entrypoint,
        Path::new(JUDGE_ADAPTER_REL),
    )
}

/// Locate the installed/source-tree judge adapter. Installed builds ship it
/// inside the same perception resource payload as instruments.py; source builds
/// find that payload through cut-perception's normal dev-checkout rung. The env
/// override remains the deterministic test and operator seam.
pub(super) fn find_judge_adapter() -> Option<PathBuf> {
    // Absolute only: a relative script path would be read against the current
    // folder, which may be a received project.
    let explicit = std::env::var_os("CUTD_JUDGE_ADAPTER")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    let (_, sidecar_entrypoint) = cut_perception::sidecar_paths();
    judge_adapter_from(explicit, &sidecar_entrypoint)
}

#[cfg(test)]
mod judge_adapter_contract_tests {
    use super::{judge_adapter_from, resolve_receipt_path, validate_judge_envelope, JUDGE_SCHEMA};
    use crate::provider_runtime::{python_child_launches_value, ProviderChildLaunch};
    use serde_json::json;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    #[test]
    fn wrong_receipt_folder_explains_the_next_step() {
        let dir = tempfile::tempdir().unwrap();
        let wrong = dir.path().join("other");
        let err = resolve_receipt_path(&wrong, None).unwrap_err();
        assert_eq!(
            err.suggested_action.as_deref(),
            Some("Open the intended project and repeat the render check.")
        );
    }

    #[test]
    fn bundled_adapter_is_discovered_beside_perception_entrypoint() {
        let dir = tempfile::tempdir().unwrap();
        let perception = dir.path().join("perception");
        let adapter = perception.join("judge/adapters/ladder_judge.py");
        std::fs::create_dir_all(adapter.parent().unwrap()).unwrap();
        std::fs::write(perception.join("instruments.py"), b"# fixture\n").unwrap();
        std::fs::write(&adapter, b"# fixture\n").unwrap();
        assert_eq!(
            judge_adapter_from(None, &perception.join("instruments.py")),
            Some(adapter)
        );
    }

    #[test]
    fn explicit_missing_adapter_does_not_fall_through() {
        let dir = tempfile::tempdir().unwrap();
        let perception = dir.path().join("perception");
        let adapter = perception.join("judge/adapters/ladder_judge.py");
        std::fs::create_dir_all(adapter.parent().unwrap()).unwrap();
        std::fs::write(&adapter, b"# fixture\n").unwrap();
        assert_eq!(
            judge_adapter_from(
                Some(dir.path().join("operator-typo.py")),
                &perception.join("instruments.py")
            ),
            None
        );
    }

    #[test]
    fn judge_envelope_validation_rejects_fake_completed_results() {
        let valid = json!({
            "schema": JUDGE_SCHEMA,
            "status": "completed",
            "review": {
                "verdict": "pass",
                "confidence": 0.9,
                "summary": "looks coherent",
                "issues": []
            }
        });
        assert_eq!(validate_judge_envelope(&valid), Ok("completed"));

        let invalid = json!({
            "schema": JUDGE_SCHEMA,
            "status": "completed",
            "review": null
        });
        assert!(validate_judge_envelope(&invalid)
            .unwrap_err()
            .contains("no review object"));
    }

    #[test]
    fn admitted_judge_handoff_keeps_each_child_environment_separate() {
        let launches = BTreeMap::from([
            (
                "claude".to_string(),
                ProviderChildLaunch {
                    executable: PathBuf::from("/runner/claude"),
                    entrypoint: Some(PathBuf::from("/runner/claude.mjs")),
                    environment: BTreeMap::from([
                        ("HOME".to_string(), "/runner/claude-home".to_string()),
                        ("PATH".to_string(), "/runner/claude-bin".to_string()),
                    ]),
                },
            ),
            (
                "grok".to_string(),
                ProviderChildLaunch {
                    executable: PathBuf::from("/runner/grok"),
                    entrypoint: None,
                    environment: BTreeMap::from([
                        ("HOME".to_string(), "/runner/grok-home".to_string()),
                        ("PATH".to_string(), "/runner/grok-bin".to_string()),
                    ]),
                },
            ),
            (
                "unrelated".to_string(),
                ProviderChildLaunch {
                    executable: PathBuf::from("/runner/other"),
                    entrypoint: None,
                    environment: BTreeMap::from([(
                        "HOME".to_string(),
                        "/runner/other-home".to_string(),
                    )]),
                },
            ),
        ]);
        let handoff: serde_json::Value =
            python_child_launches_value(&launches, &["claude", "codex", "antigravity", "grok"]);
        assert_eq!(handoff["schema"], "shellx-cut/provider-child-launches/1");
        assert_eq!(
            handoff["launches"]["claude"]["entrypoint"],
            "/runner/claude.mjs"
        );
        assert_eq!(
            handoff["launches"]["claude"]["environment"]["HOME"],
            "/runner/claude-home"
        );
        assert_eq!(
            handoff["launches"]["grok"]["environment"]["HOME"],
            "/runner/grok-home"
        );
        assert!(handoff["launches"].get("unrelated").is_none());
    }
}

pub(super) fn judge_cli_path() -> Option<std::ffi::OsString> {
    // The judge's own PATH: absolute folders only (a relative entry would be
    // searched against the current folder by the judge and its children).
    let mut dirs: Vec<PathBuf> =
        cut_media::toolpath::absolute_entries(std::env::var_os("PATH").as_deref());
    for binary in ["claude", "codex", "agy", "grok"] {
        let Some(parent) =
            crate::gen::resolve_agent(binary).and_then(|path| path.parent().map(Path::to_path_buf))
        else {
            continue;
        };
        if !dirs.iter().any(|dir| dir == &parent) {
            dirs.push(parent);
        }
    }
    std::env::join_paths(dirs).ok()
}

/// Build the judge's EDIT INTENT block (docs/public/JUDGE_REVIEW.md §5): the ops (verb +
/// rationale) that produced this render — everything after the PREVIOUS
/// render receipt's `at_op`, up to this receipt's `at_op`. Falls back to the
/// whole log for the first render. Budgeted: most recent 40 ops (the judge
/// needs the gist, not the log — docs/public/JUDGE_REVIEW.md §4 digest discipline).
fn judge_intent(
    store: &ProjectStore,
    receipts_dir: &Path,
    receipt: &cut_core::RenderReceipt,
) -> String {
    // Previous receipt = the highest at_op strictly below this receipt's
    // (op ids are zero-padded, so lexical compare == numeric compare).
    let mut since: Option<String> = None;
    if let Ok(rd) = std::fs::read_dir(receipts_dir) {
        // A crowded folder is walked only as far as the latest-receipt lookup
        // would walk it, and at most a fixed total of receipt text is read;
        // the intent is advisory, so the search just stops.
        let mut budget = receipt_file::MAX_EARLIER_RECEIPTS_TOTAL_BYTES;
        let mut read_budget = std::time::Duration::from_millis(1550);
        for e in rd.take(receipt_file::MAX_RECEIPT_FOLDER_ENTRIES).flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if !receipt_file::is_render_receipt_name(&name) {
                continue;
            }
            // Ordinary files only: a planted link, pipe or huge file is skipped.
            let Some(text) = receipt_file::earlier_receipt_text(&e.path(), &mut read_budget) else {
                continue;
            };
            let Some(left) = budget.checked_sub(text.len() as u64) else {
                break;
            };
            budget = left;
            let Ok(r) = serde_json::from_str::<cut_core::RenderReceipt>(&text) else {
                continue;
            };
            if r.render_id != receipt.render_id
                && r.at_op < receipt.at_op
                && since.as_deref().is_none_or(|s| r.at_op.as_str() > s)
            {
                since = Some(r.at_op);
            }
        }
    }
    let ops = store.log.read_all().unwrap_or_default();
    let mut lines: Vec<String> = ops
        .iter()
        .filter(|o| {
            o.op_id.as_str() <= receipt.at_op.as_str()
                && since
                    .as_deref()
                    .is_none_or(|cursor| o.op_id.as_str() > cursor)
        })
        .map(|o| match &o.rationale {
            Some(r) => format!("{} {} — {}", o.op_id, o.verb, r),
            None => format!("{} {}", o.op_id, o.verb),
        })
        .collect();
    let total = lines.len();
    if total > 40 {
        lines = lines.split_off(total - 40);
        lines.insert(0, format!("(… {} earlier ops omitted)", total - 40));
    }
    format!(
        "Render {} of project '{}' at op {} (preset {}). Edit ops since the previous receipt:\n{}",
        receipt.render_id,
        store.project.name,
        receipt.at_op,
        receipt.preset,
        if lines.is_empty() {
            "(none recorded)".to_string()
        } else {
            lines.join("\n")
        }
    )
}

/// Synthesize a minimal honest judge envelope for failures the adapter never
/// got the chance to report itself (script/python missing, spawn error,
/// outer timeout, garbage output). Same schema the adapter emits, so the
/// receipt's judge slot has ONE shape (docs/public/JUDGE_REVIEW.md §7 honesty semantics:
/// `not_run` = backend unavailable, `error` = attempted and failed; `review`
/// is null either way — NEVER a fabricated verdict).
fn synth_judge_envelope(status: &str, reason: String) -> Value {
    json!({
        "schema": JUDGE_SCHEMA,
        "ts": OpRecord::now_ts(),
        "backend": {"name": "cli", "provider": "claude", "watched": false, "listened": false},
        "status": status,
        "not_run_reason": reason,
        "review": null,
    })
}

fn validate_judge_envelope(envelope: &Value) -> Result<&str, String> {
    let object = envelope
        .as_object()
        .ok_or_else(|| "judge envelope must be a JSON object".to_string())?;
    if object.get("schema").and_then(Value::as_str) != Some(JUDGE_SCHEMA) {
        return Err(format!("judge envelope schema must be {JUDGE_SCHEMA}"));
    }
    let status = object
        .get("status")
        .and_then(Value::as_str)
        .ok_or_else(|| "judge envelope status is missing".to_string())?;
    if !matches!(status, "completed" | "not_run" | "error") {
        return Err(format!("unsupported judge envelope status {status:?}"));
    }
    if status == "completed" {
        let review = object
            .get("review")
            .and_then(Value::as_object)
            .ok_or_else(|| "completed judge envelope has no review object".to_string())?;
        let verdict = review
            .get("verdict")
            .and_then(Value::as_str)
            .ok_or_else(|| "completed judge review has no verdict".to_string())?;
        if !matches!(verdict, "pass" | "fail" | "needs_review") {
            return Err(format!("unsupported judge verdict {verdict:?}"));
        }
        if !review.get("confidence").is_some_and(Value::is_number) {
            return Err("completed judge review has no numeric confidence".into());
        }
        if !review.get("issues").is_some_and(Value::is_array) {
            return Err("completed judge review has no issues array".into());
        }
        if !review.get("summary").is_some_and(Value::is_string) {
            return Err("completed judge review has no summary".into());
        }
    } else if object.get("review").is_some_and(|review| !review.is_null()) {
        return Err(format!("{status} judge envelope must not carry a review"));
    }
    Ok(status)
}

/// Outcome of one adapter run: the envelope to attach (always present —
/// honesty means even failures leave a structured record on the receipt) +
/// the actionable cause when the run failed hard (job → Failed).
struct JudgeRun {
    envelope: Value,
    /// Mirrors envelope.status: "completed" | "not_run" | "error".
    status: String,
    /// Set when status == "error": the cause for jobs.fail.
    fail_cause: Option<String>,
}

/// Spawn the subscription-CLI judge adapter on a render and collect its
/// envelope. `bundle_dir` is the run folder the caller has just created; the
/// adapter writes its frames, temporary files and result only there.
/// Blocking-free: tokio::process + outer wall-clock timeout
/// (CUTD_JUDGE_TIMEOUT_S, default 360 s — a global review measures ~2.5 min;
/// the adapter's own inner CLI timeout is set 60 s shorter so the adapter
/// reports its timeout itself where possible). Both process streams are
/// captured into failure diagnostics because a CLI error envelope may be on
/// stdout rather than stderr.
async fn run_judge_adapter(
    runtime: AdapterRuntime,
    render: &Path,
    perception: Option<&Path>,
    intent: &str,
    bundle_dir: &Path,
    provider: &str,
    provider_launches: Option<
        &std::collections::BTreeMap<String, crate::provider_runtime::ProviderChildLaunch>,
    >,
) -> JudgeRun {
    // The adapter runtime is resolved at VERB time and passed in — env/config
    // must not be read inside the detached job task. A supplied native runtime
    // has already rejected script/Python overrides and cwd discovery.
    let AdapterRuntime {
        python,
        script: adapter,
        native_context,
    } = runtime;
    let adapter = adapter.as_deref();
    let Some(adapter) = adapter else {
        return JudgeRun {
            envelope: synth_judge_envelope(
                "not_run",
                "bundled judge adapter is missing or CUTD_JUDGE_ADAPTER does not point to a file — reinstall ShellX Cut or correct CUTD_JUDGE_ADAPTER; honest not_run, no backend available".into(),
            ),
            status: "not_run".into(),
            fail_cause: None,
        };
    };
    let outer_s: u64 = std::env::var("CUTD_JUDGE_TIMEOUT_S")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(360);
    let inner_s = outer_s.saturating_sub(60).max(60);
    let out_file = bundle_dir.join("envelope.json");
    // The adapter imports stdlib only, but on clean macOS a bare python spawn
    // opens Apple's Command Line Tools installer prompt. Use an explicit or
    // managed runtime there; Linux/Windows may still use PATH Python.
    let Some(python) = python else {
        return JudgeRun {
            envelope: synth_judge_envelope(
                "not_run",
                format!(
                    "no adapter Python configured (set {ENV_ADAPTER_PYTHON} or install the ShellX Cut perception runtime) — honest not_run"
                ),
            ),
            status: "not_run".into(),
            fail_cause: None,
        };
    };
    let mut cmd = tokio::process::Command::new(python);
    apply_adapter_python_policy(&mut cmd, native_context);
    cmd.arg(adapter)
        .arg("review")
        .arg("--provider") // judge backend: auto|claude|codex|antigravity|grok
        .arg(provider)
        .arg("--render")
        .arg(render)
        .arg("--intent")
        .arg(intent)
        .arg("--bundle-dir")
        .arg(bundle_dir)
        .arg("--keep-bundle") // bundle (frames + envelope) kept for audit
        .arg("--out")
        .arg(&out_file)
        .arg("--timeout")
        .arg(inner_s.to_string())
        .current_dir(bundle_dir);
    let provider_launches_input = provider_launches.map(|launches| {
        crate::provider_runtime::python_child_launches_value(
            launches,
            &["claude", "codex", "antigravity", "grok"],
        )
        .to_string()
    });
    if provider_launches_input.is_some() {
        cmd.arg("--provider-launches-stdin");
    } else if let Some(path) = judge_cli_path() {
        // Doctor and the adapter must agree about CLIs installed outside the
        // inherited PATH (for example ~/.grok/bin or Finder-launched macOS).
        cmd.env("PATH", path);
    }
    if let Some(p) = perception {
        cmd.arg("--perception").arg(p);
    }
    let control = ProcessControl::for_operation(std::time::Duration::from_secs(outer_s));
    let output = match run_owned(
        &mut cmd,
        provider_launches_input.as_deref().map(str::as_bytes),
        &control,
    )
    .await
    {
        Ok(output) => output,
        Err(error) if error.io_kind() == Some(std::io::ErrorKind::NotFound) => {
            return JudgeRun {
                envelope: synth_judge_envelope(
                    "not_run",
                    "adapter Python not found — the judge adapter cannot run; honest not_run"
                        .into(),
                ),
                status: "not_run".into(),
                fail_cause: None,
            };
        }
        Err(error) => {
            let cause = match error.termination() {
                Some(ProcessTermination::DeadlineExceeded) => format!(
                    "judge adapter exceeded the {outer_s}s wall-clock timeout (CUTD_JUDGE_TIMEOUT_S) and was stopped"
                ),
                Some(ProcessTermination::Cancelled(reason)) => {
                    format!("judge adapter canceled ({})", reason.label())
                }
                None => format!("judge adapter failed: {error}"),
            };
            return JudgeRun {
                envelope: synth_judge_envelope("error", cause.clone()),
                status: "error".into(),
                fail_cause: Some(cause),
            };
        }
    };
    if !output.status.success() {
        // Exit 2 = the adapter refused the input (e.g. perception sanity
        // check failed) before sending the full review request. Preserve both streams: some
        // judge CLIs report their structured error envelope on stdout.
        let cause = format!(
            "judge adapter exit {}: {}",
            output.status.code().unwrap_or(-1),
            adapter_result::process_diagnostics(&output.stdout, &output.stderr, 800)
        );
        return JudgeRun {
            envelope: synth_judge_envelope("error", cause.clone()),
            status: "error".into(),
            fail_cause: Some(cause),
        };
    }
    // Envelope: prefer --out (stdout also carries it, but the file survives
    // any stray prints); fall back to stdout.
    let text = judge_files::read_review_result(&out_file)
        .unwrap_or_else(|| String::from_utf8_lossy(&output.stdout).to_string());
    match serde_json::from_str::<Value>(&text) {
        Ok(envelope) => {
            let status = match validate_judge_envelope(&envelope) {
                Ok(status) => status.to_string(),
                Err(reason) => {
                    let cause = format!("judge adapter emitted an invalid envelope: {reason}");
                    return JudgeRun {
                        envelope: synth_judge_envelope("error", cause.clone()),
                        status: "error".into(),
                        fail_cause: Some(cause),
                    };
                }
            };
            if let Err(reason) = adapter_result::validate_requested_provider(&envelope, provider) {
                let cause = format!("judge adapter provider verification failed: {reason}");
                return JudgeRun {
                    envelope: synth_judge_envelope("error", cause.clone()),
                    status: "error".into(),
                    fail_cause: Some(cause),
                };
            }
            // The adapter reports its OWN failures honestly with exit 0 +
            // status error/not_run — surface error as a failed job, with the
            // adapter's reason as the cause.
            let fail_cause = (status == "error").then(|| {
                envelope
                    .get("not_run_reason")
                    .and_then(|r| r.as_str())
                    .unwrap_or("adapter reported status=error without a reason")
                    .to_string()
            });
            JudgeRun {
                envelope,
                status,
                fail_cause,
            }
        }
        Err(e) => {
            let cause = format!(
                "judge adapter emitted unparseable envelope JSON ({e}); adapter streams: {}",
                adapter_result::process_diagnostics(&output.stdout, &output.stderr, 400)
            );
            JudgeRun {
                envelope: synth_judge_envelope("error", cause.clone()),
                status: "error".into(),
                fail_cause: Some(cause),
            }
        }
    }
}

/// Attach a judge envelope to a persisted receipt, re-persist, RE-EMIT
/// `receipt_ready` with the updated receipt. Event-design decision: NO new
/// event type — agents already key on `receipt_ready` (the event-ordering contract) and the
/// judge attachment is observable as `receipt.judge` presence on the second
/// emission. `receipt.pass` stays checks-only: a judge review NEVER flips
/// instrument verdicts (docs/public/JUDGE_REVIEW.md §7 — arbitration belongs to the receipt
/// consumer; the verdict lives at receipt.judge.review.verdict).
pub(super) fn attach_judge_to_receipt(
    state: &AppState,
    receipts_dir: &Path,
    receipt_path: &Path,
    envelope: Value,
) -> Result<cut_core::RenderReceipt, CutError> {
    let project_dir = receipts_dir.parent().ok_or_else(|| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "invalid receipts directory",
            format!("{} has no parent project folder", receipts_dir.display()),
        )
        .with_suggested_action("Open the project again, then review the render.")
    })?;
    let plain_receipts =
        super::rendering::checked_internal_dir(project_dir, Path::new("receipts"))?;
    if plain_receipts != receipts_dir
        || receipt_path.parent() != Some(receipts_dir)
        || !std::fs::symlink_metadata(receipt_path)?
            .file_type()
            .is_file()
    {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "receipt is not a plain project-owned file",
            format!(
                "{} is outside this project's receipts folder or is not an ordinary file",
                receipt_path.display()
            ),
        )
        .with_suggested_action("Render this project again, then review its new render."));
    }
    fenced_existing_file_under_dir(
        receipts_dir,
        receipt_path,
        "render receipt",
        "use a render id from the current project's receipts directory",
    )?;
    let bytes = receipt_file::render_receipt_bytes(receipts_dir, receipt_path)?;
    // A rewrite never raises trust: the receipt stays this engine's own only
    // when the bytes just read were this engine's own. A receipt that came with
    // the project still gets the verdict (the review is of the rendered file),
    // but a re-check will not rely on its decisions.
    let written_here = cut_media::cache_trust::trusted_bytes(receipt_path, &bytes);
    let mut receipt: cut_core::RenderReceipt = serde_json::from_slice(&bytes)?;
    receipt.judge = Some(envelope);
    let text = serde_json::to_string_pretty(&receipt)?;
    receipt_file::ensure_receipt_fits(receipts_dir, receipt_path, text.len())?;
    write_output_atomic(receipt_path, text)?;
    if written_here {
        cut_media::cache_trust::remember(receipt_path);
    }
    state.events.publish(Event::ReceiptReady {
        receipt: Box::new(receipt.clone()),
    });
    Ok(receipt)
}

/// The refusal for a render whose check did not finish.
fn unchecked_render(error: impl std::fmt::Display) -> judge_files::JudgeRefusal {
    judge_files::JudgeRefusal {
        message: "review not run: the render file could not be checked".into(),
        cause: error.to_string(),
        action: "render again, then review the new render".into(),
    }
}

/// verify.judge{render_id?, backend?} — IS a job (the background-job contract; ~2.5 min per
/// global review). Resolves the render's receipt, spawns the subscription-CLI
/// judge adapter (cli_judge.py) on the rendered file with the receipt's own
/// output-perception facts + the op-derived edit intent, and attaches the
/// judge-review envelope at `RenderReceipt.judge` (persisted + receipt_ready
/// re-emitted). Honesty: no adapter/CLI ⇒ job COMPLETES with a structured
/// `not_run` envelope attached — never an error, never a fake pass; adapter
/// failure ⇒ `error` envelope attached AND the job fails with the cause.
///
/// No op is appended: render.final itself appends none (receipts/, not
/// ops.jsonl, is the evidence store) and
/// a judge op would have to survive op-log replay. Revisit if receipts
/// become op-addressed.
pub(super) async fn verify_judge(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {
        render_id: Option<String>,
        backend: Option<String>,
    }
    let a: Args = parse_args(args)?;
    // Backend registry: the value selects WHICH judge adapter
    // access ladder runs, and maps to ladder_judge.py's --provider:
    //   None | "cli" | "auto" -> "auto"  : walk the ladder
    //                                       claude->codex->antigravity->grok,
    //                                       first judge_ready CLI wins; none -> honest skip.
    //   "claude" | "codex" | "antigravity" | "grok" : force that rung (honest
    //                                       not_run if its CLI is absent — never
    //                                       falls through).
    // "antigravity" maps to Google's `agy` CLI; "grok" maps to Grok Build.
    // "cli" is kept as a backward-compatible alias for "auto" (the pre-ladder
    // default meant "the subscription-CLI judge"; that is now the whole ladder).
    // Unknown ids fail FAST, before a job exists.
    let provider: &str = match a.backend.as_deref() {
        None | Some("cli") | Some("auto") => "auto",
        Some(p @ ("claude" | "codex" | "antigravity" | "grok")) => p,
        Some(other) => {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                format!("unknown judge backend '{other}'"),
                "valid backends: \"auto\" (walk the ladder claude->codex->antigravity->grok; default), \"claude\", \"codex\", \"antigravity\", \"grok\"",
            )
            .with_suggested_action("omit backend, or pass auto|claude|codex|antigravity|grok"));
        }
    };
    let provider = provider.to_string();
    let provider_launches = crate::provider_runtime::provider_launches_from_process_environment()
        .map_err(|reason| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "judge provider context is unavailable",
            reason,
        )
        .with_suggested_action(
            "Check the selected review provider setup, then start the review again.",
        )
    })?;
    if provider != "auto"
        && provider_launches
            .as_ref()
            .is_some_and(|launches| !launches.contains_key(&provider))
    {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("selected judge provider '{provider}' is absent from the admitted provider runtime context"),
            format!("'{provider}' is unavailable in the current review provider selection"),
        )
        .with_suggested_action("Choose a provider available in this session, or omit backend to use the available provider."));
    }
    // Resolve everything the job needs UNDER the read lock, then release it —
    // the review takes minutes and must not block the verb loop (the background-job contract).
    let (
        receipts_dir,
        receipt_path,
        render_id,
        render_abs,
        render_proof,
        admission,
        intent,
        bundle_dir,
    ) = {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        let receipts = store.receipts_dir();
        let receipt_path = resolve_receipt_path(&receipts, a.render_id.as_deref())?;
        let receipt: cut_core::RenderReceipt = serde_json::from_slice(
            &receipt_file::render_receipt_bytes(&receipts, &receipt_path)?,
        )?;
        if !safe_receipt_id(&receipt.render_id) {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "invalid receipt render id",
                format!(
                    "saved render id '{}' contains path characters or is empty",
                    receipt.render_id
                ),
            )
            .with_suggested_action("Render this project again, then review the new render id."));
        }
        let render_abs = PathBuf::from(&receipt.output_path);
        if !render_abs.is_file() {
            return Err(CutError::new(
                error_codes::NOT_FOUND,
                format!("render output missing: {}", receipt.output_path),
                "the receipt's output file moved or was deleted since render.final",
            )
            .with_suggested_action("re-run render.final, then verify.judge the new render_id"));
        }
        let placement = judge_files::admit_render(&store.dir, &receipt.output_path)?;
        let output_hash = receipt.output_hash.clone();
        let intent = judge_intent(store, &receipts, &receipt);
        // Bundle retains the sampled frames and envelope for audit. Providers
        // stage their own execution root when required (for example Claude's
        // restricted copied-frame root); keep this caller-owned directory
        // project-local, never /tmp. Each run gets its own fresh folder inside.
        let bundle_dir = super::rendering::checked_internal_dir(
            &store.dir,
            Path::new(&format!(".scratch/judge/{}", receipt.render_id)),
        )?;
        // The render's own instrument facts (render.final writes
        // <render_id>.output.perception.json) — passed explicitly so the
        // judge reasons in RENDER coordinates, and only when this engine made
        // it for this render's content hash. Missing or not made here → the
        // adapter analyses the render itself.
        // A refusal is reported through the job and the receipt below.
        let admission = judge_files::admit_render_report(
            &store.dir,
            &receipts,
            &receipt.render_id,
            &receipt.output_hash,
        )
        .and_then(|report| {
            judge_files::admit_review_file(&store.dir, &bundle_dir).map(|saved| (report, saved))
        });
        (
            receipts,
            receipt_path,
            receipt.render_id,
            render_abs,
            (placement, output_hash),
            admission,
            intent,
            bundle_dir,
        )
    };
    // Resolve the adapter runtime NOW. In prepared mode this binds the
    // admitted interpreter plus the bundled ladder script; normal runs retain
    // the established override and discovery route. The job task must not read
    // adapter environment after the verb returned.
    let runtime = resolve_adapter_runtime("judge/adapters/ladder_judge.py", find_judge_adapter)?;

    let job = state.jobs.create("judge");
    let job_id = job.job_id.clone();
    let render_id_out = render_id.clone();
    let st = state.clone();
    let jobs = state.jobs.clone();
    jobs.spawn(&job_id, async move {
        let jid = job.job_id.clone();
        st.jobs.progress(
            &jid,
            0.05,
            Some("judge: subscription-CLI review (frames + instrument facts)".into()),
        );
        let mut admission = admission;
        // The adapter reopens files by name in a detached process, so it gets
        // copies, in this run's new folder, of exactly what was checked.
        let run_dir = match &admission {
            Ok(_) => Some(judge_files::create_run_dir(&bundle_dir)),
            Err(_) => None,
        };
        let mut staged_render = None;
        if let (Ok(_), Some(Ok(run))) = (&admission, &run_dir) {
            if render_proof.0 == judge_files::RenderPlacement::Elsewhere {
                let (render, hash, run) = (render_abs.clone(), render_proof.1.clone(), run.clone());
                let staged = tokio::task::spawn_blocking(move || {
                    judge_inputs::stage_render(&render, &run, &hash)
                })
                .await;
                match staged {
                    Ok(Ok(copy)) => staged_render = Some(copy),
                    Ok(Err(refusal)) => admission = Err(refusal),
                    Err(error) => admission = Err(unchecked_render(error)),
                }
            } else {
                // A verdict is attached only to the bytes the receipt names.
                let (render, hash) = (render_abs.clone(), render_proof.1.clone());
                let checked = tokio::task::spawn_blocking(move || {
                    judge_inputs::check_render(&render, &hash, "before the review")
                })
                .await;
                match checked {
                    Ok(Ok(())) => {}
                    Ok(Err(refusal)) => admission = Err(refusal),
                    Err(error) => admission = Err(unchecked_render(error)),
                }
            }
        }
        let run = match (&admission, run_dir) {
            (Err(refusal), _) => JudgeRun {
                envelope: synth_judge_envelope("error", refusal.reason()),
                status: "error".into(),
                fail_cause: Some(refusal.reason()),
            },
            (Ok((report, saved)), run_dir) => {
                let staged_report = match (&run_dir, &report.bytes) {
                    (Some(Ok(run)), Some(bytes)) => {
                        Some(judge_inputs::stage_report(run, bytes))
                    }
                    _ => None,
                };
                let run = match (run_dir, staged_report) {
                    (Some(Ok(_)), Some(Err(error))) => {
                        let cause = format!("cannot write the review's analysis copy: {error}");
                        JudgeRun {
                            envelope: synth_judge_envelope("error", cause.clone()),
                            status: "error".into(),
                            fail_cause: Some(cause),
                        }
                    }
                    (Some(Ok(run_dir)), staged_report) => {
                        let reviewed = run_judge_adapter(
                            runtime,
                            staged_render.as_deref().unwrap_or(&render_abs),
                            staged_report.and_then(Result::ok).as_deref(),
                            &intent,
                            &run_dir,
                            &provider,
                            provider_launches.as_ref(),
                        )
                        .await;
                        // The render copy can be large; the frames and the
                        // envelope stay in the run folder for audit.
                        if let Some(copy) = &staged_render {
                            let _ = std::fs::remove_file(copy);
                            reviewed
                        } else {
                            // The render in the project was read by name: its
                            // verdict counts only if it is still the receipt's.
                            let (render, hash) = (render_abs.clone(), render_proof.1.clone());
                            let after = tokio::task::spawn_blocking(move || {
                                judge_inputs::check_render(&render, &hash, "after the review")
                            })
                            .await
                            .unwrap_or_else(|error| Err(unchecked_render(error)));
                            match after {
                                Ok(()) => reviewed,
                                Err(refusal) => {
                                    let cause = format!(
                                        "{}; the reviewer's verdict was discarded",
                                        refusal.reason()
                                    );
                                    JudgeRun {
                                        envelope: synth_judge_envelope("error", cause.clone()),
                                        status: "error".into(),
                                        fail_cause: Some(cause),
                                    }
                                }
                            }
                        }
                    }
                    (Some(Err(error)), _) => {
                        let cause = format!(
                            "cannot create a review folder in {}: {error}",
                            bundle_dir.display()
                        );
                        JudgeRun {
                            envelope: synth_judge_envelope("error", cause.clone()),
                            status: "error".into(),
                            fail_cause: Some(cause),
                        }
                    }
                    // An admitted review always has a run folder (made above).
                    (None, _) => {
                        let cause = "the review folder was not created".to_string();
                        JudgeRun {
                            envelope: synth_judge_envelope("error", cause.clone()),
                            status: "error".into(),
                            fail_cause: Some(cause),
                        }
                    }
                };
                if let Err(error) = judge_files::save_review_copy(saved, &run.envelope) {
                    tracing::warn!(
                        path = %saved.display(),
                        error = %error.message,
                        "review copy not saved; the receipt holds the review"
                    );
                }
                run
            }
        };
        st.jobs
            .progress(&jid, 0.9, Some("judge: attaching review to receipt".into()));
        let attached =
            attach_judge_to_receipt(&st, &receipts_dir, &receipt_path, run.envelope.clone());
        match (attached, run.fail_cause) {
            (Ok(_receipt), None) => {
                // completed | not_run — both are honest terminal results.
                let mut result = json!({
                    "render_id": render_id,
                    "status": run.status,
                    "receipt": receipt_path,
                });
                if run.status == "completed" {
                    let review = &run.envelope["review"];
                    let verdict = review["verdict"].as_str().unwrap_or("");
                    result["verdict"] = review["verdict"].clone();
                    result["confidence"] = review["confidence"].clone();
                    result["issues"] = json!(review["issues"].as_array().map_or(0, |a| a.len()));
                    // NORMALIZED gate OUTCOME (additive — the raw model `verdict`
                    // is unchanged). A render the judge FAILS is an actionable
                    // `reject`, not merely advisory: a gate / autopilot can branch
                    // on `outcome` without knowing each CLI's verdict vocabulary.
                    // Kept as a SEPARATE field because `verdict` is the model's own
                    // word (pass|fail|needs_review) and a contract field already;
                    // `outcome` is the normalized decision.
                    //   pass -> approve · fail -> reject · else -> advisory
                    let (outcome, reason) = match verdict {
                        "pass" => ("approve", "judge approved the render".to_string()),
                        "fail" => (
                            "reject",
                            review["summary"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .map(|s| format!("judge rejected the render: {s}"))
                                .unwrap_or_else(|| "judge rejected the render".to_string()),
                        ),
                        other => (
                            "advisory",
                            format!("judge returned '{other}' — needs a human look (advisory)"),
                        ),
                    };
                    result["outcome"] = json!(outcome);
                    result["outcome_reason"] = json!(reason);
                } else {
                    result["reason"] = run.envelope["not_run_reason"].clone();
                    // No judge ran ⇒ cannot approve or reject ⇒ advisory.
                    result["outcome"] = json!("advisory");
                    result["outcome_reason"] =
                        json!("no judge available — render NOT reviewed (advisory)");
                }
                if let Ok((RenderReport { note: Some(note), .. }, _)) = &admission {
                    result["warnings"] = json!([note]);
                }
                st.jobs.finish(&jid, result);
            }
            (Ok(_receipt), Some(cause)) => {
                // Attempted and failed: the error envelope IS on the receipt
                // (honest history); the job fails with the actionable cause.
                // A refused project file names that file and what to do.
                let error = match &admission {
                    Err(refusal) => CutError::new(
                        error_codes::JOB_FAILED,
                        refusal.message.clone(),
                        refusal.cause.clone(),
                    )
                    .with_suggested_action(refusal.action.clone()),
                    Ok(_) if cause.contains("review refused: ") => CutError::new(
                        error_codes::JOB_FAILED,
                        "review not run: the reviewer refused a project file",
                        cause,
                    )
                    .with_suggested_action(
                        "receipt.judge.not_run_reason names the file; delete it from the project folder or render again, then re-run verify.judge",
                    ),
                    Ok(_) => CutError::new(error_codes::JOB_FAILED, "judge adapter failed", cause)
                        .with_suggested_action(
                            "receipt.judge.not_run_reason has the full reason; check the selected provider's admission and the Python adapter runtime, then re-run verify.judge",
                        ),
                };
                st.jobs.fail(&jid, error);
            }
            (Err(e), cause) => {
                // Receipt update itself failed — that error wins (the review,
                // if any, is preserved in the bundle's envelope.json).
                let e = match cause {
                    Some(c) => e.with_suggested_action(format!(
                        "adapter also failed: {c}; bundle kept at {}",
                        bundle_dir.display()
                    )),
                    None => e.with_suggested_action(format!(
                        "review envelope preserved at {}/envelope.json",
                        bundle_dir.display()
                    )),
                };
                st.jobs.fail(&jid, e);
            }
        }
    });
    Ok(VerbResult::ok(
        json!({"job_id": job_id, "render_id": render_id_out}),
    ))
}
