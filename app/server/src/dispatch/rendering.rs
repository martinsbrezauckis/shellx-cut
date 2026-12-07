//! Render, export-preview, bundle, queue, and autopilot dispatch handlers.

use super::*;

mod bundle_package;
mod check_finish;
mod color_plan;
mod comparison;
mod encode_report;
mod export_sound;
mod hw_fallback;
mod measured_sources;
#[cfg(test)]
mod media_changed_render_tests;
mod output_size;
mod owned;
mod preflight;
pub(super) mod process;
mod queue_outcome;
#[cfg(test)]
mod render_queue_transition_gate;
mod retry_preflight;
mod source_admission;
use bundle_package::{assess_publish_package, optional_artifact_hash, publish_package_manifest};
pub(crate) use comparison::render_compare;
use encode_report::{encode_report, encoder_that_ran, software_encoder};
#[cfg(test)]
pub(super) use render_queue_transition_gate::{
    install_render_queue_transition_gate, RenderQueueTransitionGate,
};
pub(super) use source_admission::admit_snapshot_sources;

/// Snapshot project + EDL + log head for render calls (no lock held while
/// ffmpeg runs).
pub(crate) async fn snapshot(
    state: &AppState,
) -> Result<(cut_core::Project, cut_core::Edl, PathBuf, String), CutError> {
    let guard = state.project.read().await;
    crate::request_control::origin::ensure_current_origin(guard.as_ref())?;
    let store = guard.as_ref().ok_or_else(no_project)?;
    let edl = cut_core::edl_from_project(&store.project);
    let at_op = store
        .log
        .read_all()?
        .last()
        .map(|o| o.op_id.clone())
        .unwrap_or_else(|| "op_000000".into());
    Ok((store.project.clone(), edl, store.dir.clone(), at_op))
}

/// Snapshot and resolve compound clips for a media-reading operation without
/// mutating the stored project. Nest baking can invoke ffmpeg, so it always runs
/// outside the async runtime and after the project read lock has been released.
pub(crate) async fn snapshot_for_media_io(
    state: &AppState,
    context: &'static str,
) -> Result<(cut_core::Project, cut_core::Edl, PathBuf, String), CutError> {
    // A missing title/shape movie may be remade below, before snapshot runs.
    // Refuse an editor action for another project before that work begins.
    {
        let project = state.project.read().await;
        crate::request_control::origin::ensure_current_origin(project.as_ref())?;
    }
    // A missing title/shape movie is made again before any media read.
    super::edit_tools::ensure_overlay_movies(state).await?;
    let (project, edl, dir, at_op) = snapshot(state).await?;
    if context == "export.audio.nests" {
        cut_media::render::check_audio_command_budget(&project, &edl)?;
    } else {
        cut_media::render::check_command_budget(&project, &edl)?;
    }
    source_admission::admit_snapshot_sources(state, &project, &edl, &dir).await?;
    let bake_dir = dir.clone();
    let (project, edl) = run_blocking(context, move || {
        let (project, edl) = if project.has_nests() {
            crate::nest::flatten_for_media_io(&project, &edl, &bake_dir)?
        } else {
            (project, edl)
        };
        let project =
            cut_media::render::measured_for_reverse(&project, &bake_dir).unwrap_or(project);
        Ok((project, edl))
    })
    .await?;
    Ok((project, edl, dir, at_op))
}

/// Internal render artifacts use the same plain-component directory admission
/// as other project-owned outputs.
pub(super) fn checked_internal_dir(
    project_dir: &Path,
    relative: &Path,
) -> Result<PathBuf, CutError> {
    crate::output_paths::ensure_plain_project_relative_dir(project_dir, relative)
}

/// Ceiling for transcripts and receipts read back from a project.
const MAX_PROJECT_JSON_BYTES: u64 = 64 * 1024 * 1024;

/// The analysis tool writes a review sheet at a fixed name inside a project
/// folder that may already exist. Remove a link, reparse point or shared
/// file at that name first (as a name, never its target), so the tool's
/// plain write creates a new project file.
fn clear_planted_sheet(sheet: &Path) -> Result<(), CutError> {
    clear_planted_sheet_with_state(sheet, cut_core::store::plain_file_state_detailed(sheet))
}

fn clear_planted_sheet_with_state(
    sheet: &Path,
    state: std::io::Result<cut_core::store::PlainFileState>,
) -> Result<(), CutError> {
    use cut_core::store::PlainFileState;
    let state = state.map_err(|_| {
        CutError::new(error_codes::IO, "The review sheet could not be checked", "The review sheet could not be accessed.")
            .with_suggested_action("Another program may be using this file. Wait a moment and try again; check access if the problem continues.")
    })?;
    if state == PlainFileState::NotPlain {
        std::fs::remove_file(sheet).map_err(|_| {
            CutError::new(
                error_codes::CONFLICT,
                "The review sheet is a link or not an ordinary file",
                "The existing sheet could not be removed.",
            )
            .with_suggested_action("delete it from the project folder, then run again")
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod shared_sheet_tests {
    #[test]
    fn an_unavailable_sheet_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sheet.jpg");
        std::fs::write(&path, b"existing").unwrap();
        let error = super::clear_planted_sheet_with_state(
            &path,
            Err(std::io::Error::from_raw_os_error(32)),
        )
        .unwrap_err();
        assert_eq!(std::fs::read(path).unwrap(), b"existing");
        assert!(error.suggested_action.unwrap().contains("try again"));
    }
}

fn copy_internal_file_atomic(source: &Path, target: &Path) -> Result<(), CutError> {
    let parent = target.parent().ok_or_else(|| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "The output location is invalid",
            "the output path has no parent folder",
        )
        .with_suggested_action("Report the invalid output location to support.")
    })?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    std::io::copy(&mut std::fs::File::open(source)?, temporary.as_file_mut())?;
    temporary.as_file_mut().sync_all()?;
    let temporary_path = temporary.into_temp_path();
    publish_output_atomic(temporary_path.as_ref(), target)
}

/// Default preview window length — MUST match the `default` advertised for
/// `duration_ms` in schema/verbs.json (render.preview). A dispatch test
/// asserts the two stay in sync (the value drifted to 3000 once).
pub(super) const PREVIEW_DEFAULT_DURATION_MS: u64 = 5000;

/// render.preview{at_ms, duration_ms?, draft?} → fast low-res window render,
/// OR (`draft:true`) the incremental whole-timeline draft preview.
///
/// Default (draft:false): the original window render — a fast low-res encode of
/// `[at_ms, at_ms+duration_ms)`. `at_ms` is required in this mode.
///
/// draft:true: re-renders ONLY the base-track segments whose inputs changed
/// since the last preview, reuses cached segment files for the rest, and
/// concat-stitches them into one whole-timeline preview mp4. `at_ms`/
/// `duration_ms` are IGNORED (the preview is the whole timeline). Returns the
/// stitched path plus which segments rendered vs reused (the cache-correctness
/// evidence). Cache dir: `<proj>/proxies/preview-cache/` — DERIVED state, never
/// an op, never a receipt input (public verb contract; receipts stay render.final).
pub(super) async fn render_preview(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        at_ms: Option<u64>,
        duration_ms: Option<u64>,
        #[serde(default)]
        draft: bool,
    }
    let a: Args = parse_args(args)?;
    let (project, edl, dir, _at_op) = snapshot_for_media_io(state, "render.preview.nests").await?;
    cut_media::render::check_command_budget(&project, &edl)?;

    if a.draft {
        // Incremental whole-timeline draft preview.
        let cache_dir = checked_internal_dir(&dir, Path::new("proxies/preview-cache"))?;
        let preset =
            cut_media::render::RenderPreset::named("draft").expect("draft is a registered preset");
        let r = run_blocking("render.preview.draft", move || {
            cut_media::preview::render_preview_incremental(
                &project, &edl, &dir, &cache_dir, &preset,
            )
        })
        .await?;
        return Ok(VerbResult::ok(json!({
            "path": r.path,
            "mime": "video/mp4",
            "draft": true,
            "segments_rendered": r.segments_rendered,
            "segments_reused": r.segments_reused,
            "rendered": r.rendered,
            "reused": r.reused,
            "duration_ms": r.duration_ms,
        })));
    }

    // Window render (the original synchronous path). at_ms is required here.
    let at_ms = a.at_ms.ok_or_else(|| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "at_ms is required for a window preview (omit it only with draft:true)",
            "render.preview without draft renders a window starting at at_ms",
        )
        .with_suggested_action(
            "pass at_ms, or pass draft:true for the whole-timeline incremental preview",
        )
    })?;
    let out_dir = checked_internal_dir(&dir, Path::new("previews"))?;
    let duration_ms = a.duration_ms.unwrap_or(PREVIEW_DEFAULT_DURATION_MS);
    let path = run_blocking("render.preview", move || {
        let temporary_dir = tempfile::tempdir_in(&out_dir)?;
        let rendered = cut_media::render::render_preview(
            &project,
            &edl,
            &dir,
            at_ms,
            duration_ms,
            temporary_dir.path(),
        )?;
        let published = out_dir.join(format!("preview_{at_ms}_{duration_ms}.mp4"));
        publish_output_atomic(&rendered, &published)?;
        Ok(published)
    })
    .await?;
    Ok(VerbResult::ok(json!({"path": path, "mime": "video/mp4"})))
}

/// The frame-cache revision key: a hash of the PROJECT (its `.cutproj` dir) AND the
/// current op id. Every mutation appends an op (the id changes → cache invalidates
/// the old state), and the project dir makes the key PROJECT-UNIQUE.
///
/// BUG FIX: the old key was just the bare op-SEQUENCE number
/// (`op_000042` → 42). Sequence numbers RESTART per project, so two different
/// projects at the same op count + at_ms + height + mode collided in the global
/// frame cache — a fresh project would be served a DIFFERENT project's cached frame.
/// This silently failed the release `surface-blend` verification (the "after blend"
/// render at 2000 ms collided with a prior test's frame → SSIM 1.0) and could show a
/// user the wrong project's pixels. Hashing the dir in scopes the cache per project.
fn edl_rev(dir: &std::path::Path, at_op: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    dir.hash(&mut h);
    at_op.hash(&mut h);
    h.finish()
}

/// Preview frames are intentionally bounded to 4K UHD. Full-resolution still
/// export remains `export.frame`; `render.frame` and `/api/frame` are a scrub
/// and inspection surface, not an arbitrary ffmpeg image-size API.
const FRAME_PREVIEW_MAX_HEIGHT: u32 = 2160;
const FRAME_PREVIEW_MAX_WIDTH: u64 = 3840;
const FRAME_PREVIEW_MAX_PIXELS: u64 = FRAME_PREVIEW_MAX_WIDTH * FRAME_PREVIEW_MAX_HEIGHT as u64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameResourceClass {
    /// Human/API scrub previews have size admission limits.
    Preview,
    /// Explicit still export keeps its documented project-resolution contract.
    Export,
}

/// Normalize the legacy sub-two-pixel request behavior, then reject preview
/// sizes that would exceed the intended 4K UHD resource budget. `source_*`
/// represents the rendered aspect, including a cropped proxy on the fast path.
fn checked_preview_height(
    height: u32,
    source_width: u32,
    source_height: u32,
) -> Result<u32, CutError> {
    let height = height.max(2);
    if height > FRAME_PREVIEW_MAX_HEIGHT {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("frame preview height must not exceed {FRAME_PREVIEW_MAX_HEIGHT}px"),
            format!(
                "requested h={height}; /api/frame and render.frame are bounded preview surfaces"
            ),
        )
        .with_suggested_action(
            "use h <= 2160 for a preview, or export.frame for a full-resolution still",
        ));
    }
    let (source_width, source_height) = if source_width == 0 || source_height == 0 {
        (16_u64, 9_u64)
    } else {
        (u64::from(source_width), u64::from(source_height))
    };
    let numerator = source_width.saturating_mul(u64::from(height));
    let width = numerator.saturating_add(source_height.saturating_sub(1)) / source_height;
    let pixels = width.saturating_mul(u64::from(height));
    if width > FRAME_PREVIEW_MAX_WIDTH || pixels > FRAME_PREVIEW_MAX_PIXELS {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "frame preview dimensions exceed the 4K UHD resource limit",
            format!(
                "requested h={height} at source aspect {source_width}:{source_height} derives {width}x{height}"
            ),
        )
        .with_suggested_action("request a smaller h, or use export.frame for an explicit full-resolution still"));
    }
    Ok(height)
}

fn frame_height_for_class(
    class: FrameResourceClass,
    height: u32,
    source_width: u32,
    source_height: u32,
) -> Result<u32, CutError> {
    match class {
        FrameResourceClass::Preview => checked_preview_height(height, source_width, source_height),
        FrameResourceClass::Export => {
            // Item 141: a full-resolution still is held to the same frame
            // limit as every render, whatever the project's stored format says.
            let height = height.max(2);
            let (sw, sh) = if source_width == 0 || source_height == 0 {
                (16_u64, 9_u64)
            } else {
                (u64::from(source_width), u64::from(source_height))
            };
            let width = sw.saturating_mul(u64::from(height)).div_ceil(sh);
            let width = u32::try_from(width).unwrap_or(u32::MAX);
            cut_core::frame_size::check_frame_size(width, height, "still export").map_err(|e| {
                e.with_suggested_action(
                    "set a project format within the limit (project.format, for example 7680x4320), then export the still again",
                )
            })?;
            Ok(height)
        }
    }
}

fn project_frame_aspect_source(project: &cut_core::Project) -> (u32, u32) {
    if project.settings.width > 0 && project.settings.height > 0 {
        (project.settings.width, project.settings.height)
    } else {
        (16, 9)
    }
}

fn frame_render_busy() -> CutError {
    CutError::new(
        error_codes::GUARDRAIL,
        "frame preview capacity is busy",
        "at most two uncached frame renders may run concurrently",
    )
    .with_suggested_action(
        "retry shortly; cache hits remain available while another frame is rendering",
    )
}

fn frame_cache_mode(at_ms: u64, duration_ms: u64, compose: bool) -> crate::framecache::FrameMode {
    if at_ms >= duration_ms {
        crate::framecache::FrameMode::Black
    } else if compose {
        crate::framecache::FrameMode::Compose
    } else {
        crate::framecache::FrameMode::Scrub
    }
}

fn cached_frame(
    state: &AppState,
    rev: u64,
    duration_ms: u64,
    at_ms: u64,
    height: u32,
    compose: bool,
) -> Option<(Vec<u8>, bool)> {
    let mode = frame_cache_mode(at_ms, duration_ms, compose);
    // All positions beyond the timeline show the same black frame. Canonicalize
    // them to the end position so attacker-selected timestamps cannot bypass the
    // LRU by minting a unique key for identical output.
    let cache_at_ms = at_ms.min(duration_ms);
    state
        .frame_cache
        .get(rev, cache_at_ms, height, mode)
        .map(|bytes| (bytes, mode == crate::framecache::FrameMode::Scrub))
}

/// Scrub frame bytes with the fast proxy-seek path + LRU cache.
///
/// `height` scales the output (preview size; `?h=`). `compose` forces the EXACT
/// composed frame (captions + overlays, project geometry — the agent's verify
/// eyes); the default (false) takes the FAST path when the position is eligible
/// (`plan_scrub_frame`) and silently falls back to the composed path otherwise
/// (never a wrong frame). Returns `(bytes, used_fast)` so the caller can report
/// which path served the frame (latency-table evidence / UI hinting).
pub(crate) async fn scrub_frame_bytes(
    state: &AppState,
    at_ms: u64,
    height: u32,
    compose: bool,
) -> Result<(Vec<u8>, bool), CutError> {
    scrub_frame_bytes_with_class(state, at_ms, height, compose, FrameResourceClass::Preview).await
}

/// Full-resolution still export is not a scrub-preview request. It shares the
/// subprocess admission/cache controls but keeps the explicit export contract.
async fn scrub_frame_bytes_for_export(
    state: &AppState,
    at_ms: u64,
    height: u32,
    compose: bool,
) -> Result<(Vec<u8>, bool), CutError> {
    scrub_frame_bytes_with_class(state, at_ms, height, compose, FrameResourceClass::Export).await
}

async fn scrub_frame_bytes_with_class(
    state: &AppState,
    at_ms: u64,
    height: u32,
    compose: bool,
    class: FrameResourceClass,
) -> Result<(Vec<u8>, bool), CutError> {
    let height = height.max(2);
    let generation = state.frame_generation();
    // Reject a plainly oversized public preview before touching project media.
    // The second aspect-aware check below protects unusually wide crops.
    if class == FrameResourceClass::Preview {
        checked_preview_height(height, 16, 9)?;
    }
    // A cheap snapshot establishes the cache key without resolving nested
    // media. Cache hits stay available while renders are busy; cache misses are
    // admitted before `snapshot_for_media_io` can flatten a nested project.
    let (project, edl, dir, at_op) = snapshot(state).await?;
    cut_media::render::check_command_budget(&project, &edl)?;
    source_admission::admit_snapshot_sources(state, &project, &edl, &dir).await?;
    let rev = edl_rev(&dir, &at_op);
    if let Some(cached) = cached_frame(state, rev, edl.duration_ms, at_ms, height, compose) {
        return Ok(cached);
    }
    let _permit = state
        .frame_render_limiter
        .clone()
        .try_acquire_owned()
        .map_err(|_| frame_render_busy())?;
    let (project, edl, dir, at_op) = snapshot_for_media_io(state, "render.frame.nests").await?;
    scrub_frame_bytes_from_snapshot(
        state, project, edl, dir, at_op, at_ms, height, compose, class, generation,
    )
    .await
}

async fn scrub_frame_bytes_from_snapshot(
    state: &AppState,
    project: cut_core::Project,
    edl: cut_core::Edl,
    dir: PathBuf,
    at_op: String,
    at_ms: u64,
    height: u32,
    compose: bool,
    class: FrameResourceClass,
    generation: u64,
) -> Result<(Vec<u8>, bool), CutError> {
    let height = height.max(2);
    source_admission::admit_snapshot_sources(state, &project, &edl, &dir).await?;
    let rev = edl_rev(&dir, &at_op);
    let mode = frame_cache_mode(at_ms, edl.duration_ms, compose);
    let cache_at_ms = at_ms.min(edl.duration_ms);
    if let Some(cached) = cached_frame(state, rev, edl.duration_ms, at_ms, height, compose) {
        return Ok(cached);
    }
    // Past the composition end → a BLACK frame, not a 422. The UI ruler extends
    // past short content (min 60s), so scrubbing into the empty region requested
    // frames the engine refused; the poster <img> then broke and the loading
    // spinner spun forever ("endless rendering"). Black is the NLE-correct view.
    if at_ms >= edl.duration_ms {
        let s = &project.settings;
        let height = frame_height_for_class(class, height, s.width, s.height)?;
        let aspect = if s.height > 0 {
            s.width as f64 / s.height as f64
        } else {
            16.0 / 9.0
        };
        let w = ((height as f64) * aspect).round().max(2.0) as u32;
        let h = height.max(2);
        let bytes = process::run_frame(state, &dir, generation, "render.black", move || {
            cut_media::render::black_frame_jpeg(w, h)
        })
        .await?;
        state
            .frame_cache
            .put(rev, cache_at_ms, height, mode, bytes.clone());
        return Ok((bytes, false));
    }
    // Decide the path: fast scrub when not compose AND the position is eligible.
    let plan = if compose {
        None
    } else {
        cut_media::render::plan_scrub_frame(&project, &edl, &dir, at_ms)
    };
    let (bytes, used_fast) = if let Some(plan) = plan {
        // Item 99: the fast frame has the project's aspect, as the composed one.
        let (source_width, source_height) = project_frame_aspect_source(&project);
        let height = frame_height_for_class(class, height, source_width, source_height)?;
        let bytes = process::run_frame(state, &dir, generation, "render.scrub", move || {
            cut_media::render::extract_scrub_frame(&plan, height)
        })
        .await?;
        (bytes, true)
    } else {
        let (source_width, source_height) = project_frame_aspect_source(&project);
        let height = frame_height_for_class(class, height, source_width, source_height)?;
        // Composed fallback (captions/overlays/gap/no-proxy or compose=1).
        // A preview request (height below the project's full height) composites at
        // that reduced height over the light proxies → ~8.5× faster on heavy 4K HEVC, no
        // more multi-second "freeze" when an effect flips the preview into composed mode.
        // export.frame asks for the full project height → None → full-res raw source.
        let preview_height = if height < project.settings.height.max(1) {
            Some(height)
        } else {
            None
        };
        let render_dir = dir.clone();
        let bytes = process::run_frame(state, &dir, generation, "render.frame", move || {
            cut_media::render::extract_frame(&project, &edl, &render_dir, at_ms, preview_height)
        })
        .await?;
        (bytes, false)
    };
    let store_mode = if used_fast {
        crate::framecache::FrameMode::Scrub
    } else {
        crate::framecache::FrameMode::Compose
    };
    state
        .frame_cache
        .put(rev, cache_at_ms, height, store_mode, bytes.clone());
    Ok((bytes, used_fast))
}

/// render.frame{at_ms, inline?, h?, compose?} → {path, mime, at_ms, width,
/// height, fast} (+base64 when inline, the binary-output contract).
///
/// `h` scales the frame to that height (preview size; default the proxy
/// height 540). `compose:true` forces the EXACT composed frame (captions +
/// overlays at project geometry) — the agent's verify eyes; the default takes
/// the fast proxy-seek scrub path when the position is eligible. `width`/
/// `height` in the result are the SERVED frame's geometry.
/// export.frame{at_ms, to_asset?, path?} — render the COMPOSED frame at `at_ms` at FULL
/// project resolution and save it to the default export folder as `frame_<ms>.jpg`. By default
/// (`to_asset`) it ALSO imports the saved image as a NEW asset, so the frame
/// appears in the Assets tray (draggable/insertable) AND is a real file on disk
/// importable into another project ("extract a frame as an asset"). The
/// extract is NON-DESTRUCTIVE: nothing on the timeline changes. Returns
/// {path, asset_id?, job_id?}.
pub(super) async fn export_frame(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        at_ms: u64,
        to_asset: Option<bool>,
        path: Option<String>,
    }
    let a: Args = parse_args(args)?;
    // Full project resolution + composed (all effects), so the still matches what
    // the viewer sees — not the proxy-grade scrub frame.
    let (project, _edl, dir, _at) = snapshot(state).await?;
    let height = project.settings.height.max(1);
    // Stills are composed with even sides; an older odd-sized project's still
    // is 1 px smaller, and the result says so (no video encoder is involved,
    // so this is not refused like a video export).
    let still_note = {
        let (w, h) = (project.settings.width, project.settings.height);
        let (ew, eh) = cut_core::frame_size::even_size(w, h);
        ((ew, eh) != (w, h)).then(|| {
            format!(
                "The project is {w}x{h}; this still is {ew}x{eh} because pictures are composed with even sides."
            )
        })
    };
    let (bytes, _fast) = scrub_frame_bytes_for_export(state, a.at_ms, height, true).await?;
    let path = fence_output_path(
        &dir,
        a.path.as_deref(),
        &format!("exports/frame_{}.jpg", a.at_ms),
        OutputPathPolicy::JPEG,
    )?;
    write_output_atomic(&path, &bytes)?;

    if a.to_asset != Some(false) {
        // Register the saved frame as a first-class image asset (its own import op
        // + probe), so it shows in the Assets tray and can be inserted / reused.
        let imp = media_import(
            state,
            json!({ "path": path.display().to_string(), "rationale": format!("extracted frame @ {}ms", a.at_ms) }),
            actor,
        )
        .await?;
        let res = imp.result.unwrap_or(Value::Null);
        let mut result = json!({
            "path": path,
            "asset_id": res.get("asset_id").cloned().unwrap_or(Value::Null),
            "job_id": res.get("job_id").cloned().unwrap_or(Value::Null),
        });
        if let Some(note) = still_note {
            result["note"] = json!(note);
        }
        return Ok(VerbResult::ok(result));
    }
    let mut result = json!({ "path": path });
    if let Some(note) = still_note {
        result["note"] = json!(note);
    }
    Ok(VerbResult::ok(result))
}

/// export.range{range_ms, to_asset?, preset?} — render a TIME WINDOW of the
/// composed timeline (all effects baked) to exports/range_<in>_<out>.mp4 and, by
/// default, import it as a NEW asset — "save a part of the timeline as a reusable
/// clip" (#save-range-as-asset). Non-destructive; the saved clip lands in the
/// Assets tray AND on disk (importable into another project). Returns
/// {path, asset_id?, job_id?}.
/// Audio-only export formats → ffmpeg codec args + extension. mp3 (lossy,
/// universal), m4a/aac (lossy, Apple), wav (uncompressed PCM), flac (lossless
/// compressed), opus (modern lossy, best at low bitrate). None for an unknown id.
fn audio_format_args(format: &str) -> Option<(Vec<String>, &'static str)> {
    let s = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    Some(match format {
        "mp3" => (s(&["-c:a", "libmp3lame", "-q:a", "2"]), "mp3"),
        "m4a" | "aac" => (s(&["-c:a", "aac", "-b:a", "192k"]), "m4a"),
        "wav" => (s(&["-c:a", "pcm_s16le"]), "wav"),
        "flac" => (s(&["-c:a", "flac"]), "flac"),
        "opus" => (s(&["-c:a", "libopus", "-b:a", "160k"]), "opus"),
        _ => return None,
    })
}

/// export.publish args — module-level (not fn-local like most verb Args) so the
/// pure delegation helper `publish_render_final_args` below is unit-testable
/// from dispatch/tests/render_verify.rs. Constructed only via `parse_args`.
#[derive(serde::Deserialize, Default)]
pub(super) struct PublishArgs {
    platform: Option<String>,
    /// Quality tier passthrough (draft|standard|high) — shifts the encoder
    /// effort; the bitrate target comes from the platform spec.
    preset: Option<String>,
    /// Encoder tier passthrough (auto|off) — auto uses the GPU when present.
    hardware: Option<String>,
    /// Footage QC profile passthrough (talking_head|silent_screen_demo) —
    /// selects render.final's post-render check battery. Passed through
    /// VERBATIM; absent = render.final's own default (strict talking_head
    /// battery + auto-detect proposal), exactly as if the caller had called
    /// render.final directly. Without it, silent screen-demo publishes receive
    /// caption/loudness failures from the inapplicable default battery.
    profile: Option<String>,
    path: Option<String>,
    rationale: Option<String>,
    #[serde(default)]
    dry_run: bool,
}

/// Compose the render.final arg map for a platform publish. PURE (no state, no
/// I/O) so the delegation contract is unit-testable: the platform spec always
/// sets geometry/format/bitrates; the caller's optional tiers (preset/hardware),
/// footage `profile`, path and dry_run pass through ONLY when present (absent
/// keys keep render.final's own defaults — the byte-identical delegation rule).
/// `rationale` defaults to a labelled publish line so the op-log stays honest.
pub(super) fn publish_render_final_args(
    a: &PublishArgs,
    platform_spec: &cut_media::render::PlatformSpec,
) -> serde_json::Map<String, Value> {
    // Explicit width/height sets Resolution::Explicit (render.final defaults its
    // fit to cover there — fills the new frame, the publish intent).
    // bitrate/audio_bitrate hit the exact platform target via the codec-aware
    // rate-control rewrite.
    let mut rf = serde_json::Map::new();
    rf.insert("width".into(), json!(platform_spec.width));
    rf.insert("height".into(), json!(platform_spec.height));
    rf.insert("format".into(), json!(platform_spec.format));
    rf.insert(
        "bitrate".into(),
        json!(format!("{}k", platform_spec.video_kbps)),
    );
    rf.insert(
        "rate_control".into(),
        json!(if platform_spec.cbr { "cbr" } else { "vbr" }),
    );
    rf.insert(
        "audio_bitrate".into(),
        json!(format!("{}k", platform_spec.audio_kbps)),
    );
    if let Some(hw) = a.hardware.as_deref() {
        rf.insert("hardware".into(), json!(hw));
    }
    if let Some(q) = a.preset.as_deref() {
        rf.insert("preset".into(), json!(q));
    }
    // Footage QC profile — verbatim passthrough. render.final parses it fail-fast
    // (typo → invalid_args before any encode) and the export.publish schema enum
    // already gates it at the REST/MCP boundary.
    if let Some(p) = a.profile.as_deref() {
        rf.insert("profile".into(), json!(p));
    }
    if let Some(p) = a.path.as_deref() {
        rf.insert("path".into(), json!(p));
    }
    if a.dry_run {
        rf.insert("dry_run".into(), json!(true));
    }
    rf.insert(
        "rationale".into(),
        json!(a
            .rationale
            .clone()
            .unwrap_or_else(|| format!("export for {}", platform_spec.label))),
    );
    rf
}

/// export.publish{platform, hardware?, preset?, profile?, path?, dry_run?} —
/// ONE-CLICK platform export. Resolves a platform id (youtube|youtube_4k|tiktok|
/// reels|instagram_feed|x|square, + aliases shorts/twitter/ig) to its
/// 2026-researched encoding spec (output geometry, video+audio bitrate, format),
/// then DELEGATES to render.final with those args — reusing the entire render
/// path (job, auto-run checks, receipt). `profile` selects the footage QC check
/// battery exactly like render.final's own arg (absent = render.final default).
/// The result carries the chosen platform + spec so a caller knows exactly what
/// shipped. This is sugar: an agent can equally call
/// render.final{width,height,bitrate,format,…} directly. Vertical platforms
/// (tiktok/reels) reframe to 9:16 via render.final's explicit geometry + cover
/// fit (subject-aware reframe is the separate render.reframe verb).
pub(super) async fn export_publish(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    let a: PublishArgs = parse_args(args)?;
    let platform = a.platform.as_deref().ok_or_else(|| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "platform is required",
            format!(
                "platforms: {} (+ aliases shorts/twitter/ig)",
                cut_media::render::PLATFORM_NAMES.join("|")
            ),
        )
        .with_suggested_action(
            "Export for TikTok to a local file with export.publish{platform:\"tiktok\"}",
        )
    })?;
    let spec = cut_media::render::platform_spec(platform).ok_or_else(|| {
        CutError::new(
            error_codes::INVALID_ARGS,
            format!("unknown platform '{platform}'"),
            format!(
                "platforms: {} (+ aliases shorts/twitter/ig)",
                cut_media::render::PLATFORM_NAMES.join("|")
            ),
        )
        .with_suggested_action("Export to a local file with export.publish{platform:\"youtube\"} or {platform:\"reels\"}")
    })?;
    // Compose the render.final args from the platform spec + caller passthroughs
    // (pure helper above — unit-tested delegation contract) and delegate to the
    // full render path (job + checks + receipt). `?` propagates an actionable
    // error (empty timeline, bad path, unknown footage profile) straight through.
    let rf = publish_render_final_args(&a, &spec);
    let res = render_final(state, Value::Object(rf), actor).await?;
    // Annotate the render result with the platform facts (the job_id/render_id
    // pass through unchanged), so the caller sees exactly what was targeted.
    let publish = json!({
        "platform": platform,
        "label": spec.label,
        "width": spec.width,
        "height": spec.height,
        "video_bitrate": format!("{}k", spec.video_kbps),
        "audio_bitrate": format!("{}k", spec.audio_kbps),
        "rate_control": if spec.cbr { "cbr" } else { "vbr" },
        "format": spec.format,
    });
    let mut merged = res.result.unwrap_or_else(|| json!({}));
    if let Some(obj) = merged.as_object_mut() {
        obj.insert("publish".into(), publish);
    }
    Ok(VerbResult {
        result: Some(merged),
        ..res
    })
}

/// export.audio{format?, path?} — export the timeline's MIXED audio as an audio
/// file (mp3|m4a|wav|flac|opus, default mp3). Renders the same audio graph as
/// render.final (per-track mix, gains/fades/speed) with no video, into the
/// project's exports/ (downloadable via /api/export). Synchronous like the other
/// export.* verbs; returns the file path.
pub(super) async fn export_audio(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        format: Option<String>,
        path: Option<String>,
        /// Optional: export ONLY this audio track's contribution (its processed
        /// audio — clip effects/eq/fades + the track's gain + ducking — as it sits
        /// in the full mix) = a per-track STEM. Drives the mixer's per-track meters
        /// (v2b). The sum of every track's stem == the full mix (WYSIWYG). NO engine
        /// change: we render a project VIEW that holds only this track, so build_graph
        /// produces just its audio. ids from project.state (audio tracks only).
        track: Option<String>,
        /// Also import the exported audio as a project asset (Assets tray —
        /// reusable as a music bed etc.). Default false: export.audio writes a
        /// file; opt in to add it to the tray. Returns {asset_id, job_id} too.
        #[serde(default)]
        to_asset: bool,
        /// The app's own playback audio (monitor mix, meter stems, Listen):
        /// a slot name; the file goes to the project's private working folder,
        /// not exports/ (item 98, see monitor_scratch).
        scratch: Option<String>,
        #[serde(default)]
        #[allow(dead_code)] // accepted for parity; export is not an op
        rationale: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let format = a.format.as_deref().unwrap_or("mp3").to_string();
    if a.scratch.is_some() && (a.path.is_some() || a.to_asset) {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "scratch cannot be combined with path or to_asset",
            "scratch audio lives in the project's private working folder and is removed when the project closes",
        )
        .with_suggested_action("omit scratch to export a file you keep"));
    }
    let (audio_args, ext) = audio_format_args(&format).ok_or_else(|| {
        CutError::new(
            error_codes::INVALID_ARGS,
            format!("unknown audio format '{format}'"),
            "formats: mp3 | m4a | wav | flac | opus (default mp3)",
        )
        .with_suggested_action(
            "mp3 = universal, wav = uncompressed, flac = lossless, opus = best small, m4a = Apple",
        )
    })?;
    let (mut project, edl, dir, _at) = snapshot_for_media_io(state, "export.audio.nests").await?;
    if edl.duration_ms == 0 {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "timeline is empty — nothing to export",
            "the open timeline has no clips with a duration to export",
        )
        .with_suggested_action("Insert a clip into the timeline, then call export.audio again."));
    }
    // Per-track STEM (v2b): keep only the requested audio track in the project
    // VIEW we render, so build_graph emits just that track's audio (the EDL still
    // holds its segments, keyed by id). The full timeline length is preserved
    // (silence in this track's gaps) → the stem is the track's exact contribution.
    if let Some(tid) = &a.track {
        let is_audio_track = project
            .tracks
            .iter()
            .any(|t| &t.id == tid && t.kind == cut_core::TrackKind::Audio);
        if !is_audio_track {
            return Err(CutError::new(
                error_codes::NOT_FOUND,
                format!("no audio track '{tid}'"),
                "the requested track is absent or is not an audio track",
            )
            .with_suggested_action(
                "Call project.state and pass an audio track id in export.audio track.",
            ));
        }
        project.tracks.retain(|t| &t.id == tid);
        // The stem is this track's RAW contribution — it drives the mixer's
        // per-track meter and the "Listen" audition, where the user expects to
        // HEAR the track regardless of its mute/solo state (you audition a track
        // to decide whether to unmute it). So clear the audibility flags on this
        // render VIEW (a snapshot copy — the stored project is untouched); without
        // this, a muted track's stem would be silent and lose its meter.
        for t in &mut project.tracks {
            t.muted = false;
            t.solo = false;
        }
    }
    let default_rel = match &a.track {
        Some(tid) => format!("exports/audio_{tid}.{ext}"),
        None => format!("exports/audio.{ext}"),
    };
    let (out, reservation) = match a.scratch.as_deref() {
        Some(slot) => (
            crate::output_paths::monitor_scratch::scratch_output(&dir, slot, ext)?,
            None,
        ),
        None => {
            let reserved = fence_output_path(
                &dir,
                a.path.as_deref(),
                &default_rel,
                OutputPathPolicy::exact(ext),
            )?;
            (reserved.to_path_buf(), Some(reserved))
        }
    };
    cut_media::render::check_audio_command_budget(&project, &edl)?;
    // Scratch audio is rendered under a fresh private name, then renamed onto
    // its slot, so nothing at the slot name is ever opened for writing.
    let scratch_temp = match a.scratch {
        Some(_) => Some(crate::output_paths::monitor_scratch::private_temp(&out)?),
        None => None,
    };
    let render_to = scratch_temp
        .as_deref()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| out.clone());
    let scratch_root = a
        .scratch
        .as_ref()
        .and_then(|_| out.parent().map(Path::to_path_buf));
    let base_fence = make_fence(&dir)?;
    let audio_mix = cut_media::render::audio_mix_status(&project, &edl);
    let (p, e, o, aa) = (project, edl, render_to, audio_args);
    let res = run_blocking("export.audio", move || {
        // Scratch audio is written in the engine's private folder: admit
        // exactly that folder as an extra root for this one write.
        let fence = match &scratch_root {
            Some(root) => base_fence.with_extra_root(root)?,
            None => base_fence,
        };
        cut_media::render::render_audio(&p, &e, &fence, &o, &aa, None)
    })
    .await?;
    if let Some(temp) = scratch_temp {
        temp.persist(&out).map_err(|_| {
            CutError::new(
                error_codes::IO,
                "could not publish scratch audio",
                "The audio could not be saved to the output folder.",
            )
            .with_suggested_action(
                "Check write access to the output folder, then call export.audio again.",
            )
        })?;
    }
    drop(reservation);
    // to_asset: import the rendered audio as a project asset (Assets tray) — like
    // export.range. Returns {asset_id, job_id} alongside the file facts.
    if a.to_asset {
        let imp = media_import(
            state,
            json!({
                "path": out.display().to_string(),
                "rationale": format!("exported timeline audio ({format}) as asset"),
            }),
            actor,
        )
        .await?;
        let r = imp.result.unwrap_or(Value::Null);
        return Ok(VerbResult::ok(json!({
            "path": out.display().to_string(),
            "format": format,
            "duration_ms": res.duration_ms,
            "hash": res.hash,
            "audio_mix": audio_mix,
            "asset_id": r.get("asset_id").cloned().unwrap_or(Value::Null),
            "job_id": r.get("job_id").cloned().unwrap_or(Value::Null),
        })));
    }
    Ok(VerbResult::ok(json!({
        "path": out.display().to_string(),
        "format": format,
        "duration_ms": res.duration_ms,
        "hash": res.hash,
        "track": a.track,
        "audio_mix": audio_mix,
    })))
}

pub(super) async fn export_range(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        range_ms: [u64; 2],
        to_asset: Option<bool>,
        preset: Option<String>,
        /// Explicit output file path (fenced). Default: the session output dir
        /// or <project>/exports/range_<in>_<out>.mp4.
        path: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let (project, edl, dir, _at) = snapshot_for_media_io(state, "export.range.nests").await?;
    if a.range_ms[1] <= a.range_ms[0] {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "range_ms must be [start, end) with end > start",
            format!("got {:?}", a.range_ms),
        )
        .with_suggested_action(
            "Pass range_ms with an end time greater than its start to export.range.",
        ));
    }
    let preset = match a.preset.as_deref() {
        None => cut_media::render::RenderPreset::default(),
        Some(name) => cut_media::render::RenderPreset::named(name).ok_or_else(|| {
            CutError::new(
                error_codes::INVALID_ARGS,
                format!("unknown preset '{name}'"),
                format!(
                    "presets: {} (default standard)",
                    cut_media::render::PRESET_NAMES.join("|")
                ),
            )
            .with_suggested_action(
                "Pass one of the listed preset names to export.range, or omit preset for standard.",
            )
        })?,
    };
    let out = fence_output_path(
        &dir,
        a.path.as_deref(),
        &format!("exports/range_{}_{}.mp4", a.range_ms[0], a.range_ms[1]),
        OutputPathPolicy::MP4,
    )?;
    let mut preset = preset;
    cut_media::render::check_command_budget(&project, &edl)?;
    let resources = preflight::export_preflight(
        &project,
        &edl,
        &out,
        &mut preset,
        &cut_media::render::RenderOptions::default(),
    )?;
    let base_fence = make_fence(&dir)?;
    let (p, e, o, range) = (project, edl, out.clone(), a.range_ms);
    run_blocking("export.range", move || {
        cut_media::render::render_range(
            &p,
            &e,
            &base_fence,
            &o,
            &preset,
            range,
            cut_media::render::RenderOptions::default(),
            None,
        )?;
        Ok::<(), CutError>(())
    })
    .await?;

    if a.to_asset != Some(false) {
        let imp = media_import(
            state,
            json!({ "path": out.display().to_string(), "rationale": format!("saved timeline range {}-{}ms as asset", a.range_ms[0], a.range_ms[1]) }),
            actor,
        )
        .await?;
        let res = imp.result.unwrap_or(Value::Null);
        return Ok(VerbResult::ok(json!({
            "path": out,
            "asset_id": res.get("asset_id").cloned().unwrap_or(Value::Null),
            "job_id": res.get("job_id").cloned().unwrap_or(Value::Null),
            "resources": resources.json,
        }))
        .with_warnings(resources.warnings));
    }
    Ok(
        VerbResult::ok(json!({ "path": out, "resources": resources.json }))
            .with_warnings(resources.warnings),
    )
}

/// export.gif{range_ms?, fps?, width?, dither?, to_asset?} — export a SHORT
/// timeline window as a looping animated GIF (the social/reaction-clip export).
/// Renders the window to a temp clip (reusing render_range — all effects baked),
/// then converts via the ffmpeg palettegen/paletteuse high-quality path
/// (cut_media::gif). Default range = the first 15 s; hard-capped at 30 s because
/// GIFs balloon. fps default 12, width default 480 px (the file-size levers).
/// Output exports/gif_<in>_<out>.gif; imports as an asset by default.
pub(super) async fn export_gif(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        range_ms: Option<[u64; 2]>,
        fps: Option<u32>,
        width: Option<u32>,
        dither: Option<String>,
        to_asset: Option<bool>,
        /// Explicit output file path (fenced). Default: the session output dir
        /// or <project>/exports/gif_<in>_<out>.gif.
        path: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let (project, edl, dir, _at) = snapshot_for_media_io(state, "export.gif.nests").await?;
    if edl.duration_ms == 0 {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "timeline is empty — nothing to export",
            "the open timeline has no clips with a duration to export",
        )
        .with_suggested_action("Insert a clip into the timeline, then call export.gif again."));
    }
    // Default = the first 15 s of the timeline (a GIF wants to be short); an
    // explicit range overrides. Clamp the end to the timeline duration.
    let range = a.range_ms.unwrap_or([0, edl.duration_ms.min(15_000)]);
    if range[1] <= range[0] {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "range_ms must be [start, end) with end > start",
            format!("got {range:?}"),
        )
        .with_suggested_action(
            "Pass range_ms with an end time greater than its start to export.gif.",
        ));
    }
    let span = range[1].saturating_sub(range[0]);
    if span > 30_000 {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("GIF range {span} ms exceeds the 30 s cap"),
            "the selected GIF span is longer than the 30-second limit",
        )
        .with_suggested_action(
            "export a ≤30 s window, or use render.final/export.range for a long clip",
        ));
    }
    let fps = a.fps.unwrap_or(12);
    let width = a.width.unwrap_or(480);
    let dither = a.dither.unwrap_or_else(|| "floyd".into());
    // A draft-tier temp render is plenty — the GIF re-quantizes to 256 colours
    // anyway, so a high-CRF source clip would only waste encode time.
    let preset = cut_media::render::RenderPreset::named("draft").unwrap_or_default();
    let out = fence_output_path(
        &dir,
        a.path.as_deref(),
        &format!("exports/gif_{}_{}.gif", range[0], range[1]),
        OutputPathPolicy::GIF,
    )?;
    let mut preset = preset;
    cut_media::render::check_command_budget(&project, &edl)?;
    let mut resources = preflight::export_preflight(
        &project,
        &edl,
        &out,
        &mut preset,
        &cut_media::render::RenderOptions::default(),
    )?;
    let gif_width = width.clamp(64, 1920);
    let gif_height = ((u64::from(gif_width) * u64::from(project.settings.height)
        / u64::from(project.settings.width.max(1))) as u32
        + 1)
        & !1;
    let mut gif_preset = cut_media::render::RenderPreset {
        name: "gif".into(),
        video_args: vec!["-c:v".into(), "gif".into()],
        audio_args: vec![],
    };
    let palette = preflight::post_pass_preflight(
        &project,
        range[1].min(edl.duration_ms).saturating_sub(range[0]),
        &out,
        &mut gif_preset,
        gif_width,
        gif_height,
        Some(fps.clamp(2, 50)),
    )?;
    resources.json["post_pass"] = palette.json;
    resources.warnings.extend(palette.warnings);
    let (p, e, o) = (project, edl, out.clone());
    run_blocking("export.gif", move || {
        let stage = cut_media::PrivateStageDir::new()?;
        let staged_mp4 = stage.reserve_named_file("gif_source.mp4")?;
        let stage_fence = cut_media::PathFence::new(stage.path())?;
        cut_media::render::render_range(
            &p,
            &e,
            &stage_fence,
            &staged_mp4,
            &preset,
            range,
            cut_media::render::RenderOptions::default(),
            None,
        )?;
        cut_media::gif::make_gif(&staged_mp4, &o, fps, width, &dither)?;
        Ok(())
    })
    .await?;

    if a.to_asset != Some(false) {
        let imp = media_import(
            state,
            json!({ "path": out.display().to_string(), "rationale": format!("GIF of timeline range {}-{}ms", range[0], range[1]) }),
            actor,
        )
        .await?;
        let res = imp.result.unwrap_or(Value::Null);
        return Ok(VerbResult::ok(json!({
            "path": out, "fps": fps, "width": width, "range_ms": range,
            "asset_id": res.get("asset_id").cloned().unwrap_or(Value::Null),
            "job_id": res.get("job_id").cloned().unwrap_or(Value::Null),
            "resources": resources.json,
        }))
        .with_warnings(resources.warnings));
    }
    Ok(VerbResult::ok(
        json!({ "path": out, "fps": fps, "width": width, "range_ms": range, "resources": resources.json }),
    ).with_warnings(resources.warnings))
}

pub(super) async fn render_frame(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        at_ms: u64,
        #[serde(default)]
        inline: bool,
        h: Option<u32>,
        #[serde(default)]
        compose: bool,
    }
    let a: Args = parse_args(args)?;
    let height = a.h.unwrap_or(cut_media::render::SCRUB_DEFAULT_HEIGHT);
    let (bytes, used_fast) = scrub_frame_bytes(state, a.at_ms, height, a.compose).await?;
    let (_project, _e, dir, _a2) = snapshot(state).await?;
    let frames = checked_internal_dir(&dir, Path::new("frames"))?;
    let path = frames.join(format!("frame_{}_{}.jpg", a.at_ms, height));
    write_output_atomic(&path, &bytes)?;
    // Report the served frame's true pixel geometry (from the JPEG header) so
    // the caller never has to guess what scale=-2:h produced.
    let (w, h) = jpeg_dimensions(&bytes).unwrap_or((0, height));
    let mut result = json!({
        "path": path,
        "mime": "image/jpeg",
        "at_ms": a.at_ms,
        "width": w,
        "height": h,
        "fast": used_fast,
    });
    if a.inline {
        use base64::Engine;
        result["base64"] = json!(base64::engine::general_purpose::STANDARD.encode(&bytes));
    }
    Ok(VerbResult::ok(result))
}

/// Read width/height from a JPEG's SOF marker (no image crate dep — we only
/// need two u16s). Returns None on a non-JPEG / truncated buffer.
pub(super) fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    // JPEG: starts FF D8; scan markers for a Start-Of-Frame (FFC0..FFCF except
    // C4/C8/CC), whose payload is [precision(1)][height(2)][width(2)].
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i + 9 < bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = bytes[i + 1];
        // SOF markers carry the dimensions.
        if (0xC0..=0xCF).contains(&marker) && marker != 0xC4 && marker != 0xC8 && marker != 0xCC {
            let h = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            let w = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32;
            return Some((w, h));
        }
        // Other markers: skip by their segment length (next 2 bytes).
        let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
        if len < 2 {
            return None;
        }
        i += 2 + len;
    }
    None
}

/// 16:9 tile width for a requested storyboard height. Ceiling first so a
/// scaled 16:9 frame can never be wider than its pad target, then round up to
/// an even pixel count for yuv420/mjpeg compatibility.
pub(super) fn storyboard_tile_width(height: u32) -> u32 {
    let width = height.saturating_mul(16).div_ceil(9).max(2);
    width + (width & 1)
}

struct StoryboardScratch {
    path: PathBuf,
}

impl StoryboardScratch {
    fn prepare(path: PathBuf) -> Result<Self, CutError> {
        match std::fs::symlink_metadata(&path) {
            Ok(_)
                if !record_recovery::is_plain_dir(&path).map_err(|_| {
                    CutError::new(error_codes::IO, "inspect storyboard scratch", "The project's scratch folder could not be checked.")
                        .with_suggested_action("Check the project's scratch folder is readable, then call render.storyboard again.")
                })? =>
            {
                return Err(CutError::new(
                    error_codes::INVALID_ARGS,
                    "linked storyboard scratch directory",
                    "The storyboard scratch directory is not a plain folder.",
                ).with_suggested_action("Remove the linked scratch directory and run render.storyboard again."));
            }
            Ok(_) => std::fs::remove_dir_all(&path)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        std::fs::create_dir(&path)?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for StoryboardScratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn storyboard_assembly_error(_error: CutError) -> CutError {
    CutError::new(
        error_codes::FFMPEG,
        "could not assemble the storyboard",
        "the extracted frames could not be scaled and tiled into one image",
    )
    .with_suggested_action(
        "retry once; if it continues, open Settings > Video & performance and re-check FFmpeg",
    )
}

pub(super) async fn write_storyboard_tiles<F, Fut>(
    count: usize,
    dur: u64,
    height: u32,
    compose: bool,
    tmp: &Path,
    mut extract: F,
) -> Result<Vec<Value>, CutError>
where
    F: FnMut(usize, u64, u32, bool) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<u8>, CutError>>,
{
    let mut warnings = Vec::new();
    for i in 0..count {
        let at = (dur * (2 * i as u64 + 1) / (2 * count as u64)).min(dur.saturating_sub(1));
        let bytes = match extract(i, at, height, compose).await {
            Ok(bytes) => bytes,
            Err(err)
                if err.code == error_codes::RENDER_CANCELLED
                    || err.code == error_codes::CONFLICT =>
            {
                return Err(err);
            }
            Err(err) => {
                warnings.push(json!({
                    "index": i,
                    "at_ms": at,
                    "code": err.code,
                    "message": err.message,
                    "cause": err.cause,
                }));
                let width = storyboard_tile_width(height);
                let h = height.max(2);
                run_blocking("render.storyboard.black", move || {
                    cut_media::render::black_frame_jpeg(width, h)
                })
                .await?
            }
        };
        std::fs::write(tmp.join(format!("f{i:03}.jpg")), &bytes)?;
    }
    Ok(warnings)
}

/// render.storyboard{count?, h?, compose?, inline?} → a contact-sheet image:
/// `count` evenly-spaced frames of the composed timeline tiled into a grid
/// (binary verb, the binary-output contract: {path, mime} by default, `inline` adds base64). The
/// agent/judge's "see the whole edit at a glance" view — one image instead of N
/// frame fetches. Fast proxy-scrub frames by
/// default; `compose:true` forces exact composed frames (captions/overlays).
/// Written to the engine-owned `frames/` dir (no caller path → no fence needed,
/// same as render.frame).
pub(super) async fn render_storyboard(
    state: &AppState,
    args: Value,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct Args {
        count: Option<usize>,
        h: Option<u32>,
        #[serde(default)]
        compose: bool,
        #[serde(default)]
        inline: bool,
    }
    let a: Args = parse_args(args)?;
    let count = a.count.unwrap_or(12).clamp(1, 100);
    let height = a.h.unwrap_or(180).clamp(60, 720);
    let generation = state.frame_generation();
    let (project, edl, dir, at_op) =
        snapshot_for_media_io(state, "render.storyboard.nests").await?;
    if edl.duration_ms == 0 {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "timeline is empty — no frames for a timeline contact sheet",
            "EDL duration is 0 ms",
        )
        .with_suggested_action("insert at least one clip first"));
    }
    let dur = edl.duration_ms;
    let frames_dir = checked_internal_dir(&dir, Path::new("frames"))?;
    // Engine-owned scratch subdir for the per-frame JPEGs (cleaned up after).
    let scratch = StoryboardScratch::prepare(frames_dir.join(".sb_tmp"))?;
    // Extract `count` frames at the MIDPOINT of each equal slice. A contact
    // sheet is a review aid, so a single bad source frame becomes a visible
    // black tile plus structured warning instead of aborting the whole sheet.
    let frame_warnings = write_storyboard_tiles(
        count,
        dur,
        height,
        a.compose,
        scratch.path(),
        |_, at, height, compose| {
            let state = state.clone();
            let project = project.clone();
            let edl = edl.clone();
            let dir = dir.clone();
            let at_op = at_op.clone();
            async move {
                let (bytes, _fast) = scrub_frame_bytes_from_snapshot(
                    &state,
                    project,
                    edl,
                    dir,
                    at_op,
                    at,
                    height,
                    compose,
                    FrameResourceClass::Preview,
                    generation,
                )
                .await?;
                Ok(bytes)
            }
        },
    )
    .await?;
    // Grid: roughly square, columns ≥ rows. Each frame letterboxed into a 16:9
    // box at the requested height so the tile filter gets uniform inputs.
    let cols = (count as f64).sqrt().ceil() as usize;
    let rows = count.div_ceil(cols);
    let (tw, th) = (storyboard_tile_width(height), height.max(2));
    let out = frames_dir.join(format!("storyboard_{count}_{height}.jpg"));
    let reserved = tempfile::Builder::new()
        .prefix(".storyboard-")
        .suffix(".jpg")
        .tempfile_in(&frames_dir)?;
    let tmp_out = reserved.path().to_path_buf();
    let _temporary_path = reserved.into_temp_path();
    let ff_args = storyboard_ffmpeg_args(scratch.path(), cols, rows, tw, th, &tmp_out);
    run_blocking("render.storyboard", move || {
        cut_media::ffmpeg::run_ffmpeg_image_sequence(&ff_args)
    })
    .await
    .map_err(storyboard_assembly_error)?;
    publish_output_atomic(&tmp_out, &out)?;
    let mut result = json!({
        "path": out, "mime": "image/jpeg",
        "count": count, "grid": [cols, rows],
        "frame_height": height, "duration_ms": dur,
        "fallback_frames": frame_warnings.len(),
        "frame_warnings": frame_warnings,
    });
    if a.inline {
        use base64::Engine;
        let bytes = std::fs::read(&out)?;
        result["base64"] = json!(base64::engine::general_purpose::STANDARD.encode(&bytes));
    }
    Ok(VerbResult::ok(result))
}

fn storyboard_ffmpeg_args(
    scratch_dir: &std::path::Path,
    cols: usize,
    rows: usize,
    tw: u32,
    th: u32,
    out_path: &std::path::Path,
) -> Vec<String> {
    let pattern = std::path::Path::new(&cut_media::ffmpeg::escape_image2_pattern_dir(scratch_dir))
        .join("f%03d.jpg");
    let vf = format!(
        "scale={tw}:{th}:force_original_aspect_ratio=decrease,\
         pad={tw}:{th}:-1:-1:color=black,tile={cols}x{rows}:padding=4:color=black"
    );
    vec![
        "-y".into(),
        "-framerate".into(),
        "1".into(),
        "-pattern_type".into(),
        "sequence".into(),
        "-i".into(),
        pattern.to_string_lossy().into_owned(),
        "-vf".into(),
        vf,
        "-frames:v".into(),
        "1".into(),
        "-update".into(),
        "1".into(),
        out_path.to_string_lossy().into_owned(),
    ]
}

#[cfg(test)]
mod storyboard_internal_tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn internal_render_directory_rejects_linked_components() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project.cutproj");
        let outside = root.path().join("outside");
        std::fs::create_dir(&project).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, project.join("frames")).unwrap();
        assert!(checked_internal_dir(&project, Path::new("frames")).is_err());
        assert!(std::fs::read_dir(&outside).unwrap().next().is_none());
        assert!(checked_internal_dir(&project, Path::new("receipts"))
            .unwrap()
            .is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn internal_render_write_replaces_linked_leaf() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project.cutproj");
        std::fs::create_dir(&project).unwrap();
        let frames = checked_internal_dir(&project, Path::new("frames")).unwrap();
        let outside = root.path().join("outside.jpg");
        std::fs::write(&outside, b"outside").unwrap();
        let frame = frames.join("frame_100_180.jpg");
        std::os::unix::fs::symlink(&outside, &frame).unwrap();
        write_output_atomic(&frame, b"frame").unwrap();
        assert_eq!(std::fs::read(&outside).unwrap(), b"outside");
        assert_eq!(std::fs::read(&frame).unwrap(), b"frame");
    }

    #[cfg(unix)]
    #[test]
    fn internal_sheet_copy_replaces_linked_leaf() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source.jpg");
        let outside = root.path().join("outside.jpg");
        let target = root.path().join("qc.jpg");
        std::fs::write(&source, b"sheet").unwrap();
        std::fs::write(&outside, b"outside").unwrap();
        std::os::unix::fs::symlink(&outside, &target).unwrap();
        copy_internal_file_atomic(&source, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"sheet");
        assert_eq!(std::fs::read(&outside).unwrap(), b"outside");
    }

    #[test]
    fn preview_frame_size_limit_preserves_4k_and_export_controls() {
        assert_eq!(checked_preview_height(540, 16, 9).unwrap(), 540);
        assert_eq!(checked_preview_height(2160, 16, 9).unwrap(), 2160);

        let too_tall = checked_preview_height(2161, 16, 9).unwrap_err();
        assert_eq!(too_tall.code, error_codes::INVALID_ARGS);
        assert!(too_tall.cause.contains("h=2161"));

        let too_wide = checked_preview_height(2160, 2, 1).unwrap_err();
        assert_eq!(too_wide.code, error_codes::INVALID_ARGS);
        assert!(too_wide.cause.contains("4320x2160"));

        assert_eq!(
            frame_height_for_class(FrameResourceClass::Export, 4320, 16, 9).unwrap(),
            4320,
            "export.frame retains its explicit full-resolution still contract"
        );
    }

    /// Item 141: a full-resolution still of an 8192x8192 project format is
    /// refused at admission, before any frame is composed.
    #[test]
    fn still_export_refuses_a_frame_over_the_limit() {
        let error = frame_height_for_class(FrameResourceClass::Export, 8192, 8192, 8192)
            .expect_err("8192x8192 is over the frame area limit");
        assert_eq!(error.code, error_codes::INVALID_ARGS);
        assert!(
            error
                .message
                .starts_with("still export 8192x8192 is too large"),
            "{}",
            error.message
        );
        assert!(error.suggested_action.unwrap().contains("project.format"));
        assert_eq!(
            frame_height_for_class(FrameResourceClass::Export, 4320, 8192, 4320).unwrap(),
            4320
        );
    }

    #[test]
    fn tile_width_is_ceiling_based_and_even() {
        for (height, expected) in [
            (90, 160),
            (120, 214),
            (150, 268),
            (180, 320),
            (200, 356),
            (240, 428),
            (360, 640),
        ] {
            let width = storyboard_tile_width(height);
            assert_eq!(width, expected, "height {height}");
            assert_eq!(width % 2, 0, "height {height} must produce even width");
            assert!(
                width.saturating_mul(9) >= height.saturating_mul(16),
                "height {height} must never floor below 16:9"
            );
        }
    }

    #[test]
    fn scratch_guard_cleans_after_an_error_exit() {
        fn fail_inside(path: PathBuf) -> Result<(), CutError> {
            let scratch = StoryboardScratch::prepare(path)?;
            std::fs::write(scratch.path().join("private-frame.jpg"), b"fixture")?;
            Err(CutError::new(
                error_codes::FFMPEG,
                "deliberate ffmpeg failure",
                "private stderr and scratch path",
            ))
        }

        let root = tempfile::tempdir().unwrap();
        let scratch = root.path().join(".sb_tmp");
        assert!(fail_inside(scratch.clone()).is_err());
        assert!(!scratch.exists(), "scratch must be removed on error");
    }

    #[test]
    fn assembly_error_envelope_drops_raw_stderr_and_private_paths() {
        let private = "/private/project/frames/.sb_tmp/f001.jpg";
        let mapped = storyboard_assembly_error(CutError::new(
            error_codes::FFMPEG,
            "ffmpeg exited with 234",
            format!("Padded dimensions failed for {private}\nraw stderr"),
        ));
        let encoded = serde_json::to_string(&mapped).unwrap();
        assert_eq!(mapped.code, error_codes::FFMPEG);
        assert!(!encoded.contains(private));
        assert!(!encoded.contains("raw stderr"));
        let action = mapped.suggested_action.unwrap();
        assert!(
            action.contains("Settings > Video & performance"),
            "{action}"
        );
        assert!(!action.contains("Environment"), "{action}");
    }

    #[test]
    fn storyboard_sequence_assembles_inside_percent_named_project_dir() {
        let root = tempfile::tempdir().unwrap();
        let proj_pct = root.path().join("proj%03d.cutproj");
        let proj_001 = root.path().join("proj001.cutproj");
        let scratch = proj_pct.join(".sb_tmp");
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::create_dir_all(&proj_001).unwrap();
        let tile = cut_media::render::black_frame_jpeg(32, 18).unwrap();
        std::fs::write(scratch.join("f000.jpg"), &tile).unwrap();
        std::fs::write(scratch.join("f001.jpg"), &tile).unwrap();

        let out = proj_pct.join("storyboard.jpg");
        let ff_args = storyboard_ffmpeg_args(&scratch, 2, 1, 32, 18, &out);
        cut_media::ffmpeg::run_ffmpeg_image_sequence(&ff_args)
            .expect("storyboard assembly must escape % in project dir and use -update 1");
        assert!(out.is_file(), "expected storyboard at {}", out.display());
        assert!(!proj_001.join("storyboard.jpg").exists());
    }
}

/// render.final{path?, preset?, profile?, fit?, resolution?, rationale?} —
/// render job; on success AUTO-runs verify.checks and assembles + persists +
/// broadcasts the RenderReceipt. Event order guaranteed: job_progress* →
/// render_done → receipt_ready (the event-ordering contract — published sequentially from this
/// one task).
///
/// Framing options — DEFAULTS UNCHANGED so existing op logs replay
/// byte-identical: `fit` (contain = current behavior = default | cover =
/// crop-to-fill) and `resolution` (project = settings geometry = default |
/// match_source = largest source video). Quality presets (draft/standard/high)
/// are independent of these (they pick encoder effort, not geometry).
/// Map a `"w:h"` aspect string to concrete even output dimensions, using the
/// social-video baseline of 1080 px on the SHORTER side (9:16 → 1080×1920,
/// 16:9 → 1920×1080, 1:1 → 1080×1080, 4:5 → 1080×1350, …). Ratio components
/// must be small positive integers (1..=100). Callers wanting non-1080 output
/// pass explicit width+height instead.
pub(super) fn dims_from_aspect(s: &str) -> Result<(u32, u32), CutError> {
    let bad = || {
        CutError::new(
            error_codes::INVALID_ARGS,
            format!("'{s}' is not a valid aspect ratio"),
            "the aspect is not two small positive whole numbers separated by a colon",
        ).with_suggested_action("Pass aspect as W:H, such as 9:16 or 16:9, to render.final, render.reframe, or render.bundle.")
    };
    let (a, b) = s.split_once(':').ok_or_else(bad)?;
    let rw: u32 = a.trim().parse().map_err(|_| bad())?;
    let rh: u32 = b.trim().parse().map_err(|_| bad())?;
    if rw == 0 || rh == 0 || rw > 100 || rh > 100 {
        return Err(bad());
    }
    let base = 1080.0_f64;
    let even = |v: f64| (v.round() as u32) & !1u32;
    let (w, h) = if rw <= rh {
        (base, base * rh as f64 / rw as f64)
    } else {
        (base * rw as f64 / rh as f64, base)
    };
    Ok((even(w).max(2), even(h).max(2)))
}

/// Value following `flag` in an ffmpeg arg vec ("-c:v" → "libx264"|"hevc_nvenc").
/// Used to label the receipt with the encoder that actually ran.
fn video_arg_value(args: &[String], flag: &str) -> String {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
        .unwrap_or_default()
}

/// Plain words for why the post-render checks were not measured. A missing
/// captions runtime reads as what it is (something to install), never as a
/// failed render; any other cause is named by its own message.
pub(super) fn unmeasured_reason(error: &CutError) -> String {
    let message = error.message.trim();
    let mut chars = message.chars();
    let lowered = match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect::<String>(),
        None => "the post-render analysis could not run".to_string(),
    };
    if cut_perception::is_captions_not_installed(error) {
        format!("not measured, because {lowered}")
    } else {
        format!("not measured, because the post-render analysis failed: {lowered}")
    }
}

/// What an agent reads when the optional analysis tools are not set up: what is
/// missing, which verb sets it up, and what the person clicks.
pub(super) fn captions_setup_needed(error: &CutError) -> Value {
    json!({
        "missing": "captions_runtime",
        "what": "Captions and transcription (the analysis tools) are not installed",
        "setup_verb": "system.setup_perception",
        "person_action": "Install captions",
        "suggested_action": error.suggested_action,
    })
}

/// Mark the checks whose facts come from the post-render sidecar as
/// UNMEASURED when that sidecar fails. Their `pass:false` keeps the aggregate
/// receipt non-green, while the structured status prevents the UI/autopilot
/// from misreporting a runtime gap as a content defect.
pub(super) fn mark_output_checks_unmeasured(
    checks: &mut [cut_core::CheckResult],
    error: &CutError,
) {
    let mapped = if error.marker.is_some() || error.io_diagnostic.is_some() {
        crate::jobs::outcome::for_job_result_error("", error.clone())
    } else {
        error.clone()
    };
    let reason = unmeasured_reason(&mapped);
    let runtime_error = serde_json::to_value(&mapped).unwrap_or(Value::Null);
    // A check that does not apply to this export needs no measurement: it
    // stays "not applicable", never "unmeasured".
    for check in checks.iter_mut().filter(|check| {
        !cut_core::is_not_applicable(check)
            && matches!(
                check.name.as_str(),
                cut_core::check_names::LUFS
                    | cut_core::check_names::BLACK_OR_FROZEN_FRAMES
                    | cut_core::check_names::UNIFORM_BORDER
                    | cut_core::check_names::SILENCE_AT_EDGES
            )
    }) {
        let attempted_details = std::mem::replace(&mut check.details, Value::Null);
        check.pass = false;
        check.details = json!({
            "status": "unmeasured",
            "measured": false,
            "reason": reason,
            "suggested_action": mapped.suggested_action,
            "runtime_error": runtime_error,
            "attempted_details": attempted_details,
        });
    }
}

pub(super) fn target_size_video_kbps(
    target_size_mb: f64,
    duration_ms: u64,
    audio_kbps_budget: u32,
) -> Result<u32, CutError> {
    if !(target_size_mb.is_finite() && target_size_mb > 0.0) {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("invalid target_size_mb {target_size_mb}"),
            "target_size_mb is a positive number of megabytes (e.g. 25)",
        )
        .with_suggested_action("Pass a positive target_size_mb, such as 25, to render.final."));
    }
    let dur_sec = std::time::Duration::from_millis(duration_ms)
        .as_secs_f64()
        .max(0.1);
    let total_kbps = (target_size_mb * 8.0 * 1024.0) / dur_sec;
    let vkbps = ((total_kbps - f64::from(audio_kbps_budget)) * 0.90).floor();
    if vkbps < 50.0 {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("target_size_mb {target_size_mb} is too small for a {dur_sec:.1}s timeline"),
            format!("after {audio_kbps_budget}k audio there is < 50 kbps left for video"),
        )
        .with_suggested_action(
            "raise target_size_mb, shorten the timeline, or lower audio_bitrate",
        ));
    }
    if !vkbps.is_finite() || vkbps > f64::from(u32::MAX) {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("target_size_mb {target_size_mb} is too large for a {dur_sec:.1}s timeline"),
            format!("computed video bitrate {vkbps:.0} kbps exceeds u32::MAX"),
        )
        .with_suggested_action("lower target_size_mb or pass an explicit bitrate"));
    }
    floor_f64_to_u32(vkbps).ok_or_else(|| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "target_size_mb could not be converted to video bitrate",
            format!("computed video bitrate {vkbps:.0} kbps is outside u32 range"),
        )
        .with_suggested_action(
            "Choose a smaller target_size_mb or a longer output range in render.final.",
        )
    })
}

fn floor_f64_to_u32(value: f64) -> Option<u32> {
    if !value.is_finite() || value < 0.0 || value > f64::from(u32::MAX) {
        return None;
    }
    let mut lo = 0u32;
    let mut hi = u32::MAX;
    while lo < hi {
        let span = hi - lo;
        let mid = lo + (span / 2) + (span % 2);
        if f64::from(mid) <= value {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    Some(lo)
}

fn receipt_id(prefix: &str, n: usize) -> String {
    format!("{prefix}_{n:03}")
}

fn receipt_id_taken(receipts: &Path, id: &str) -> bool {
    receipts.join(format!("{id}.json")).exists()
        || receipts.join(format!(".{id}.reserved")).exists()
}

pub(super) fn next_receipt_id_preview(receipts: &Path, prefix: &str) -> String {
    for n in 1.. {
        let id = receipt_id(prefix, n);
        if !receipt_id_taken(receipts, &id) {
            return id;
        }
    }
    unreachable!("unbounded receipt id iterator")
}

pub(super) fn reserve_receipt_id(
    receipts: &Path,
    prefix: &str,
) -> Result<(String, PathBuf), CutError> {
    std::fs::create_dir_all(receipts)?;
    for n in 1.. {
        let id = receipt_id(prefix, n);
        if receipts.join(format!("{id}.json")).exists() {
            continue;
        }
        let marker = receipts.join(format!(".{id}.reserved"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)
        {
            Ok(mut file) => {
                use std::io::Write as _;
                let _ = writeln!(file, "{}", OpRecord::now_ts());
                return Ok((id, marker));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!("unbounded receipt id iterator")
}

/// Owns a claimed receipt id until the asynchronous render either persists its
/// canonical receipt or exits. Every early error and cancellation path drops
/// this guard, so a job that never emits `receipt_ready` cannot permanently
/// consume a render id.
pub(super) struct ReceiptIdReservation {
    marker: Option<PathBuf>,
}

impl ReceiptIdReservation {
    pub(super) fn new(marker: PathBuf) -> Self {
        Self {
            marker: Some(marker),
        }
    }

    fn release(&mut self) {
        if let Some(marker) = self.marker.take() {
            let _ = std::fs::remove_file(marker);
        }
    }
}

impl Drop for ReceiptIdReservation {
    fn drop(&mut self) {
        self.release();
    }
}

/// Test-only pause after the export file is published (see the render job).
#[cfg(test)]
pub(super) static PAUSE_AFTER_PUBLISH_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
pub(super) mod final_snapshot_gate {
    use std::sync::{Arc, Mutex, OnceLock};
    use tokio::sync::Notify;

    #[derive(Clone)]
    pub struct Gate {
        pub path: String,
        pub reached: Arc<Notify>,
        pub release: Arc<Notify>,
    }

    static GATE: OnceLock<Mutex<Option<Gate>>> = OnceLock::new();
    fn slot() -> &'static Mutex<Option<Gate>> {
        GATE.get_or_init(|| Mutex::new(None))
    }
    pub fn install(value: Option<Gate>) {
        *slot().lock().unwrap() = value;
    }
    pub async fn wait(path: Option<&str>) {
        let gate = slot()
            .lock()
            .unwrap()
            .as_ref()
            .filter(|gate| path == Some(gate.path.as_str()))
            .cloned();
        if let Some(gate) = gate {
            gate.reached.notify_one();
            gate.release.notified().await;
        }
    }
}

pub(super) async fn render_final(
    state: &AppState,
    args: Value,
    _actor: Actor,
) -> Result<VerbResult, CutError> {
    #[cfg(test)]
    let gate_path = args["path"].as_str().map(str::to_owned);
    #[derive(serde::Deserialize, Default)]
    struct Args {
        path: Option<String>,
        preset: Option<String>,
        profile: Option<String>,
        fit: Option<String>,
        resolution: Option<String>,
        aspect: Option<String>,
        width: Option<u32>,
        height: Option<u32>,
        normalize_loudness: Option<i32>,
        /// Output FILE FORMAT (codec+container): h264|hevc|vp9|prores|av1.
        /// Default h264/mp4 (byte-identical to a no-format render). The `preset`
        /// (draft/standard/high) is the quality tier WITHIN the chosen codec.
        format: Option<String>,
        /// Encoder tier: "auto" (default) uses the GPU/hardware encoder when one
        /// is present (NVENC/QSV/AMF/VideoToolbox — much faster, and AV1-HW is the
        /// quality ceiling); "off" forces the software encoder (byte-deterministic,
        /// max libx264 quality). Only h264/hevc/av1 have a hardware tier.
        hardware: Option<String>,
        /// Target VIDEO bitrate for rate-targeted publishing (e.g. "12M", "8000k",
        /// bare = kbps). Default: omitted = quality-targeted CRF (the byte-identical
        /// path). Setting it switches the encoder to a real bitrate target — needed
        /// to hit a platform spec. ProRes ignores it (profile-fixed).
        bitrate: Option<String>,
        /// Target output FILE SIZE in MB — "fit under X" (Discord 25, email, etc.).
        /// Computes the video bitrate that keeps the file under the size (from the
        /// timeline duration, reserving audio, 90% headroom) and renders VBR-under.
        /// Mutually exclusive with `bitrate`. ProRes ignores it.
        target_size_mb: Option<f64>,
        /// Rate control WHEN `bitrate` is set: "vbr" (default — average target,
        /// caps ~1.45× for motion headroom) or "cbr" (constant — pins the rate,
        /// for strict-ingest platforms/live). Ignored without `bitrate`.
        rate_control: Option<String>,
        /// Target AUDIO bitrate (e.g. "384k", "192k"). Default: the format's
        /// audio rate (192k AAC). Lossless formats (wav/prores PCM) ignore it.
        audio_bitrate: Option<String>,
        /// Output colour handling: "sdr" (default, BT.709 tone-mapped) or
        /// "keep_hdr" (10-bit BT.2020 HLG/PQ on HEVC Main 10 or AV1 10-bit).
        color: Option<String>,
        #[serde(default)]
        allow_stale_recordings: bool,
        #[serde(default)]
        dry_run: bool,
    }
    // STRICT parse (not unwrap_or_default): a TYPE mismatch on a known key would
    // otherwise collapse the WHOLE struct to defaults silently — e.g.
    // `dry_run:"true"` (string) would become false and run a full slow encode
    // instead of returning the plan, and a bad width/height would render at the
    // wrong geometry. parse_args surfaces it as an actionable invalid_args error.
    let a: Args = parse_args(args)?;
    // Footage profile for the auto-run check battery — parsed
    // NOW so a typo fails fast, not after a long encode. None = the strict
    // talking_head battery (cut-perception's default).
    let profile = a
        .profile
        .as_deref()
        .map(str::parse::<cut_perception::FootageProfile>)
        .transpose()
        .map_err(|e| {
            CutError::new(error_codes::INVALID_ARGS, "Unknown content type for quality checks", e)
                .with_suggested_action("Choose Talking head (profile: talking_head) or Screen demo (profile: silent_screen_demo).")
        })?;
    // Framing options — parsed NOW (typo fails fast, not after a long
    // encode). Omitted = RenderOptions::default() = contain + project geometry
    // = the legacy render (byte-identical replay).
    // Parse fit but REMEMBER whether the caller set it — when reframing to an
    // explicit geometry we default fit to `cover` (contain would letterbox the
    // new frame, defeating the reframe), but never override an explicit choice.
    let fit_explicit = a
        .fit
        .as_deref()
        .map(str::parse::<cut_media::render::Fit>)
        .transpose()
        .map_err(|e| {
            CutError::new(error_codes::INVALID_ARGS, "unknown fit mode", e)
                .with_suggested_action("valid fit modes: contain (default), cover")
        })?;
    let mut resolution = a
        .resolution
        .as_deref()
        .map(str::parse::<cut_media::render::Resolution>)
        .transpose()
        .map_err(|e| {
            CutError::new(error_codes::INVALID_ARGS, "unknown resolution mode", e)
                .with_suggested_action("valid resolution modes: project (default), match_source")
        })?
        .unwrap_or_default();
    // Explicit output geometry for THIS render (reframe / multi-format publish):
    // `aspect` ("9:16","16:9","1:1","4:5",…) OR `width`+`height`. Sets
    // Resolution::Explicit, leaving the project untouched. Mutually exclusive
    // with `resolution` (project/match_source) — both would be ambiguous.
    let override_geo: Option<(u32, u32)> = match (a.aspect.as_deref(), a.width, a.height) {
        (None, None, None) => None,
        (Some(asp), None, None) => Some(dims_from_aspect(asp)?),
        (None, Some(w), Some(h)) => Some((w, h)),
        (Some(_), _, _) => {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "render output has both an aspect choice and explicit width and height",
                "both forms set output dimensions, so they conflict",
            )
            .with_suggested_action(
                "Pass aspect or both width and height to render.final, not both forms.",
            ))
        }
        (None, _, _) => {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "width and height must be given together",
                "an output frame needs both dimensions",
            )
            .with_suggested_action(
                "Pass both width and height to render.final, or choose aspect instead.",
            ))
        }
    };
    if let Some((w, h)) = override_geo {
        if a.resolution.is_some() {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "aspect/width/height conflict with resolution",
                "an explicit frame size and resolution mode were both supplied",
            ).with_suggested_action("Pass either aspect or width and height, or pass resolution, to render.final; omit the other form."));
        }
        cut_core::frame_size::check_frame_size(w, h, "render output (width/height)")?;
        resolution = cut_media::render::Resolution::Explicit {
            width: w,
            height: h,
        };
    }
    // Match preview framing at every output geometry; explicit fit still wins.
    let fit = fit_explicit.unwrap_or_default();
    // Loudness normalization target (LUFS) — validated NOW (fails fast, not
    // after a long encode). Sane broadcast/streaming range; outside it is a
    // typo or a unit mistake. None = no normalization (byte-identical replay).
    let loudness_target =
        match a.normalize_loudness {
            Some(t) if !(-40..=-5).contains(&t) => return Err(CutError::new(
                error_codes::INVALID_ARGS,
                format!("normalize_loudness {t} LUFS is out of range"),
                "integrated-loudness targets sit in roughly -40..-5 LUFS",
            )
            .with_suggested_action(
                "use a standard target: -16 (long-form), -14 (social), -23 (EBU R128 broadcast)",
            )),
            other => other,
        };
    let color_mode = match a.color.as_deref() {
        None => cut_media::render::RenderColorMode::Sdr,
        Some(s) => s.parse::<cut_media::render::RenderColorMode>().map_err(|e| {
            CutError::new(
                error_codes::INVALID_ARGS,
                e,
                "color must be \"sdr\" (default) or \"keep_hdr\"",
            )
            .with_suggested_action(
                "omit color (or pass color:\"sdr\") for SDR BT.709, or color:\"keep_hdr\" with format:\"hevc\" or \"av1\"",
            )
        })?,
    };
    let render_opts = cut_media::render::RenderOptions {
        fit,
        resolution,
        loudness_target,
        color: color_mode,
    };
    super::edit_tools::ensure_overlay_movies(state).await?;
    #[cfg(test)]
    final_snapshot_gate::wait(gate_path.as_deref()).await;
    let (project, edl, dir, at_op) = snapshot(state).await?;
    crate::screen_record::take_edit::guard_export(&project, a.allow_stale_recordings)?;
    cut_media::render::check_command_budget(&project, &edl)?;
    source_admission::admit_snapshot_sources(state, &project, &edl, &dir).await?;
    // Preserve verified proxy-decode checks for the output receipt.
    // Render facts are a separate runtime view, not a persisted probe edit.
    let verification_project = project.clone();
    let (p, d) = (project.clone(), dir.clone());
    let project = run_blocking("render.final.sources", move || {
        Ok(cut_media::render::measured_for_reverse(&p, &d).unwrap_or(p))
    })
    .await?;
    // Quality tier (draft|standard|high) — validate up front so an unknown name
    // errors BEFORE any encode. It shifts the rate knob within the chosen codec.
    let quality = a.preset.as_deref().unwrap_or("standard");
    if cut_media::render::RenderPreset::named(quality).is_none() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("unknown preset '{quality}'"),
            format!(
                "presets: {} (default standard)",
                cut_media::render::PRESET_NAMES.join("|")
            ),
        )
        .with_suggested_action("draft = fast review, standard = default, high = hero asset"));
    }
    // Output FORMAT (codec + container). Default h264/mp4 for SDR; hevc Main10
    // when color="keep_hdr" omits format.
    let default_format = if color_mode == cut_media::render::RenderColorMode::KeepHdr {
        "hevc"
    } else {
        "h264"
    };
    let format = a.format.as_deref().unwrap_or(default_format);
    let (mut video_args, audio_args, mut ext) =
        cut_media::render::format_codec_args_for_color(format, quality, color_mode).ok_or_else(|| {
            if color_mode == cut_media::render::RenderColorMode::KeepHdr
                && cut_media::render::format_codec_args(format, quality).is_some()
            {
                CutError::new(
                    error_codes::INVALID_ARGS,
                    format!("Keep HDR needs H.265 (HEVC) or AV1 10-bit; format '{format}' cannot carry 10-bit HDR"),
                    "the selected format cannot carry a 10-bit HDR video",
                )
                .with_suggested_action(
                    "Pass format:\"hevc\" or format:\"av1\" with color:\"keep_hdr\", or export SDR (color:\"sdr\").",
                )
            } else {
                CutError::new(
                    error_codes::INVALID_ARGS,
                    format!("unknown format '{format}'"),
                    format!("formats: {} (default h264)", cut_media::render::FORMAT_NAMES.join("|")),
                )
                .with_suggested_action(
                    "h264 = universal mp4 (default), hevc = ~30-50% smaller, vp9 = web/webm, prores = pro/mov, av1 = highest quality (slow without a GPU)",
                )
            }
        })?;
    // An explicit path is part of the public request boundary, not render
    // setup. In particular, the automatic hardware tier below can run ffmpeg
    // capability probes, so reject an escaping path before starting that work
    // (or reserving a render receipt).
    let explicit_out = a
        .path
        .as_deref()
        .map(|path| {
            fence_output_path(
                &dir,
                Some(path),
                &format!("exports/render.{ext}"),
                OutputPathPolicy::exact(ext),
            )
        })
        .transpose()?;
    cut_media::render::check_command_budget(&project, &edl)?;
    // GPU/HARDWARE encoder tier: use the GPU when the
    // desktop has one). "auto" (default) swaps in the detected HW encoder for the
    // codec — much faster (and AV1-HW is the quality ceiling); "off" forces the
    // software encoder. Only h264/hevc/av1 have a HW tier; vp9/prores stay
    // software. The HW encoder is PROBE-VERIFIED (a real test encode), so a swap
    // never lands on a non-working encoder. The receipt records what actually ran.
    let hw_mode = a.hardware.as_deref().unwrap_or("auto");
    let base_codec = match format {
        "h264" | "mp4" => "h264",
        "hevc" | "h265" => "hevc",
        "av1" => "av1",
        _ => "",
    };
    let mut encoder = video_arg_value(&video_args, "-c:v"); // software default label
    let hardware_requested = hw_mode != "off";
    // Why the hardware tier was not used, when it was asked for and software ran.
    let mut software_fallback: Option<cut_media::hwencode::SoftwareFallback> = None;
    if color_mode == cut_media::render::RenderColorMode::KeepHdr {
        if hardware_requested {
            software_fallback = Some(cut_media::hwencode::SoftwareFallback {
                message: format!(
                    "Keep HDR uses 10-bit software {encoder}; hardware encoders in Cut currently target 8-bit SDR."
                ),
                detail: None,
            });
        }
    } else if hardware_requested && base_codec.is_empty() {
        software_fallback = Some(cut_media::hwencode::software_fallback("", 0, 0));
    }
    if color_mode != cut_media::render::RenderColorMode::KeepHdr
        && hw_mode != "off"
        && !base_codec.is_empty()
    {
        let q = match quality {
            "draft" => 0usize,
            "high" => 2,
            _ => 1,
        };
        // Resolve the REAL output geometry first. A hardware encoder that runs
        // fine at 4K can refuse 8K outright (NVENC's H.264 engine stops at
        // 4096 px), and swapping it in blind fails the job at encoder-open time
        // instead of simply rendering more slowly in software.
        // `output_geometry` covers every resolution mode, including
        // `match_source`, whose size is only knowable from the timeline.
        let (out_w, out_h) = render_opts.output_geometry(&project, &edl);
        if let Some((hw_video, hw_ext)) =
            cut_media::hwencode::hw_codec_args(base_codec, q, out_w, out_h)
        {
            encoder = video_arg_value(&hw_video, "-c:v");
            video_args = hw_video;
            ext = hw_ext;
            tracing::info!(format, encoder = %encoder, "render using hardware encoder");
        } else {
            software_fallback = Some(cut_media::hwencode::software_fallback(
                base_codec, out_w, out_h,
            ));
        }
    }
    // The real output size must be one the chosen encoder can write. This
    // covers match_source too, whose size comes from the sources: an 8192x4096
    // clip renders at 8192x4096, a larger one is refused here with the limit.
    {
        let (out_w, out_h) = render_opts.output_geometry(&project, &edl);
        output_size::check_output_size(out_w, out_h, render_opts.resolution, &encoder)?;
    }
    // Colour: SDR BT.709 (default, HDR sources tone-mapped) or Keep HDR
    // (10-bit BT.2020 HLG/PQ on HEVC Main 10 or AV1 10-bit). Missing zscale,
    // missing HDR source, or missing 10-bit encoder is refused here up front.
    let color = color_plan::plan_color_for(&project, &edl, &video_args, color_mode)?;
    // BITRATE / RATE CONTROL: platform-specific publishing needs a real
    // bitrate target, not just CRF). When `bitrate` is set, rewrite the codec's
    // rate knob from quality-targeted (CRF/CQ) to VBR/CBR at that target. Parsed
    // + validated NOW (typo fails fast, before the job spawns / any encode). The
    // rewrite is encoder-aware, so it works after the HW swap too. Omitted =
    // unchanged (the byte-identical CRF path). The receipt records the target.
    let cbr = match a.rate_control.as_deref() {
        None | Some("vbr") => false,
        Some("cbr") => true,
        Some(other) => {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                format!("unknown rate_control '{other}'"),
                "rate_control is vbr (default) or cbr",
            )
            .with_suggested_action(
                "omit for vbr, or pass rate_control:\"cbr\" for constant bitrate",
            ))
        }
    };
    let mut audio_args = audio_args; // rebind: audio bitrate override may rewrite it
                                     // Audio rate used both for the actual encode AND the target-size budget
                                     // (the override, else the format default 192k AAC).
    let audio_kbps_budget = a
        .audio_bitrate
        .as_deref()
        .and_then(cut_media::render::parse_bitrate_kbps)
        .unwrap_or(192);
    // Resolve the VIDEO bitrate target from EITHER `bitrate` (explicit) OR
    // `target_size_mb` (computed to fit the file under that size) — mutually
    // exclusive. None = quality-targeted CRF (byte-identical replay).
    // The video rate target, kept for a software retry after a hardware failure.
    let mut rate_target: Option<(u32, bool)> = None;
    let bitrate_label: Option<String> = match (a.bitrate.as_deref(), a.target_size_mb) {
        (Some(_), Some(_)) => {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "pass bitrate OR target_size_mb, not both",
                "bitrate and target_size_mb both set the video's rate",
            )
            .with_suggested_action(
                "Pass either bitrate or target_size_mb to render.final, not both.",
            ));
        }
        (Some(br), None) => {
            let kbps = cut_media::render::parse_bitrate_kbps(br).ok_or_else(|| {
                CutError::new(
                    error_codes::INVALID_ARGS,
                    format!("invalid bitrate '{br}'"),
                    "bitrate is e.g. \"12M\", \"8000k\", or a bare kbps number (50..500000 kbps)",
                ).with_suggested_action("Pass a render.final bitrate such as \"12M\" or \"8000k\", within 50..500000 kbps.")
            })?;
            video_args = cut_media::render::apply_bitrate(video_args, kbps, cbr, &encoder);
            rate_target = Some((kbps, cbr));
            Some(format!("{kbps}k {}", if cbr { "cbr" } else { "vbr" }))
        }
        (None, Some(mb)) => {
            // total budget kbps = MB·8·1024 / duration_sec; reserve audio; 90%
            // headroom (VBR variance + container overhead) so the file lands UNDER.
            let kbps = target_size_video_kbps(mb, edl.duration_ms, audio_kbps_budget)?;
            // VBR-under (cbr would pad UP to the rate, defeating "stay under").
            video_args = cut_media::render::apply_bitrate(video_args, kbps, false, &encoder);
            rate_target = Some((kbps, false));
            Some(format!("≤{mb}MB→{kbps}k vbr"))
        }
        (None, None) => {
            if a.rate_control.is_some() {
                return Err(CutError::new(
                    error_codes::INVALID_ARGS,
                    "rate_control needs a bitrate target",
                    "rate_control was supplied without bitrate",
                )
                .with_suggested_action("pass bitrate (e.g. \"12M\") alongside rate_control"));
            }
            None
        }
    };
    if let Some(ab) = a.audio_bitrate.as_deref() {
        let akbps = cut_media::render::parse_bitrate_kbps(ab).ok_or_else(|| {
            CutError::new(
                error_codes::INVALID_ARGS,
                format!("invalid audio_bitrate '{ab}'"),
                "audio_bitrate is e.g. \"384k\" or \"192k\"",
            )
            .with_suggested_action(
                "Pass audio_bitrate such as \"192k\" or \"384k\" to render.final.",
            )
        })?;
        audio_args = cut_media::render::set_audio_bitrate(audio_args, akbps);
    }
    // render_id = next receipts/render_*.json index (unique per project).
    let receipts = checked_internal_dir(&dir, Path::new("receipts"))?;
    // Count only the CANONICAL receipt files `render_NNN.json` — NOT the
    // `render_NNN.output.perception.json` sidecar each render also writes (which
    // also starts with "render_" and ends ".json"). Counting both double-counted
    // every render, so ids skipped (001 → 003 → 005); this keeps them sequential.
    let (render_id, render_reservation) = if a.dry_run {
        (next_receipt_id_preview(&receipts, "render"), None)
    } else {
        let (id, marker) = reserve_receipt_id(&receipts, "render")?;
        (id, Some(ReceiptIdReservation::new(marker)))
    };
    let out = match explicit_out {
        Some(path) => path,
        None => fence_output_path(
            &dir,
            None,
            &format!("exports/{render_id}.{ext}"),
            OutputPathPolicy::exact(ext),
        )?,
    };
    // The receipt records the encoder that actually produced the output (e.g.
    // "standard" for the default software h264, "standard/hevc_nvenc" for a HW
    // HEVC render) — honest about software vs hardware + the exact codec.
    let base_name = if matches!(format, "h264" | "mp4") && encoder == "libx264" {
        quality.to_string() // byte-identical default keeps the bare name
    } else {
        format!("{quality}/{encoder}")
    };
    let mut preset = cut_media::render::RenderPreset {
        // A bitrate target is recorded on the receipt name (honest about the
        // exact encode); without it the bare name is preserved (byte-identical).
        name: match &bitrate_label {
            Some(b) => format!("{base_name} @{b}"),
            None => base_name,
        },
        video_args,
        audio_args,
    };
    // Item 82: estimate memory and output size, compare with this computer now,
    // and adapt (fewer encoder threads), warn or refuse before any encode.
    let (plan_w, plan_h) = render_opts.output_geometry(&project, &edl);
    // Available sources use the same measured view for memory, kind and colour.
    let resources = preflight::render_preflight(&preflight::Plan {
        project: &project,
        edl: &edl,
        width: plan_w,
        height: plan_h,
        video_args: &preset.video_args,
        audio_kbps: u64::from(audio_kbps_budget),
        out: &out,
    });
    if let Some(n) = resources.adapt_threads {
        preset
            .video_args
            .extend(["-threads".to_string(), n.to_string()]);
    }
    // Item 96: a hardware render that fails for a reason software does not
    // share runs again in software (hardware:"auto" is the only hardware mode).
    let hardware_chosen = ["_nvenc", "_qsv", "_amf", "_videotoolbox"]
        .iter()
        .any(|suffix| encoder.ends_with(suffix));
    let software_retry = (hw_mode == "auto" && hardware_chosen)
        .then(|| {
            hw_fallback::software_retry(
                format,
                quality,
                &encoder,
                rate_target,
                bitrate_label.as_deref(),
                resources.adapt_threads,
            )
        })
        .flatten();
    // dry_run (workspace contract v1): return the render plan — output geometry, realized
    // duration, per-track manifest, the checks that will run — WITHOUT encoding,
    // so an agent can verify what will render (and diff against the receipt
    // afterward) before paying for a slow encode. No job, no op, no file write.
    if a.dry_run {
        let (w, h) = render_opts.output_geometry(&project, &edl);
        let tracks: Vec<serde_json::Value> = project
            .tracks
            .iter()
            .map(|t| {
                json!({
                    "id": t.id,
                    "kind": format!("{:?}", t.kind).to_lowercase(),
                    "clips": t.clips.len(),
                })
            })
            .collect();
        // The canonical battery that verify.checks will run after a real render
        // (cut_on_beat is appended only for a music-bed edit; footage_profile is
        // metadata). Names mirror cut_core::check_names.
        use cut_core::check_names as cn;
        let checks = [
            cn::CUT_ON_WORD,
            cn::LUFS,
            cn::CAPTION_PRESENCE,
            cn::BLACK_OR_FROZEN_FRAMES,
            cn::UNIFORM_BORDER,
            cn::SILENCE_AT_EDGES,
            cn::DURATION_MATCHES_EDL,
            "silent_output",
        ];
        // The plan says which render path the export would take when the GPU
        // render path is asked for, and why not.
        let dry_encode = {
            let refusal = cut_media::render::gpu_render_refusal(&project, &edl, &render_opts);
            let ran =
                (cut_media::render::gpu_render_requested() && refusal.is_none()).then_some("gpu");
            let (pipeline, pipeline_reason) = encode_report::pipeline_fields(
                cut_media::render::gpu_render_requested(),
                ran,
                refusal,
            );
            cut_core::EncodeReport {
                color: Some(color.clone()),
                pipeline,
                pipeline_reason,
                ..encode_report(&encoder, hardware_requested, software_fallback.as_ref())
            }
        };
        return Ok(VerbResult::ok(json!({
            "dry_run": true,
            "audio_mix": cut_media::render::audio_mix_status(&project, &edl),
            "render_id": render_id, // the id a real render would claim next
            "at_op": at_op,
            "out_path": out,
            "preset": preset.name,
            "encode": dry_encode,
            "fit": render_opts.fit.as_str(),
            "resolution": render_opts.resolution.as_str(),
            "normalize_loudness": render_opts.loudness_target,
            "output": {
                "width": w, "height": h,
                "fps": project.settings.fps,
                "duration_ms": edl.duration_ms,
            },
            "segment_count": edl.segments.len(),
            "tracks": tracks,
            "checks": checks,
            "resources": resources.json,
            // A real render with this plan would be refused with this error.
            "refused": resources.refusal,
        }))
        .with_warnings(resources.warnings));
    }
    if let Some(refusal) = resources.refusal {
        return Err(refusal);
    }
    let resources_json = resources.json.clone();
    // Item 165: a render whose threads were reduced to fit memory says so
    // when it starts and on its receipt.
    let memory_note = resources.note.clone();
    let reduced_threads = resources.adapt_threads.filter(|_| memory_note.is_some());
    // Capture the already-authorized fence before the async job starts. A
    // one-off Save As UI temporarily selects the file's parent as the session
    // output root and restores the persistent default immediately after this
    // dispatch returns. Rebuilding the fence inside the task would therefore
    // revoke the user's explicit choice before ffmpeg opens the file.
    let output_fence = make_fence(&dir)?;
    let job = state.jobs.create("render");
    let job_id = job.job_id.clone();
    let render_id_out = render_id.clone(); // result copy — task moves the original
    let st = state.clone();
    let jobs = state.jobs.clone();
    jobs.spawn_limited(&job_id, "render", RENDER_MAX_RUNNING, async move {
        let mut render_reservation = render_reservation;
        let jid = job.job_id.clone();
        let start_message = memory_note.clone().unwrap_or_else(|| "rendering".into());
        st.jobs.progress(&jid, 0.01, Some(start_message));
        let (mut memory_note, mut reduced_threads) = (memory_note, reduced_threads);
        let cancellation = crate::jobs::current_job_cancellation();
        // A stop is only ever cooperative here, never a task abort: an abort
        // during the render's blocking step would lose its result while the
        // step still publishes the file, leaving a finished export with no
        // receipt under a "cancelled" record.
        let _cooperative = crate::jobs::hold_cooperative_cancellation();
        // A queued job may start well after its request was admitted. Recheck
        // the pinned source records at the actual child start.
        if let Err(error) =
            source_admission::admit_snapshot_sources(&st, &project, &edl, &dir).await
        {
            st.events.publish(Event::RenderDone {
                job_id: jid.clone(),
                render_id: render_id.clone(),
                ok: false,
                path: None,
            });
            return st.jobs.fail(&jid, error);
        }
        // One render attempt with `preset`; a hardware failure retries once.
        let attempt = |preset: cut_media::render::RenderPreset| {
            // Progress callback bridges the render thread into job events.
            let st2 = st.clone();
            let jid2 = jid.clone();
            let on_progress: cut_media::render::ProgressFn =
                Box::new(move |f| st2.jobs.progress(&jid2, 0.01 + f * 0.84, None));
            let (p2, e2, o2, d2, fence) = (
                project.clone(),
                edl.clone(),
                out.clone(),
                dir.clone(),
                output_fence.clone(),
            );
            let render_cancellation = cancellation.clone();
            run_blocking("render.final", move || {
                // The captured fence is the request-time authorization snapshot;
                // render_final still re-fences the resolved output against it.
                // BAKE nests (compound clips): render each nest's sub-timeline to a
                // content-addressed cache file and add it as a synthetic source asset, so
                // the renderer resolves the nest clips' source (mirrors the matte bake).
                // No-op CLONE when the project has no nest → the (p2, e2) below stay the
                // exact snapshot pair, so a non-nest render is byte-identical.
                let (p2, e2) = crate::nest::flatten_for_media_io(&p2, &e2, &d2)?;
                // Item 155: mattes this computer did not bake are baked again.
                crate::matte::trust::rebake_untrusted(&p2, &e2, &d2)?;
                owned::run_render(render_cancellation, || {
                    cut_media::render::render_final(
                        &p2,
                        &e2,
                        &fence,
                        &o2,
                        &preset,
                        render_opts,
                        Some(on_progress),
                    )
                })
            })
        };
        let mut rendered = attempt(preset).await;
        let mut runtime_fallback = None;
        if let (Err(hw_error), Some(retry)) = (&rendered, software_retry.as_ref()) {
            if let Some(fallback) = cancellation
                .reason()
                .is_none()
                .then(|| hw_fallback::runtime_fallback(retry, hw_error))
                .flatten()
            {
                // Item 132: the software pass gets the same memory and disk
                // check as a first attempt, for the software preset.
                let check = preflight::render_preflight(&preflight::Plan {
                    project: &project,
                    edl: &edl,
                    width: plan_w,
                    height: plan_h,
                    video_args: &retry.preset.video_args,
                    audio_kbps: u64::from(audio_kbps_budget),
                    out: &out,
                });
                match retry_preflight::checked_retry(retry, &fallback, &check) {
                    Ok(software) => {
                        // Told once, on the job, before the slower software pass.
                        let note = retry_preflight::retry_message(&fallback, &check);
                        st.jobs.progress(&jid, 0.01, Some(note));
                        memory_note = check.note.clone();
                        reduced_threads = check.adapt_threads.filter(|_| memory_note.is_some());
                        match source_admission::admit_snapshot_sources(&st, &project, &edl, &dir)
                            .await
                        {
                            Ok(()) => {
                                rendered = attempt(software)
                                    .await
                                    .map_err(|e| hw_fallback::both_failed(e, &fallback));
                                runtime_fallback = Some(fallback);
                            }
                            Err(error) => rendered = Err(error),
                        }
                    }
                    Err(refused) => rendered = Err(refused),
                }
            }
        }
        let output = match rendered {
            Ok(o) => o,
            Err(e) => {
                st.events.publish(Event::RenderDone {
                    job_id: jid.clone(),
                    render_id: render_id.clone(),
                    ok: false,
                    path: None,
                });
                if let Some(reason) = cancellation.reason() {
                    return st.jobs.cancel_from_worker(&jid, reason);
                }
                return st.jobs.fail(&jid, preflight::note_memory(e, &resources_json));
            }
        };
        // Tests hold the job here, with the file published, to land a stop in
        // exactly this window.
        #[cfg(test)]
        tokio::time::sleep(std::time::Duration::from_millis(
            PAUSE_AFTER_PUBLISH_MS.load(std::sync::atomic::Ordering::Relaxed),
        ))
        .await;
        // The encoder that really produced the file, and (when hardware was asked
        // for and software ran) why. It rides on the receipt and the job result.
        // A render that asked for the GPU render path says which path ran and,
        // when it was the standard one, why.
        let (pipeline, pipeline_reason) = encode_report::pipeline_fields(
            cut_media::render::gpu_render_requested(),
            output.pipeline.as_deref(),
            cut_media::render::gpu_render_refusal(&project, &edl, &render_opts),
        );
        let encode = cut_core::EncodeReport {
            color: Some(color),
            memory_note,
            encoder_threads: reduced_threads,
            pipeline,
            pipeline_reason,
            ..match (&runtime_fallback, software_retry.as_ref()) {
                (Some(fallback), Some(retry)) => hw_fallback::fallback_report(retry, fallback),
                _ => encode_report(
                    &encoder_that_ran(&encoder, output.pipeline.as_deref()),
                    hardware_requested,
                    software_fallback.as_ref(),
                ),
            }
        };
        // AUTO-run the check battery (public verb contract render.final): perception over
        // the OUTPUT + source transcripts feed cut_perception::run_all.
        st.jobs.progress(&jid, 0.9, Some("running checks".into()));
        let (o2, rd, rid, h) = (
            output.path.clone(),
            receipts.clone(),
            render_id.clone(),
            output.hash.clone(),
        );
        let dur = output.duration_ms;
        let sidecar_cancellation = cancellation.clone();
        let facts = run_blocking("verify.checks (output perception)", move || {
            owned::output_facts(sidecar_cancellation, o2, rd, rid, h, dur)
        })
        .await;
        // The file is published: the export happened. A stop that arrives from
        // here on cannot undo it, so the record says it completed: checks the
        // stop cut short are reported as not measured, the receipt is written
        // and the job ends done.
        let (facts, checks_degraded) = match facts {
            Ok(facts) => (facts, None),
            Err(error) => (
                cut_perception::RenderFacts {
                    duration_ms: dur,
                    loudness: None,
                    output_report: None,
                    streams: Vec::new(),
                },
                Some(crate::jobs::outcome::for_job_result_error(&jid, error)),
            ),
        };
        // Measure every stream of the output on its own: the container length is
        // the longest stream, so it cannot show a picture that stopped early.
        // A failed measurement leaves `streams` empty and the duration check
        // then reports itself unmeasured instead of passing.
        let mut facts = facts;
        let measured_path = output.path.clone();
        match run_blocking("render.output.streams", move || {
            cut_media::probe::stream_extents(&measured_path)
        })
        .await
        {
            Ok(streams) => facts.streams = streams,
            Err(e) => {
                tracing::warn!(render_id = %render_id, code = %e.code, "could not measure the output streams")
            }
        }
        // Source transcripts (real reads; missing files just skip). These and
        // the EDL still prove structural checks when output perception is not
        // available; output-dependent checks receive missing facts and fail
        // explicitly in the persisted degraded receipt.
        let mut owned: Vec<cut_perception::Transcript> = Vec::new();
        let mut read_budget = std::time::Duration::from_millis(1550);
        for (aid, asset) in project.assets.iter() {
            if asset.transcript.is_some() {
                let p = dir.join(format!("receipts/{aid}.words.json"));
                // Ordinary bounded files only: a planted link or pipe is skipped.
                if let cut_core::store::BoundedCacheRead::Bytes(bytes) =
                    cut_core::store::read_bounded_cache_with_budget(&p, MAX_PROJECT_JSON_BYTES, &mut read_budget)
                {
                    if let Ok(t) = serde_json::from_slice(&bytes) {
                        owned.push(t);
                    }
                }
            }
        }
        // Beat grids for music-bed assets (`cut_on_beat` receipt).
        let base_audio = project
            .tracks
            .iter()
            .find(|t| t.kind == cut_core::TrackKind::Audio && !t.clips.is_empty())
            .map(|t| t.id.clone());
        let music_assets: std::collections::BTreeSet<String> = project
            .tracks
            .iter()
            .filter(|t| t.kind == cut_core::TrackKind::Audio && Some(&t.id) != base_audio.as_ref())
            .flat_map(|t| t.clips.iter())
            .filter_map(|c| match c {
                cut_core::Clip::Media(m) => Some(m.asset.clone()),
                _ => None,
            })
            .collect();
        let mut beats: Vec<(String, cut_perception::BeatGrid)> = Vec::new();
        for aid in &music_assets {
            if let Ok(Some(rep)) = cut_perception::load_report(&receipts, aid) {
                if let Some(grid) = rep.beats {
                    beats.push((aid.clone(), grid));
                }
            }
        }
        let p2 = verification_project.clone();
        let e2 = edl.clone();
        // The loudness target the person set (normalize_loudness): `lufs` is
        // measured against it; without one (and without a profile) it does
        // not apply to a plain export.
        let asked_loudness = render_opts.loudness_target.map(f64::from);
        let source_dir = dir.clone();
        let sound_output = output.path.clone();
        let sound_render_id = render_id.clone();
        let sound_cancellation = cancellation.clone();
        let checks = run_blocking("verify.checks", move || {
            let refs: Vec<&cut_perception::Transcript> = owned.iter().collect();
            // Which checks apply is decided on this engine's own probe of the
            // placed sources, never on probe facts cached in the project.
            let measured = measured_sources::measure_placed_sources_detailed(&source_dir, &p2, &e2);
            let source_errors = measured.errors;
            let measured = measured.sources;
            let mut checks = cut_perception::run_all_for_export(
                &p2,
                &e2,
                &refs,
                &facts,
                &beats,
                profile,
                asked_loudness,
                &measured,
            );
            let sound_error = export_sound::record(
                &mut checks,
                &sound_output,
                &p2,
                &e2,
                sound_cancellation,
                profile,
                &sound_render_id,
            );
            Ok((checks, source_errors, sound_error))
        })
        .await;
        match checks {
            Ok((mut checks, source_errors, sound_error)) => {
                if let Some(error) = checks_degraded.as_ref() {
                    mark_output_checks_unmeasured(&mut checks, error);
                }
                let mut receipt = cut_core::RenderReceipt {
                    render_id: render_id.clone(),
                    ts: OpRecord::now_ts(),
                    output_path: output.path.display().to_string(),
                    output_hash: output.hash.clone(),
                    duration_ms: output.duration_ms,
                    preset: output.preset.clone(),
                    at_op,
                    checks,
                    pass: false,
                    judge: None,
                    fix_actions: vec![], // populated by compute_pass()
                    encode: Some(encode.clone()),
                    outcome: None,
                    export_checks: None,
                };
                receipt.compute_pass();
                // Every check with its state, for the person and the agent. It
                // is information: it changes no verdict and never fails the
                // render; if it cannot be built the receipt is written without.
                {
                    let (lp, le, lr) = (project.clone(), edl.clone(), receipts.clone());
                    let (lop, lid, lchecks, lerrors, lres) = (
                        receipt.at_op.clone(),
                        render_id.clone(),
                        receipt.checks.clone(),
                        source_errors,
                        resources_json.clone(),
                    );
                    match run_blocking("verify.checks.list", move || {
                        Ok::<_, CutError>(super::verify_handlers::export_checks_collect::finished(
                            &lp,
                            &le,
                            &lr,
                            &lop,
                            &lid,
                            &lchecks,
                            &lerrors,
                            &lres,
                        ))
                    })
                    .await
                    {
                        Ok(list) => receipt.export_checks = Some(list),
                        Err(e) => {
                            tracing::warn!(render_id = %render_id, code = %e.code, "could not build the export check list")
                        }
                    }
                }
                let rpath = receipts.join(format!("{render_id}.json"));
                if write_output_atomic(
                    &rpath,
                    serde_json::to_string_pretty(&receipt).unwrap_or_default(),
                ).is_err() {
                    return st.jobs.fail(
                        &jid,
                        CutError::new(
                            error_codes::IO,
                            "failed to persist render receipt",
                            "The render receipt could not be saved.",
                        )
                        .with_suggested_action(
                            "check free disk space and project receipt-directory permissions",
                        ),
                    );
                }
                // This engine wrote this receipt: a re-check may rely on what it
                // decided (which checks applied, the loudness target).
                cut_media::cache_trust::remember(&rpath);
                if let Some(reservation) = render_reservation.as_mut() {
                    reservation.release();
                }
                // the event-ordering contract ordering: render_done THEN receipt_ready.
                st.events.publish(Event::RenderDone {
                    job_id: jid.clone(),
                    render_id: render_id.clone(),
                    ok: true,
                    path: Some(output.path.display().to_string()),
                });
                st.events.publish(Event::ReceiptReady {
                    receipt: Box::new(receipt.clone()),
                });
                let mut result = json!({
                    "resources": resources_json,
                    "render_id": render_id,
                    "path": output.path,
                    "receipt": rpath,
                    "pass": receipt.pass,
                    "audio_mix": cut_media::render::audio_mix_status(&project, &edl),
                    "verified": checks_degraded.is_none() && sound_error.is_none(),
                    "verification_status": if checks_degraded.is_some() || sound_error.is_some() { "unmeasured" } else { "complete" },
                    "encode": encode,
                    "export_checks": receipt.export_checks,
                });
                // The checks' verdict decides how the job ends (check_finish):
                // a written file that is not the timeline is never plain "done".
                let mut otherwise = check_finish::Finish::Plain;
                if let Some(error) = checks_degraded {
                    result["checks_skipped"] = json!(format!(
                        "output-dependent checks {}",
                        unmeasured_reason(&error)
                    ));
                    result["verification_reason"] = json!(unmeasured_reason(&error));
                    // Not measured is not a failed render: the aggregate has no
                    // verdict (null), the receipt rows say `unmeasured`.
                    result["pass"] = Value::Null;
                    result["verification_error"] =
                        crate::jobs::outcome::job_result_error_value(&jid, error.clone());
                    if cut_perception::is_captions_not_installed(&error) {
                        // The analysis tools are an optional install. With nothing
                        // measured failing, the render is finished and fine, so the
                        // job is plainly done (no warning on every render of a
                        // machine that has not set them up); the person sees one
                        // setup card and an agent reads what is missing.
                        result["setup_needed"] = captions_setup_needed(&error);
                    } else {
                        otherwise = check_finish::Finish::Warnings;
                    }
                }
                if let Some(error) = sound_error {
                    otherwise = check_finish::Finish::Warnings;
                    result["pass"] = Value::Null;
                    result["verification_reason"] = json!(format!("The Sound check could not be measured: {}", error.message));
                    result["verification_error"] =
                        crate::jobs::outcome::job_result_error_value(&jid, error.clone());
                    let previous = result["checks_skipped"].as_str().unwrap_or_default();
                    result["checks_skipped"] = json!(if previous.is_empty() {
                        "Sound check was not measured".to_string()
                    } else { format!("{previous}; Sound check was not measured") });
                }
                check_finish::annotate(&mut result, receipt.outcome.as_ref());
                let kind = check_finish::finish_kind(receipt.outcome.as_ref(), otherwise);
                check_finish::finish(&st, &jid, kind, result);
            }
            Err(e) => {
                let e = crate::jobs::outcome::for_job_result_error(&jid, e);
                // The render succeeded, but even the deterministic receipt
                // computation failed. Preserve the usable artifact as unverified;
                // unlike the output-analysis fallback above, there is no trustworthy
                // partial receipt to persist.
                st.events.publish(Event::RenderDone {
                    job_id: jid.clone(),
                    render_id: render_id.clone(),
                    ok: true,
                    path: Some(output.path.display().to_string()),
                });
                let verification_error =
                    crate::jobs::outcome::job_result_error_value(&jid, e.clone());
                let summary = format!("{}: {}", e.code, e.message);
                st.jobs.finish_with_warnings(
                    &jid,
                    json!({
                        "render_id": render_id,
                        "path": output.path,
                        "receipt": null,
                        "encode": encode,
                        "verified": false,
                        "verification_status": "unmeasured",
                        "verification_error": verification_error,
                        "checks_skipped": summary,
                    }),
                );
            }
        }
    });
    // Contract (verbs.json): {job_id, render_id} — the receipt arrives via
    // receipt_ready / verify.checks keyed on render_id.
    Ok(
        VerbResult::ok(json!({"job_id": job_id, "render_id": render_id_out}))
            .with_warnings(resources.warnings),
    )
}

/// clip.candidates{asset?, count?, min_ms?, max_ms?} — rank the windows most
/// likely to work as standalone short-form clips (social repurposing). Pure
/// READ-ONLY analysis over the asset transcript(s); no op, no render. Honest
/// heuristic v1 (scoring:"heuristic" — an editorial prior on hook + retention,
/// NOT a trained virality model); every candidate carries a `reason`. With no
/// `asset`, pools across every asset that has a transcript and re-ranks globally.
pub(super) async fn clip_candidates(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {
        asset: Option<String>,
        count: Option<usize>,
        min_ms: Option<u64>,
        max_ms: Option<u64>,
    }
    let a: Args = parse_args(args)?;
    let opts = cut_perception::CandidateOpts {
        count: a.count.unwrap_or(5).clamp(1, 50),
        min_ms: a.min_ms.unwrap_or(12_000),
        max_ms: a.max_ms.unwrap_or(60_000),
    };
    if opts.max_ms <= opts.min_ms {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "max_ms must be greater than min_ms",
            format!("got min_ms={} max_ms={}", opts.min_ms, opts.max_ms),
        )
        .with_suggested_action("Pass max_ms greater than min_ms to clip.candidates."));
    }
    let fillers: Vec<String> = speech_text::FILLERS.iter().map(|s| s.to_string()).collect();
    // Which assets to scan: the named one, else everything with a transcript.
    let assets: Vec<String> = {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        match a.asset {
            Some(id) => vec![id],
            None => store
                .project
                .assets
                .iter()
                .filter(|(_, asset)| asset.transcript.is_some())
                .map(|(k, _)| k.clone())
                .collect(),
        }
    };
    if assets.is_empty() {
        // No transcript in the project: say why, never an empty ok that reads
        // like "no good clips".
        return Err(super::transcript_load::no_transcript_reason(None));
    }
    let mut all: Vec<cut_perception::ClipCandidate> = Vec::new();
    for id in &assets {
        let (transcribed, _) =
            super::transcript_load::assets_with_transcript(state, std::slice::from_ref(id)).await?;
        if transcribed.is_empty() {
            // A named asset that was never transcribed.
            return Err(super::transcript_load::no_transcript_reason(Some(id)));
        }
        let t = load_transcript(state, id).await?;
        all.extend(cut_perception::clip_candidates(&t, &fillers, opts));
    }
    all.sort_by(|x, y| {
        y.score
            .partial_cmp(&x.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    all.truncate(opts.count);
    let none_found_note = all
        .is_empty()
        .then_some("nothing found: the transcripts hold no window that fits min_ms and max_ms; widen them or transcribe more footage");
    Ok(VerbResult::ok(json!({
        "candidates": all,
        "count": all.len(),
        "note": none_found_note,
        "scoring": "heuristic",
        "scoring_note": "editorial prior (opening-hook strength + pacing/filler retention proxy), \
                         not a trained virality model — read each candidate's `reason` and override freely",
    })))
}

/// SRT/VTT timestamp of `ms` (SRT uses ',' before millis; VTT uses '.').
fn fmt_ts(ms: u64, comma: bool) -> String {
    let (h, m, s, milli) = (
        ms / 3_600_000,
        (ms % 3_600_000) / 60_000,
        (ms % 60_000) / 1000,
        ms % 1000,
    );
    let sep = if comma { ',' } else { '.' };
    format!("{h:02}:{m:02}:{s:02}{sep}{milli:03}")
}

#[cfg(test)]
#[path = "rendering/bundle_caption_tests.rs"]
mod bundle_caption_tests;

/// Build SRT + VTT for the caption cues overlapping the timeline window
/// [t0, t1), each rebased to clip-zero and clamped to the window. Returns
/// (srt, vtt, cue_count). A bundle clip carries ITS OWN captions, windowed —
/// not the full timeline's track.
fn bundle_caption_files(project: &cut_core::Project, t0: u64, t1: u64) -> (String, String, usize) {
    let mut cues: Vec<(u64, u64, String)> = project
        .tracks
        .iter()
        .filter(|tr| tr.kind == cut_core::TrackKind::Caption)
        .flat_map(|tr| tr.clips.iter())
        .filter_map(|c| match c {
            cut_core::Clip::Caption(cc) => {
                let [s, e] = cc.range_ms;
                if e <= t0 || s >= t1 {
                    return None;
                }
                let text = cut_export::caption_text::cue_text(cc.text.trim());
                if text.is_empty() {
                    None
                } else {
                    Some((s.max(t0) - t0, e.min(t1) - t0, text))
                }
            }
            _ => None,
        })
        .collect();
    cues.sort_by_key(|c| c.0);
    let mut srt = String::new();
    let mut vtt = String::from("WEBVTT\n\n");
    for (i, (s, e, text)) in cues.iter().enumerate() {
        srt.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            fmt_ts(*s, true),
            fmt_ts(*e, true),
            text
        ));
        vtt.push_str(&format!(
            "{} --> {}\n{}\n\n",
            fmt_ts(*s, false),
            fmt_ts(*e, false),
            text
        ));
    }
    (srt, vtt, cues.len())
}

pub(super) fn write_bundle_caption_sidecars(
    plat_dir: &Path,
    srt: &str,
    vtt: &str,
    cue_count: usize,
) -> (Option<String>, Option<String>, Option<String>) {
    if cue_count == 0 {
        return (None, None, None);
    }
    let srt_path = plat_dir.join("clip.srt");
    let vtt_path = plat_dir.join("clip.vtt");
    let mut errors = Vec::new();
    let caption_path = match write_output_atomic(&srt_path, srt) {
        Ok(()) => Some(srt_path.display().to_string()),
        Err(_) => {
            errors.push("The clip.srt caption file could not be saved.");
            None
        }
    };
    let vtt_path_out = match write_output_atomic(&vtt_path, vtt) {
        Ok(()) => Some(vtt_path.display().to_string()),
        Err(_) => {
            errors.push("The clip.vtt caption file could not be saved.");
            None
        }
    };
    let error = (!errors.is_empty()).then(|| errors.join("; "));
    (caption_path, vtt_path_out, error)
}

/// A render.bundle clip's receipt: the OUTPUT-fact check subset that is
/// meaningful for a STANDALONE published clip — loudness on target, no baked-in
/// border (the reframe is the riskiest step), no black/frozen frames, clean
/// edges. The EDL-relative checks (cut_on_word, duration_matches_edl) are NOT
/// run here: they verify timeline-edit integrity on the SOURCE render, not a
/// reframed window (render_range trims the composed graph, the EDL stays full,
/// so duration_matches_edl would false-fail every window). Persisted like any
/// receipt; carries fix_actions (e.g. uniform_border → render.final{fit:cover}).
fn compute_bundle_receipt(
    facts: &cut_perception::RenderFacts,
    output: &cut_media::render::RenderOutput,
    render_id: &str,
    at_op: &str,
    loudness_target: i32,
    receipts_dir: &Path,
    encode: cut_core::EncodeReport,
) -> Result<cut_core::RenderReceipt, CutError> {
    let checks = vec![
        cut_perception::checks::lufs(facts, loudness_target as f64, 2.0),
        cut_perception::checks::uniform_border(facts),
        cut_perception::checks::black_or_frozen_frames(facts),
        cut_perception::checks::silence_at_edges(facts, 500),
    ];
    let mut receipt = cut_core::RenderReceipt {
        render_id: render_id.to_string(),
        ts: OpRecord::now_ts(),
        output_path: output.path.display().to_string(),
        output_hash: output.hash.clone(),
        duration_ms: output.duration_ms,
        preset: output.preset.clone(),
        at_op: at_op.to_string(),
        checks,
        pass: false,
        judge: None,
        fix_actions: vec![],
        encode: Some(encode),
        outcome: None,
        export_checks: None,
    };
    receipt.compute_pass();
    let rpath = receipts_dir.join(format!("{render_id}.json"));
    write_output_atomic(
        &rpath,
        serde_json::to_string_pretty(&receipt).unwrap_or_default(),
    )
    .map_err(|_| {
        CutError::new(
            error_codes::IO,
            "failed to persist bundle receipt",
            "The bundle receipt could not be saved.",
        )
        .with_suggested_action(
            "Check write access to the project's receipts folder, then retry the bundle render.",
        )
    })?;
    cut_media::cache_trust::remember(&rpath);
    Ok(receipt)
}

/// The encoder record of a reframe receipt: the crop pass encodes with the
/// default preset's software encoder and never asks for hardware.
fn reframe_encode_record() -> cut_core::EncodeReport {
    encode_report(
        &software_encoder(&cut_media::render::RenderPreset::default().video_args),
        false,
        None,
    )
}

/// render.reframe{aspect, preset?, path?} — SUBJECT-AWARE auto-reframe (perception contract
/// reframe rework). Renders the timeline to a TEMP at project geometry (the
/// "finished edit"), runs the `subject` perception instrument on it (local CV:
/// detect+track+saliency → a normalized subject track), then drives a
/// subject-tracked moving-crop POST-PASS (cut_media::render::reframe_video) to the
/// target aspect. The original render is untouched; the receipt reports honesty
/// metrics (subject-in-frame %, the device it analyzed on, "reframe ≠ lossless").
///
/// This is the HONEST replacement for render.final{aspect, fit:cover} — that is a
/// naive STATIC centre-crop (loses the sides, ignores the subject); this FOLLOWS
/// the subject with a smoothed pan. Returns {reframe_id, job_id} (the background-job contract); the
/// output path + receipt land in the job result.
/// Director-model path: render the finished edit to a temp and
/// build the SPARSE per-scene contact sheet the foundation model reads to direct
/// the whole clip in one pass. Returns a job whose result carries the contact-sheet
/// image path + per-scene candidate subjects (labeled A/B/C left→right). The agent
/// looks at the sheet, then calls render.reframe with a per-scene `direction` brief.
pub(super) async fn render_direct(
    state: &AppState,
    args: Value,
    _actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {
        preset: Option<String>, // class set: talking_head|sports|pets|cars|general
        #[allow(dead_code)]
        rationale: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let preset = a.preset.clone().unwrap_or_else(|| "talking_head".into());

    let (project, edl, dir, _at_op) = snapshot_for_media_io(state, "render.direct.nests").await?;
    if edl.duration_ms == 0 {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "timeline is empty — nothing to direct",
            "the open timeline has no clips with a duration to direct",
        )
        .with_suggested_action(
            "Insert a clip into the timeline, then call reframe.direct again.",
        ));
    }
    let receipts = checked_internal_dir(&dir, Path::new("receipts"))?;
    checked_internal_dir(&dir, Path::new("exports"))?; // the draft temp renders here
    let n = std::fs::read_dir(&receipts)?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("direct_"))
        .count();
    let direct_id = format!("direct_{:03}", n + 1);

    let mut render_preset = cut_media::render::RenderPreset::default();
    cut_media::render::check_command_budget(&project, &edl)?;
    let resources = preflight::export_preflight(
        &project,
        &edl,
        &dir.join(format!("exports/{direct_id}.src.mp4")),
        &mut render_preset,
        &cut_media::render::RenderOptions::default(),
    )?;
    let resources_json = resources.json.clone();
    let render_note = resources.note.clone();
    let job = state.jobs.create("reframe-direct");
    let job_id = job.job_id.clone();
    let direct_id_ret = direct_id.clone();
    let st = state.clone();
    let jobs = state.jobs.clone();
    jobs.spawn_limited(&job_id, "render", RENDER_MAX_RUNNING, async move {
        let jid = job.job_id.clone();
        if let Err(error) = source_admission::admit_snapshot_sources(&st, &project, &edl, &dir).await {
            return st.jobs.fail(&jid, error);
        }
        // 1) Render the finished edit to a TEMP (the director reads the cut, not the
        //    raw clips), then 2) build the contact sheet from it.
        st.jobs.progress(&jid, 0.05, Some(render_note.unwrap_or_else(|| "rendering edit".into())));
        let stage_dir = match cut_media::PrivateStageDir::new() {
            Ok(s) => s,
            Err(e) => return st.jobs.fail(&jid, e),
        };
        let temp = match stage_dir.reserve_named_file(&format!("{direct_id}.src.mp4")) {
            Ok(t) => t,
            Err(e) => return st.jobs.fail(&jid, e),
        };
        let stage_fence = match cut_media::PathFence::new(stage_dir.path()) {
            Ok(f) => f,
            Err(e) => return st.jobs.fail(&jid, e),
        };
        let (p2, e2, t2) = (project.clone(), edl.clone(), temp.clone());
        let (sa, ja) = (st.clone(), jid.clone());
        let prog1: cut_media::render::ProgressFn =
            Box::new(move |f| sa.jobs.progress(&ja, 0.05 + f * 0.5, None));
        let cancellation = crate::jobs::current_job_cancellation();
        let render_cancellation = cancellation.clone();
        let rendered = run_blocking("direct.render", move || {
            owned::run_render(render_cancellation, || {
                cut_media::render::render_final(
                    &p2,
                    &e2,
                    &stage_fence,
                    &t2,
                    &render_preset,
                    cut_media::render::RenderOptions::default(),
                    Some(prog1),
                )
            })
        })
        .await;
        if let Err(e) = rendered {
            drop(stage_dir);
            if let Some(reason) = cancellation.reason() {
                return st.jobs.cancel_from_worker(&jid, reason);
            }
            return st.jobs.fail(&jid, e);
        }

        st.jobs
            .progress(&jid, 0.6, Some("building contact sheet".into()));
        let cs_dir = match checked_internal_dir(&dir, Path::new(&format!("receipts/{direct_id}.contact")))
            .and_then(|path| clear_planted_sheet(&path.join("contact_sheet.jpg")).map(|()| path))
        {
            Ok(path) => path,
            Err(error) => return st.jobs.fail(&jid, error),
        };
        let (t3, csd, pr, r_dir, aid) = (
            temp.clone(),
            cs_dir.clone(),
            preset.clone(),
            receipts.clone(),
            format!("attempts_{direct_id}"),
        );
        let cancellation = crate::jobs::current_job_cancellation();
        let sidecar_cancellation = cancellation.clone();
        let sheet = run_blocking("direct.contact", move || {
            owned::contact_sheet(sidecar_cancellation, t3, csd, pr, r_dir, aid)
        })
        .await;
        drop(stage_dir);
        if let Some(reason) = cancellation.reason() {
            return st.jobs.cancel_from_worker(&jid, reason);
        }
        let sheet = match sheet {
            Ok(s) => s,
            Err(e) => return st.jobs.fail(&jid, e),
        };
        // Copy the sheet into the served frames/ dir so the UI can fetch it over
        // HTTP (receipts/ is not served). The absolute path is still returned for a
        // local agent that reads files directly.
        let sheet_url = sheet
            .get("contact_sheet")
            .and_then(|v| v.as_str())
            .and_then(|src| {
                let frames = checked_internal_dir(&dir, Path::new("frames")).ok()?;
                let name = format!("{direct_id}.contact.jpg");
                copy_internal_file_atomic(Path::new(src), &frames.join(&name)).ok()
                    .map(|_| format!("/frames/{name}"))
            });
        st.jobs.finish(
            &jid,
            json!({
                "direct_id": direct_id,
                "resources": resources_json,
                "contact_sheet": sheet.get("contact_sheet"),
                "contact_sheet_url": sheet_url,
                "scene_count": sheet.get("scene_count"),
                "scenes": sheet.get("scenes"),
                "face_aware": sheet.get("face_aware"),
                "face_backend": sheet.get("face_backend"),
                "preset": preset,
                "note": "read the contact_sheet image, then call render.reframe{aspect, direction:{scene: {cx}|{mode:\"widen\"}}} — cx is each candidate's normalized x from scenes[].candidates",
            }),
        );
    });
    Ok(VerbResult::ok(
        json!({"job_id": job_id, "direct_id": direct_id_ret, "resources": resources.json}),
    )
    .with_warnings(resources.warnings))
}

/// Director-model QC: review a reframed OUTPUT.
/// Builds a per-scene review sheet (frames + composition hints: subject present,
/// face centering, headroom, `needs_review`) for the model to judge "wrong subject /
/// bad framing" and re-issue a corrected `render.reframe{direction}`. The model's
/// vision is the real judge; the hints focus its attention.
pub(super) fn resolve_reframe_output_for_qc(dir: &Path, rid: &str) -> Result<PathBuf, CutError> {
    let suggested =
        "Render a reframed video first with render.reframe, then pass the returned reframe_id.";
    let mut candidates = Vec::new();
    let receipt_path = dir.join(format!("receipts/{rid}.json"));
    // Ordinary bounded files only: a planted link or pipe is skipped.
    if let cut_core::store::BoundedCacheRead::Bytes(text) =
        cut_core::store::read_bounded_cache(&receipt_path, MAX_PROJECT_JSON_BYTES)
    {
        if let Ok(receipt) = serde_json::from_slice::<Value>(&text) {
            if let Some(path) = receipt.get("output_path").and_then(|v| v.as_str()) {
                if !path.trim().is_empty() {
                    candidates.push(PathBuf::from(path));
                }
            }
        }
    }
    candidates.push(dir.join(format!("exports/{rid}.mp4")));

    let fence = make_fence(dir)?;
    for candidate in candidates {
        if let Some(path) = fence
            .fence_output_path(&candidate)
            .ok()
            .filter(|path| path.is_file())
        {
            return Ok(path);
        }
    }

    Err(CutError::new(
        error_codes::INVALID_ARGS,
        "No reframed video was found for quality checks",
        "No regular reframed video could be found in an authorized output folder.",
    )
    .with_suggested_action(suggested))
}

/// The one rule for a reframe id: trimmed, not empty, no path characters.
/// `render.qc` applies it to its argument and the on-request check ledger
/// applies it to a stored id, so a received file cannot carry a path.
pub(super) fn checked_reframe_id(raw: &str) -> Option<String> {
    let rid = raw.trim();
    if rid.is_empty() || rid.contains('/') || rid.contains('\\') || rid.contains("..") {
        None
    } else {
        Some(rid.to_string())
    }
}

pub(super) async fn render_qc(
    state: &AppState,
    args: Value,
    _actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {
        reframe_id: String, // the reframe output to review (receipt output_path or legacy default)
        preset: Option<String>, // candidate class set (same as render.reframe)
        #[allow(dead_code)]
        rationale: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let Some(rid) = checked_reframe_id(&a.reframe_id) else {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "render.qc needs a valid reframe_id",
            "reframe_id is empty or contains path characters",
        )
        .with_suggested_action(
            "Pass the reframe_id returned by render.reframe, such as reframe_001, to render.qc.",
        ));
    };
    let preset = a.preset.clone().unwrap_or_else(|| "talking_head".into());
    let (_project, _edl, dir, at_op) = snapshot(state).await?;
    let output = resolve_reframe_output_for_qc(&dir, &rid)?;
    let receipts = checked_internal_dir(&dir, Path::new("receipts"))?;
    let rid_ret = rid.clone();
    let job = state.jobs.create("reframe-qc");
    let job_id = job.job_id.clone();
    let st = state.clone();
    let jobs = state.jobs.clone();
    jobs.spawn_limited(&job_id, "analysis", ANALYSIS_MAX_RUNNING, async move {
        let jid = job.job_id.clone();
        st.jobs.progress(&jid, 0.1, Some("reviewing output".into()));
        let qc_dir = match checked_internal_dir(&dir, Path::new(&format!("receipts/{rid}.qc")))
            .and_then(|path| clear_planted_sheet(&path.join("qc_sheet.jpg")).map(|()| path))
        {
            Ok(path) => path,
            Err(error) => return st.jobs.fail(&jid, error),
        };
        let aid = format!("attempts_qc_{rid}");
        let (o2, q2, p2, r_dir, a2) = (
            output.clone(),
            qc_dir.clone(),
            preset.clone(),
            receipts.clone(),
            aid.clone(),
        );
        let cancellation = crate::jobs::current_job_cancellation();
        let sidecar_cancellation = cancellation.clone();
        let sheet = run_blocking("reframe.qc", move || {
            owned::qc_sheet(sidecar_cancellation, o2, q2, p2, r_dir, a2)
        })
        .await;
        if let Some(reason) = cancellation.reason() {
            return st.jobs.cancel_from_worker(&jid, reason);
        }
        let sheet = match sheet {
            Ok(s) => s,
            Err(e) => {
                super::verify_handlers::on_request_cache::record_reframe_qc(
                    &dir,
                    super::verify_handlers::on_request_cache::ReframeQcCache {
                        ts: OpRecord::now_ts(),
                        at_op: at_op.clone(),
                        reframe_id: rid.clone(),
                        review_count: 0,
                        scene_count: 0,
                        error: Some(e.clone()),
                    },
                );
                return st.jobs.fail(&jid, e);
            }
        };
        super::verify_handlers::on_request_cache::record_reframe_qc(
            &dir,
            super::verify_handlers::on_request_cache::ReframeQcCache {
                ts: OpRecord::now_ts(),
                at_op: at_op.clone(),
                reframe_id: rid.clone(),
                review_count: sheet
                    .get("review_count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize,
                scene_count: sheet
                    .get("scene_count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize,
                error: None,
            },
        );
        let attempt = cut_perception::analysis_attempts::load_attempts(&receipts, &aid, "")
            .ok()
            .and_then(|v| v.into_iter().last());
        // Serve the QC sheet via frames/ for the UI (receipts/ is not served).
        let sheet_url = sheet
            .get("qc_sheet")
            .and_then(|v| v.as_str())
            .and_then(|src| {
                let frames = checked_internal_dir(&dir, Path::new("frames")).ok()?;
                let name = format!("{rid}.qc.jpg");
                copy_internal_file_atomic(Path::new(src), &frames.join(&name)).ok()
                    .map(|_| format!("/frames/{name}"))
            });
        st.jobs.finish(
            &jid,
            json!({
                "reframe_id": rid,
                "qc_sheet": sheet.get("qc_sheet"),
                "qc_sheet_url": sheet_url,
                "scene_count": sheet.get("scene_count"),
                "review_count": sheet.get("review_count"),
                "scenes": sheet.get("scenes"),
                "face_aware": sheet.get("face_aware"),
                "face_backend": sheet.get("face_backend"),
            "note": "read the qc_sheet image; for any needs_review scene re-issue render.reframe{aspect, direction:{\"<scene>\":{\"cx\":<a better candidate from render.direct>}|{\"mode\":\"widen\"}}}",
            "analysis_attempt": attempt,
        }),
        );
    });
    Ok(VerbResult::ok(
        json!({"job_id": job_id, "reframe_id": rid_ret}),
    ))
}

pub(super) async fn render_reframe(
    state: &AppState,
    args: Value,
    _actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {
        aspect: String,         // target ratio: "9:16" | "1:1" | "4:5" | "16:9" …
        preset: Option<String>, // reframe preset: talking_head|sports|pets|cars|general
        path: Option<String>,   // optional explicit output path (fenced)
        // Director brief: per-scene framing decision from the
        // foundation model — {scene_idx: {"cx": 0..1} | {"mode": "widen"}}. From
        // reframe.direct's contact sheet. Omit for pure CV ranker framing.
        #[allow(dead_code)]
        direction: Option<Value>,
    }
    let a: Args = parse_args(args)?;
    if a.aspect.trim().is_empty() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "reframe needs a target aspect",
            "the aspect argument is missing or empty",
        )
        .with_suggested_action("Pass aspect:\"9:16\" (vertical), aspect:\"1:1\" (square), or aspect:\"4:5\" (portrait) to render.reframe."));
    }
    // Output dims (even, base 1080) — also the crop ratio (base_crop reads w/h).
    let (ow, oh) = dims_from_aspect(&a.aspect)?;
    let reframe_preset = a.preset.clone().unwrap_or_else(|| "talking_head".into());
    let params = cut_media::reframe::ReframeParams::for_preset(&reframe_preset);

    let (project, edl, dir, at_op) = snapshot_for_media_io(state, "render.reframe.nests").await?;
    if edl.duration_ms == 0 {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "timeline is empty — nothing to reframe",
            "the open timeline has no clips with a duration to reframe",
        )
        .with_suggested_action(
            "Insert a clip into the timeline, then call render.reframe again.",
        ));
    }
    let receipts = checked_internal_dir(&dir, Path::new("receipts"))?;
    let n = std::fs::read_dir(&receipts)?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("reframe_"))
        .count();
    let render_id = format!("reframe_{:03}", n + 1);
    let out = fence_output_path(
        &dir,
        a.path.as_deref(),
        &format!("exports/{render_id}.mp4"),
        OutputPathPolicy::MP4,
    )?;

    let mut render_preset = cut_media::render::RenderPreset::default();
    cut_media::render::check_command_budget(&project, &edl)?;
    let mut resources = preflight::export_preflight(
        &project,
        &edl,
        &out,
        &mut render_preset,
        &cut_media::render::RenderOptions::default(),
    )?;
    let mut crop_preset = cut_media::render::RenderPreset::default();
    let crop = preflight::post_pass_preflight(
        &project,
        edl.duration_ms,
        &out,
        &mut crop_preset,
        ow,
        oh,
        None,
    )?;
    let crop_note = crop.note.clone();
    resources.json["post_pass"] = crop.json;
    resources.warnings.extend(crop.warnings);
    let resources_json = resources.json.clone();
    let render_note = resources.note.clone();
    let job = state.jobs.create("reframe");
    let job_id = job.job_id.clone();
    let render_id_ret = render_id.clone(); // result copy — the task moves the original
    let st = state.clone();
    let aspect = a.aspect.clone();
    let direction = a.direction.clone(); // director brief (moved into the task)
    let jobs = state.jobs.clone();
    jobs.spawn_limited(&job_id, "render", RENDER_MAX_RUNNING, async move {
        let jid = job.job_id.clone();
        if let Err(error) = source_admission::admit_snapshot_sources(&st, &project, &edl, &dir).await {
            return st.jobs.fail(&jid, error);
        }
        // 1) Render the finished edit to a TEMP at project geometry (no crop).
        st.jobs.progress(&jid, 0.01, Some(render_note.unwrap_or_else(|| "rendering edit".into())));
        let stage_dir = match cut_media::PrivateStageDir::new() {
            Ok(s) => s,
            Err(e) => return st.jobs.fail(&jid, e),
        };
        let temp = match stage_dir.reserve_named_file(&format!("{render_id}.src.mp4")) {
            Ok(t) => t,
            Err(e) => return st.jobs.fail(&jid, e),
        };
        let stage_fence = match cut_media::PathFence::new(stage_dir.path()) {
            Ok(f) => f,
            Err(e) => return st.jobs.fail(&jid, e),
        };
        let (p2, e2, t2) = (project.clone(), edl.clone(), temp.clone());
        let (sa, ja) = (st.clone(), jid.clone());
        let prog1: cut_media::render::ProgressFn =
            Box::new(move |f| sa.jobs.progress(&ja, 0.01 + f * 0.44, None));
        let cancellation = crate::jobs::current_job_cancellation();
        let render_cancellation = cancellation.clone();
        let rendered = run_blocking("reframe.render", move || {
            owned::run_render(render_cancellation, || {
                cut_media::render::render_final(
                    &p2,
                    &e2,
                    &stage_fence,
                    &t2,
                    &render_preset,
                    cut_media::render::RenderOptions::default(),
                    Some(prog1),
                )
            })
        })
        .await;
        let rendered = match rendered {
            Ok(o) => o,
            Err(e) => {
                drop(stage_dir);
                if let Some(reason) = cancellation.reason() {
                    return st.jobs.cancel_from_worker(&jid, reason);
                }
                return st.jobs.fail(&jid, e);
            }
        };

        // 2) Subject instrument on the rendered edit → SubjectTrack. `run_subject`
        // passes the reframe preset (class selection — fixes it never reaching the
        // instrument) + the optional director brief (per-scene framing override).
        st.jobs
            .progress(&jid, 0.5, Some("analyzing subject".into()));
        let subject_attempt_id = format!("attempts_{render_id}_subject");
        let (t3, h) = (temp.clone(), rendered.hash.clone());
        let (preset_c, dir_c, r_dir, aid) = (
            reframe_preset.clone(),
            direction.clone(),
            receipts.clone(),
            subject_attempt_id.clone(),
        );
        let sidecar_cancellation = cancellation.clone();
        let track = run_blocking("reframe.subject", move || {
            owned::subject_track(sidecar_cancellation, t3, h, preset_c, dir_c, r_dir, aid)
        })
        .await;
        if let Some(reason) = cancellation.reason() {
            drop(stage_dir);
            return st.jobs.cancel_from_worker(&jid, reason);
        }
        let track = match track {
            Ok(t) => t,
            Err(e) => {
                drop(stage_dir);
                return st.jobs.fail(&jid, e);
            }
        };

        // 3) Map SubjectTrack → FrameObs, then the moving-crop post-pass.
        st.jobs.progress(&jid, 0.6, Some(crop_note.unwrap_or_else(|| "reframing".into())));
        let frames: Vec<cut_media::reframe::FrameObs> = track
            .frames
            .iter()
            .map(|sf| cut_media::reframe::FrameObs {
                focus: match (sf.fx1, sf.fy1, sf.fx2, sf.fy2) {
                    (Some(x1), Some(y1), Some(x2), Some(y2)) => {
                        Some([x1 as f64, y1 as f64, x2 as f64, y2 as f64])
                    }
                    _ => None,
                },
                conf: sf.conf as f64,
                scene: sf.scene,
            })
            .collect();
        let scene_starts = track.scenes.clone();
        let total = frames.len().max(1);
        let n_subj = frames.iter().filter(|f| f.focus.is_some()).count();
        let in_frame_pct = (1000.0 * n_subj as f64 / total as f64).round() / 10.0;
        let device = track.device.clone();
        let subject_fps = track.fps;
        let subject_fps_source = track.fps_source.clone();
        let subject_fps_warning = track.fps_warning.clone();
        let speaker_aware = track.speaker_aware; // audio-gated active-speaker applied?
        let face_aware = track.face_aware; // face/eye-line framing available?
        let face_backend = track.face_backend.clone();
        let directed_scenes = track.directed_scenes.clone(); // director-decided scenes
        let (t4, o4) = (temp.clone(), out.clone());
        let (sb, jb) = (st.clone(), jid.clone());
        let prog2: cut_media::render::ProgressFn =
            Box::new(move |f| sb.jobs.progress(&jb, 0.6 + f * 0.35, None));
        let crop_cancellation = cancellation.clone();
        let reframed = run_blocking("reframe.crop", move || {
            owned::run_render(crop_cancellation, || {
                cut_media::render::reframe_video(
                    &t4,
                    &o4,
                    &frames,
                    ow,
                    oh,
                    ow,
                    oh,
                    &params,
                    &scene_starts,
                    &crop_preset,
                    Some(prog2),
                )
            })
        })
        .await;
        drop(stage_dir);
        let reframed = match reframed {
            Ok(o) => o,
            Err(e) => {
                if let Some(reason) = cancellation.reason() {
                    return st.jobs.cancel_from_worker(&jid, reason);
                }
                return st.jobs.fail(&jid, e);
            }
        };

        // 4) Honest receipt : subject-in-frame %, device, "reframe ≠ lossless".
        let mut receipt = json!({
            "reframe_id": render_id,
            "resources": resources_json,
            "ts": OpRecord::now_ts(),
            "output_path": reframed.path.display().to_string(),
            "output_hash": reframed.hash,
            "duration_ms": reframed.duration_ms,
            "aspect": aspect,
            "preset": reframe_preset,
            "subject_in_frame_pct": in_frame_pct,
            "analyzed_on": device,
            "subject_fps": subject_fps,
            "subject_fps_source": subject_fps_source,
            "active_speaker": speaker_aware,
            "face_aware": face_aware,
            "face_backend": face_backend.clone(),
            "directed_scenes": directed_scenes,
            "framed_by": if directed_scenes.is_empty() { "ranker" } else { "director+ranker" },
            "at_op": at_op,
            // The crop pass always encodes in software and never asks for hardware.
            "encode": reframe_encode_record(),
            "honest_note": "reframe is a LOSSY subject-tracked crop, not a lossless conversion — content outside the moving crop window is discarded. v1 = constant-zoom smoothed pan; composed titles/graphics outside the crop are not yet repositioned.",
            "framing_note": match (face_aware, speaker_aware) {
                (true, true) => "framing follows the face eye-line and prefers the active speaker (audio-gated mouth motion) in multi-person dialogue",
                (true, false) => "framing follows the face eye-line / salient subject (no audio ⇒ active-speaker cue unavailable)",
                (false, true) => "framing follows body/saliency centers and prefers the active speaker when mouth motion is measurable (face detector unavailable)",
                (false, false) => "framing follows body/saliency centers (face detector unavailable; no audio ⇒ active-speaker cue unavailable)",
            },
        });
        if let Some(warning) = subject_fps_warning {
            receipt["subject_fps_warning"] = json!(warning);
        }
        if let Ok(attempts) = cut_perception::analysis_attempts::load_attempts(
            &receipts,
            &subject_attempt_id,
            &rendered.hash,
        ) {
            if let Some(attempt) = attempts.into_iter().last() {
                receipt["analysis_attempt"] = json!(attempt);
            }
        }
        let rpath = receipts.join(format!("{render_id}.json"));
        let receipt_text = match serde_json::to_string_pretty(&receipt) {
            Ok(text) => text,
            Err(_) => {
                return st.jobs.fail(
                    &jid,
                    CutError::new(
                        error_codes::IO,
                        "failed to serialize reframe receipt",
                        "The reframe receipt could not be prepared.",
                    ).with_suggested_action("Check the render.reframe job status, then run render.reframe again if no output was saved."),
                )
            }
        };
        if write_output_atomic(&rpath, receipt_text).is_err() {
            return st.jobs.fail(
                &jid,
                CutError::new(
                    error_codes::IO,
                    "failed to persist reframe receipt",
                    "The reframe receipt could not be saved.",
                ).with_suggested_action("Restore write access to the project's receipts folder, then run render.reframe again."),
            );
        }
        st.events.publish(Event::RenderDone {
            job_id: jid.clone(),
            render_id: render_id.clone(),
            ok: true,
            path: Some(reframed.path.display().to_string()),
        });
        st.jobs.finish(
            &jid,
            json!({
                "reframe_id": render_id,
                "resources": resources_json,
                "path": reframed.path,
                "receipt": rpath,
                "subject_in_frame_pct": in_frame_pct,
                "active_speaker": speaker_aware,
                "face_aware": face_aware,
                "face_backend": face_backend,
            }),
        );
    });

    Ok(VerbResult::ok(
        json!({"reframe_id": render_id_ret, "job_id": job_id, "aspect": a.aspect, "resources": resources.json}),
    ).with_warnings(resources.warnings))
}

/// render.bundle{range_ms?|candidate?, platforms?, preset?, normalize_loudness?,
/// brand_ref?} — the social repurposing capstone: render ONE timeline window
/// into a publish-ready pack per platform (reframe via render_range with the
/// aspect geometry + fit:cover), each with windowed captions (srt+vtt), a
/// thumbnail, and a receipt. the background-job contract: returns {job_id, bundle_id}; the pack
/// payload lands in the job result. Default platforms 9:16 + 1:1 + 16:9; default
/// loudness -14 LUFS (social). `candidate:{at_ms,dur_ms}` is treated as a
/// timeline window (the Clips panel maps source→timeline before calling).
pub(super) async fn render_bundle(
    state: &AppState,
    args: Value,
    _actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct CandRange {
        at_ms: u64,
        dur_ms: u64,
    }
    #[derive(serde::Deserialize, Default)]
    struct Args {
        range_ms: Option<[u64; 2]>,
        candidate: Option<CandRange>,
        platforms: Option<Vec<String>>,
        preset: Option<String>,
        normalize_loudness: Option<i32>,
        brand_ref: Option<cut_core::BrandKit>,
    }
    let a: Args = parse_args(args)?;
    let (project, edl, dir, at_op) = snapshot_for_media_io(state, "render.bundle.nests").await?;
    let total = edl.duration_ms;
    if total == 0 {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "timeline is empty — nothing to bundle",
            "the timeline has no clips to include in a bundle",
        ).with_suggested_action("Import a media file with media.import, place it with edit.insert, then call render.bundle again."));
    }
    // Resolve the window (timeline coords): explicit range, candidate, or whole.
    let mut range = match (a.range_ms, a.candidate.as_ref()) {
        (Some(r), _) => r,
        (None, Some(c)) => [c.at_ms, c.at_ms.saturating_add(c.dur_ms)],
        (None, None) => [0, total],
    };
    range[1] = range[1].min(total);
    if range[1] <= range[0] {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "range is empty after clamping to the timeline",
            format!("got [{}, {}) within {} ms", range[0], range[1], total),
        )
        .with_suggested_action(
            "Pass a range_ms that overlaps the current timeline to render.bundle.",
        ));
    }
    // Platforms → validated geometry (fail fast on a bad aspect, before the job).
    let platforms = a
        .platforms
        .clone()
        .unwrap_or_else(|| vec!["9:16".to_string(), "1:1".to_string(), "16:9".to_string()]);
    let dims: Vec<(String, (u32, u32))> = platforms
        .iter()
        .map(|p| dims_from_aspect(p).map(|d| (p.clone(), d)))
        .collect::<Result<_, _>>()?;
    let preset = match a.preset.as_deref() {
        None => cut_media::render::RenderPreset::default(),
        Some(name) => cut_media::render::RenderPreset::named(name).ok_or_else(|| {
            CutError::new(
                error_codes::INVALID_ARGS,
                format!("unknown preset '{name}'"),
                format!("presets: {}", cut_media::render::PRESET_NAMES.join("|")),
            ).with_suggested_action("Pass one of the listed preset names to render.bundle, or omit preset for standard.")
        })?,
    };
    let loud = a.normalize_loudness.unwrap_or(-14); // social default
    let bundle_id = format!("bundle_{}_{}", range[0], range[1]);
    let (brand, brand_source) = if let Some(explicit) = a.brand_ref {
        (
            Some(super::brand::normalize_brand(explicit, "explicit")?),
            Some("explicit"),
        )
    } else if let Some(stored) = project.brand.clone() {
        (
            Some(super::brand::normalize_brand(stored, "stored")?),
            Some("stored"),
        )
    } else {
        (None, None)
    };

    // Check every delivery before starting the first; stages run sequentially.
    cut_media::render::check_command_budget(&project, &edl)?;
    let mut delivery_presets = Vec::new();
    let mut resources = Vec::new();
    let mut memory_warnings = Vec::new();
    for (_, (width, height)) in &dims {
        let opts = cut_media::render::RenderOptions {
            fit: cut_media::render::Fit::Cover,
            resolution: cut_media::render::Resolution::Explicit {
                width: *width,
                height: *height,
            },
            loudness_target: Some(loud),
            color: cut_media::render::RenderColorMode::Sdr,
        };
        let mut delivery = preset.clone();
        let check = preflight::export_preflight(&project, &edl, &dir, &mut delivery, &opts)?;
        resources.push(check.json);
        memory_warnings.extend(check.warnings);
        delivery_presets.push(delivery);
    }
    let initial_resources = resources.clone();
    let job = state.jobs.create("bundle");
    let job_id = job.job_id.clone();
    let bundle_id_out = bundle_id.clone();
    let st = state.clone();
    let jobs = state.jobs.clone();
    jobs.spawn_limited(&job_id, "render", RENDER_MAX_RUNNING, async move {
        let jid = job.job_id.clone();
        let receipts = match checked_internal_dir(&dir, Path::new("receipts")) {
            Ok(receipts) => receipts,
            Err(error) => return st.jobs.fail(&jid, error),
        };
        let n = dims.len().max(1);
        let mut platforms_out: Vec<Value> = Vec::new();
        let mut receipt_ids: Vec<String> = Vec::new();
        for (i, (aspect, (w, h))) in dims.iter().enumerate() {
            if let Err(error) =
                source_admission::admit_snapshot_sources(&st, &project, &edl, &dir).await
            {
                return st.jobs.fail(&jid, error);
            }
            let frac0 = i as f32 / n as f32;
            st.jobs.progress(
                &jid,
                0.02 + frac0 * 0.9,
                Some(
                    resources[i]["memory"]["note"]
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("rendering {aspect}")),
                ),
            );
            let safe = aspect.replace(':', "x");
            let rel = format!("exports/{bundle_id}/{safe}/clip.mp4");
            // A publish package is ONE directory whose members reference each
            // other by layout: <project>/exports/<bundle_id>/<aspect>/{clip.mp4,
            // captions.srt/.vtt, thumb.jpg} plus the manifest one level up. The
            // manifest path below is hard-coded into the project tree, so the
            // clips must stay there too — fence_output_path would divert them to a
            // configured session output dir and, because that branch keeps only
            // the FILE NAME, flatten every aspect onto one name in one folder.
            // Symptom when that happens: with a session output
            // dir in force the clips left the project, <project>/exports/
            // <bundle_id>/ was therefore never created, and the manifest write
            // failed the whole job with "could not create temp output …
            // /exports/bundle_0_1500/.manifest.json.<pid>.<n>.tmp: No such file or
            // directory". fence_project_output_path is the helper for this exact
            // requirement (review packages already use it) and behaves identically
            // when no session output dir is set.
            let out_path = match fence_project_output_path(&dir, None, &rel, OutputPathPolicy::MP4)
            {
                Ok(p) => p,
                Err(e) => return st.jobs.fail(&jid, e),
            };
            let opts = cut_media::render::RenderOptions {
                fit: cut_media::render::Fit::Cover,
                resolution: cut_media::render::Resolution::Explicit {
                    width: *w,
                    height: *h,
                },
                loudness_target: Some(loud),
                color: cut_media::render::RenderColorMode::Sdr,
            };
            let (p2, e2, o2, d2, rng, pr) = (
                project.clone(),
                edl.clone(),
                out_path.clone(),
                dir.clone(),
                range,
                delivery_presets[i].clone(),
            );
            let bundle_preset = delivery_presets[i].clone();
            let cancellation = crate::jobs::current_job_cancellation();
            let render_cancellation = cancellation.clone();
            let rendered = run_blocking("render.bundle", move || {
                let fence = make_fence(&d2)?;
                owned::run_render(render_cancellation, || {
                    cut_media::render::render_range(&p2, &e2, &fence, &o2, &pr, rng, opts, None)
                })
            })
            .await;
            let output = match rendered {
                Ok(o) => o,
                Err(e) => {
                    if let Some(reason) = cancellation.reason() {
                        return st.jobs.cancel_from_worker(&jid, reason);
                    }
                    return st.jobs.fail(&jid, e);
                }
            };
            // Output-fact receipt for this platform clip.
            let render_id = format!("{bundle_id}_{safe}");
            let (o2, rd, rid, hh) = (
                output.path.clone(),
                receipts.clone(),
                render_id.clone(),
                output.hash.clone(),
            );
            let dur = output.duration_ms;
            let sidecar_cancellation = cancellation.clone();
            let facts = run_blocking("render.bundle (perception)", move || {
                owned::output_facts(sidecar_cancellation, o2, rd, rid, hh, dur)
            })
            .await;
            if let Some(reason) = cancellation.reason() {
                return st.jobs.cancel_from_worker(&jid, reason);
            }
            let (receipt_id, pass, receipt_persist_failed): (
                Option<String>,
                Option<bool>,
                Option<String>,
            ) = match facts {
                Ok(f) => {
                    // render.bundle never asks for hardware: it always encodes
                    // with the preset's software encoder, and the receipt says so.
                    let encode =
                        encode_report(&software_encoder(&bundle_preset.video_args), false, None);
                    match compute_bundle_receipt(
                        &f, &output, &render_id, &at_op, loud, &receipts, encode,
                    ) {
                        Ok(r) => {
                            receipt_ids.push(render_id.clone());
                            (Some(render_id.clone()), Some(r.pass), None)
                        }
                        Err(e) => {
                            let e = crate::jobs::outcome::for_job_result_error(&jid, e);
                            (None, None, Some(e.cause))
                        }
                    }
                }
                // Render is fine; perception sidecar absent → unverified clip.
                Err(_) => (None, None, None),
            };
            // Windowed captions (srt + vtt) for this clip.
            let (srt, vtt, cue_count) = bundle_caption_files(&project, range[0], range[1]);
            let plat_dir = out_path
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| dir.clone());
            let (caption_path, vtt_path, caption_write_failed) =
                write_bundle_caption_sidecars(&plat_dir, &srt, &vtt, cue_count);
            let (caption_hash, caption_hash_error) =
                optional_artifact_hash(caption_path.as_deref());
            let (vtt_hash, vtt_hash_error) = optional_artifact_hash(vtt_path.as_deref());
            // Thumbnail at the clip midpoint, extracted from the rendered mp4.
            let thumb_path = plat_dir.join("thumb.jpg");
            let thumb_ok =
                bundle_package::write_thumbnail(&output.path, &thumb_path, output.duration_ms)
                    .is_ok();
            let thumb = thumb_ok.then(|| thumb_path.display().to_string());
            let (thumb_hash, thumb_hash_error) = optional_artifact_hash(thumb.as_deref());
            let artifact_hash_failed = [caption_hash_error, vtt_hash_error, thumb_hash_error]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            let artifact_hash_failed =
                (!artifact_hash_failed.is_empty()).then(|| artifact_hash_failed.join("; "));
            platforms_out.push(json!({
                "aspect": aspect,
                "width": w, "height": h,
                "path": output.path.display().to_string(),
                "hash": output.hash,
                "caption_path": caption_path,
                "caption_hash": caption_hash,
                "vtt_path": vtt_path,
                "vtt_hash": vtt_hash,
                "caption_count": cue_count,
                "caption_write_failed": caption_write_failed,
                "thumb": thumb,
                "thumb_hash": thumb_hash,
                "artifact_hash_failed": artifact_hash_failed,
                "receipt_id": receipt_id,
                "pass": pass,
                "receipt_persist_failed": receipt_persist_failed,
                "duration_ms": output.duration_ms,
            }));
        }
        // Optional brand conformance (client-deliverable path).
        let brand_result = brand
            .as_ref()
            .zip(brand_source)
            .map(|(spec, source)| super::brand::check_bundle_brand(&project, spec, &dims, source));
        let assessment = assess_publish_package(&platforms_out, brand_result.as_ref());
        let manifest = publish_package_manifest(
            &bundle_id,
            range,
            &at_op,
            &platforms_out,
            brand_result.as_ref(),
            &assessment,
        );
        let manifest_path = dir.join("exports").join(&bundle_id).join("manifest.json");
        let manifest_bytes = match serde_json::to_vec_pretty(&manifest) {
            Ok(bytes) => bytes,
            Err(_) => {
                return st.jobs.fail(
                    &jid,
                    CutError::new(
                        error_codes::IO,
                        "could not serialize publish-package manifest",
                        "The package manifest could not be prepared.",
                    ).with_suggested_action("Check the render.bundle job status, then retry render.bundle if no package was saved."),
                )
            }
        };
        if let Err(error) = write_output_atomic(&manifest_path, manifest_bytes) {
            return st.jobs.fail(&jid, error);
        }
        let manifest_hash = match cut_core::hash_file(&manifest_path) {
            Ok(hash) => hash,
            Err(error) => return st.jobs.fail(&jid, error),
        };
        let warnings = assessment
            .issues
            .iter()
            .map(|issue| match issue.aspect.as_deref() {
                Some(aspect) => format!("{aspect}: {}", issue.detail),
                None => issue.detail.clone(),
            })
            .collect::<Vec<_>>();
        let result = json!({
            "bundle_id": bundle_id,
            "resources": resources,
            "range_ms": range,
            "platforms": platforms_out,
            "receipt_ids": receipt_ids,
            "status": assessment.status,
            "pass": assessment.pass,
            "issues": assessment.issues,
            "warnings": warnings,
            "brand": brand_result,
            "manifest_path": manifest_path.display().to_string(),
            "manifest_hash": manifest_hash,
        });
        if assessment.pass {
            st.jobs.finish(&jid, result);
        } else {
            st.jobs.finish_with_warnings(&jid, result);
        }
    });
    Ok(VerbResult::ok(
        json!({"job_id": job_id, "bundle_id": bundle_id_out, "resources": initial_resources}),
    )
    .with_warnings(memory_warnings))
}

/// render.queue{jobs:[{output?|path?, …render.final args}], rationale?} — BATCH
/// DELIVERY: a batch render queue. Fan the
/// ONE current timeline out into N renders, each with its own delivery settings
/// (output, format, preset, bitrate, geometry, loudness, …), every one running
/// through the SAME render.final path (job + segmented OOM-bounded encode + the
/// auto verify.checks → RenderReceipt).
///
/// PURE DELIVERY ORCHESTRATOR (the autopilot.run / recipe.run mould): it records
/// NO op of its own and makes NO timeline mutation — it only dispatches
/// render.final per entry and reuses the existing job infrastructure. NO
/// checkpoint (render.final writes only artifacts; there is nothing to revert).
///
/// SEQUENTIAL, not concurrent — a deliberate, documented choice. Render is
/// memory-heavy and render.final already bounds peak RSS WITHIN one render
/// (adaptive segmentation + a Linux cgroup soft-limit). Running N renders AT ONCE
/// would multiply peak memory by N and defeat that governance (and thrash the
/// encoder/GPU). So the queue starts the next render only after the prior one
/// reaches a terminal state — the safe, predictable batch behavior a deliver
/// page has. Entries are INDEPENDENT deliveries: a failed one is recorded and the
/// queue CONTINUES (a render queue marks that job failed and moves on), never
/// aborting the whole batch.
///
/// `output` is accepted as the deliver-page alias for render.final's `path`.
/// Each entry is otherwise a render.final arg subset, VALIDATED UP FRONT by a
/// render.final dry_run per entry — a bad entry (unknown arg, bad
/// profile/format/geometry) fails the WHOLE queue HERE, before a single encode
/// starts, naming the offending index. The dry_run resolves an explicitly
/// selected output. Default names depend on receipt IDs reserved when each
/// child actually starts, so the synchronous return leaves them null.
///
/// Returns {queue_id, count, jobs:[{idx, output}]} immediately (`output:null`
/// for an implicit destination). The queue job's
/// result (jobs.status{job_id: queue_id}) fills in per-entry {idx, job_id, render_id,
/// output, ok, pass, receipt, error?} as each render completes — one poll shows
/// the whole batch, and each render's job_id is then individually pollable
/// (jobs.status). the background-job contract (a job-returning orchestrator). Requires an open project.
pub(super) async fn render_queue(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {
        #[serde(default)]
        jobs: Vec<Value>,
        rationale: Option<String>,
        expected_origin_path_sha256: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let _transition = state.project_transition.lock().await;
    crate::project_origin::admit(state, a.expected_origin_path_sha256.as_deref()).await?;
    if a.jobs.is_empty() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "render.queue needs a non-empty `jobs` array",
            "jobs is empty, so no delivery was requested",
        )
        .with_suggested_action("Pass jobs:[{output:\"a.mp4\"}] to render.queue; each entry uses render.final settings."));
    }
    // Require an open project up front (fail fast, not inside the spawned queue).
    let output_authorization = {
        let g = state.project.read().await;
        let project = g.as_ref().ok_or_else(no_project)?;
        crate::output_paths::OutputAuthorization::capture(&project.dir)?
    };
    // Normalize each entry to render.final args (map the deliver-page `output`
    // alias → render.final's `path`) and VALIDATE it via a render.final dry_run:
    // a bad entry (unknown arg, bad profile/format/geometry) fails the WHOLE queue
    // HERE — before a single encode runs — naming the offending idx. The dry_run
    // also validates an explicit destination for the synchronous return.
    // Every default dry_run sees the same next receipt ID without reserving it.
    let mut render_args: Vec<Value> = Vec::new();
    let mut slots: Vec<Value> = Vec::new();
    for (idx, entry) in a.jobs.iter().enumerate() {
        let Some(obj) = entry.as_object() else {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                format!("render.queue job #{idx} is not an object"),
                "this jobs entry is not an object of render settings",
            ).with_suggested_action("Pass each jobs entry as a render.final argument object, such as {output:\"a.mp4\"}, to render.queue."));
        };
        // `output` → `path` (deliver-page vocabulary; render.final uses `path`).
        let mut m = obj.clone();
        if let Some(out) = m.remove("output") {
            if m.contains_key("path") {
                return Err(CutError::new(
                    error_codes::INVALID_ARGS,
                    format!("render.queue job #{idx} sets both `output` and `path`"),
                    "output and path both name the same delivery destination",
                )
                .with_suggested_action(
                    "Pass either output or path in this render.queue jobs entry, not both.",
                ));
            }
            m.insert("path".into(), out);
        }
        let explicit_output = m.get("path").and_then(Value::as_str).is_some();
        let base = Value::Object(m);
        // dry_run validation: clone + force dry_run:true so render.final returns
        // the PLAN (resolved geometry + out_path) WITHOUT encoding.
        let mut probe = base.clone();
        if let Value::Object(p) = &mut probe {
            p.insert("dry_run".into(), json!(true));
        }
        let dr =
            dispatch_queue_render(state, probe, actor.clone(), output_authorization.clone()).await;
        if !dr.ok {
            // Surface the entry's own error, tagged with its queue index so the
            // caller knows WHICH delivery is malformed.
            let mut e = dr.error.unwrap_or_else(|| {
                CutError::new(
                    error_codes::INVALID_ARGS,
                    "render.final rejected the entry",
                    "render.queue entry failed dry_run validation",
                ).with_suggested_action("Check this render.queue entry's render.final arguments and run render.final with dry_run:true before queueing it again.")
            });
            e.message = format!("render.queue job #{idx}: {}", e.message);
            return Err(e);
        }
        let output = if explicit_output {
            dr.result
                .as_ref()
                .and_then(|r| r.get("out_path"))
                .cloned()
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        slots.push(json!({"idx": idx, "output": output}));
        render_args.push(base);
        #[cfg(test)]
        render_queue_transition_gate::wait_after_first_preflight(a.rationale.as_deref(), idx).await;
    }
    let count = render_args.len();

    let queue = state.jobs.create("render_queue");
    let queue_id = queue.job_id.clone();
    let queue_id_out = queue_id.clone();
    let slots_out = slots.clone();
    let rationale = a.rationale.clone();
    let st = state.clone();
    let jobs = state.jobs.clone();
    // The queue is an orchestrator that waits on child render.final jobs. It must
    // not hold the "render" permit while those children wait for that same permit.
    jobs.spawn_limited(
        &queue_id,
        "render_queue",
        RENDER_QUEUE_MAX_RUNNING,
        async move {
            let jid = queue.job_id.clone();
            let mut results: Vec<Value> = Vec::new();
            // What each delivery came to; the queue's own outcome follows it
            // (queue_outcome.rs): a failed delivery is never a plain "done".
            let mut tally = queue_outcome::QueueTally::default();
            for (idx, rargs) in render_args.into_iter().enumerate() {
                st.jobs.progress(
                    &jid,
                    0.02 + (idx as f32 / count as f32) * 0.96,
                    Some(format!("rendering delivery {}/{count}", idx + 1)),
                );
                // SAME path render.final uses (its handler + its own job-spawn) — no
                // render logic duplicated here.
                let rr =
                    dispatch_queue_render(&st, rargs, actor.clone(), output_authorization.clone())
                        .await;
                let render_job = rr
                    .ok
                    .then(|| {
                        rr.result
                            .as_ref()
                            .and_then(|r| r.get("job_id"))
                            .and_then(|v| v.as_str())
                            .map(String::from)
                    })
                    .flatten();
                let render_id = rr
                    .result
                    .as_ref()
                    .and_then(|r| r.get("render_id"))
                    .and_then(|v| v.as_str())
                    .map(String::from);
                let Some(render_job) = render_job else {
                    // render.final refused to even start (dry_run already validated, so
                    // this is a rare race — e.g. the project closed mid-queue). Record
                    // and move on to keep the batch going.
                    let mapped = rr
                        .error
                        .clone()
                        .map(|e| crate::jobs::outcome::for_job_result_error(&jid, e));
                    tally.fail(idx, mapped.clone());
                    let error_val =
                        mapped.map(|e| crate::jobs::outcome::job_result_error_value(&jid, e));
                    results.push(json!({"idx": idx, "ok": false, "error": error_val}));
                    continue;
                };
                st.jobs.set_waiting_on(
                    &jid,
                    Some(crate::jobs::JobDependencyInfo {
                        job_id: render_job.clone(),
                        kind: "render".into(),
                    }),
                );
                // Poll this render to a terminal state — the NEXT delivery starts only
                // after this returns (the sequential guarantee). 30-min cap per entry.
                let child_result = poll_sub_job(&st, &render_job, 1_800_000).await;
                st.jobs.set_waiting_on(&jid, None);
                match child_result {
                    Ok(jr) => {
                        let res = jr.result.clone().unwrap_or(Value::Null);
                        let output = res.get("path").cloned().unwrap_or(Value::Null);
                        let receipt = res.get("receipt").cloned().unwrap_or(Value::Null);
                        tally.succeeded += 1;
                        if jr.outcome_reason == Some(crate::jobs::JobOutcomeReason::ChecksFailed) {
                            tally.with_problems.push(format!(
                                "delivery {}: {}",
                                idx + 1,
                                res["checks"]["summary"]
                                    .as_str()
                                    .unwrap_or("did not pass its checks")
                            ));
                        } else if jr.completion
                            == Some(crate::jobs::JobCompletion::DoneWithWarnings)
                        {
                            let said = res["warnings"]
                                .as_array()
                                .and_then(|w| w.first())
                                .and_then(Value::as_str)
                                .or_else(|| res["verification_reason"].as_str())
                                .unwrap_or("finished with warnings");
                            tally
                                .with_warnings
                                .push(format!("delivery {}: {said}", idx + 1));
                        }
                        let mut row = json!({
                            "idx": idx,
                            "job_id": render_job,
                            "render_id": render_id,
                            "output": output,
                            "ok": true,
                            "receipt": receipt,
                        });
                        // `pass` is present only when the auto-check battery ran
                        // (a sidecar-less box renders but reports verified:false).
                        if let Some(p) = res.get("pass") {
                            row["pass"] = p.clone();
                        }
                        results.push(row);
                    }
                    Err(e) => {
                        let mapped = crate::jobs::outcome::for_job_result_error(&jid, e);
                        tally.fail(idx, Some(mapped.clone()));
                        results.push(json!({
                            "idx": idx,
                            "job_id": render_job,
                            "render_id": render_id,
                            "ok": false,
                            "error": crate::jobs::outcome::job_result_error_value(&jid, mapped),
                        }));
                    }
                }
            }
            queue_outcome::finish_queue(&st, &jid, count, tally, results, rationale);
        },
    );

    Ok(VerbResult::ok(json!({
        "queue_id": queue_id_out,
        "count": count,
        "jobs": slots_out,
    })))
}

struct AbortDispatchTask(tokio::task::JoinHandle<VerbResult>);

impl Drop for AbortDispatchTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Schedule recursive internal verb dispatch from a fresh task stack.
///
/// Storyboard, recipe, render-queue, and autopilot flows can dispatch another
/// verb while their own large async handler is being polled. Keeping every
/// nested poll on one task stack makes correctness depend on OS thread-stack
/// headroom in debug builds. The owned boxed future also breaks the recursive
/// `Send` type cycle. Aborting the child when its waiter is cancelled preserves
/// structured cancellation instead of detaching a mutation.
pub(crate) fn dispatch_send<'a>(
    state: &'a AppState,
    name: &'a str,
    args: Value,
    actor: Actor,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = VerbResult> + Send + 'a>> {
    dispatch_send_scoped(state, name, args, actor, None)
}

// Only queue admission supplies this typed authority. Ordinary dispatch never
// inherits an ambient scope, and spawned tasks require explicit propagation.
fn dispatch_queue_render<'a>(
    state: &'a AppState,
    args: Value,
    actor: Actor,
    authorization: crate::output_paths::OutputAuthorization,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = VerbResult> + Send + 'a>> {
    dispatch_send_scoped(state, "render.final", args, actor, Some(authorization))
}

fn dispatch_send_scoped<'a>(
    state: &'a AppState,
    name: &'a str,
    args: Value,
    actor: Actor,
    authorization: Option<crate::output_paths::OutputAuthorization>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = VerbResult> + Send + 'a>> {
    let state = state.clone();
    let name = name.to_string();
    let nested: std::pin::Pin<Box<dyn std::future::Future<Output = VerbResult> + Send + 'static>> =
        Box::pin(async move {
            let action = dispatch(&state, &name, args, actor);
            match authorization {
                Some(scope) => scope.scope(action).await,
                None => action.await,
            }
        });
    Box::pin(async move {
        let mut task = AbortDispatchTask(tokio::spawn(nested));
        match (&mut task.0).await {
            Ok(result) => result,
            Err(_) => VerbResult::err(CutError::new(
                error_codes::JOB_FAILED,
                "nested verb dispatch task failed",
                "The queued command did not finish.",
            ).with_suggested_action("Check the failed render.queue entry, then submit it again after correcting its arguments.")),
        }
    })
}

/// Read a persisted receipt into the typed RenderReceipt (with fix_actions).
pub(crate) fn read_receipt(
    receipts_dir: &Path,
    render_id: Option<&str>,
) -> Result<cut_core::RenderReceipt, CutError> {
    let path = resolve_receipt_path(receipts_dir, render_id)?;
    let bytes = render_receipt_bytes(receipts_dir, &path)?;
    serde_json::from_slice(&bytes).map_err(|_| {
        CutError::new(
            error_codes::JOB_FAILED,
            "receipt parse failed",
            "The saved render receipt could not be read.",
        )
        .with_suggested_action(
            "Run the render again to produce a new receipt, then retry the request that reads it.",
        )
    })
}

/// A timeline remedy counts only when its verb appended a durable project op.
/// A successful no-op (for example, trim_edges without speech) is not a fix.
fn autopilot_timeline_fix_applied(result: &VerbResult) -> bool {
    result.ok && result.op_ids.as_ref().is_some_and(|ids| !ids.is_empty())
}

/// Count actual applied entries; dispatch failures remain in the report but
/// must not inflate the human-facing applied-fix summary.
fn autopilot_applied_fix_count(fixes_applied: &[Value]) -> usize {
    fixes_applied
        .iter()
        .filter(|fix| fix.get("failed").is_none())
        .count()
}

#[derive(Clone)]
pub(super) struct AutopilotSummaryInput {
    pub policy: String,
    pub pass: bool,
    pub auto_fixable_planned: usize,
    pub unverified: bool,
    pub stalled: bool,
    pub iterations: u32,
    pub applied_fixes: usize,
    pub failed_checks: usize,
    pub unmeasured_checks: usize,
    pub measured_checks: usize,
}

pub(super) fn autopilot_summary(input: &AutopilotSummaryInput) -> String {
    if input.policy == "preview" {
        if input.pass {
            return "All checks already pass — nothing to fix.".to_string();
        }
        if input.unverified {
            return "Checks were not measured (no verification receipt was produced). Open Inspect to see details."
                .to_string();
        }
        if input.auto_fixable_planned > 0 {
            return if input.unmeasured_checks > 0 {
                format!(
                    "Preview: {} issue(s) fixable — approve (policy:auto_low_risk) to apply ({} check(s) not measured).",
                    input.auto_fixable_planned, input.unmeasured_checks
                )
            } else {
                format!(
                    "Preview: {} issue(s) fixable — approve (policy:auto_low_risk) to apply.",
                    input.auto_fixable_planned
                )
            };
        }
        if input.failed_checks > 0 {
            return if input.unmeasured_checks > 0 {
                format!(
                    "Some checks did not pass ({} not measured) and none can be fixed automatically. Open Inspect to see them.",
                    input.unmeasured_checks
                )
            } else {
                "Some checks did not pass and none can be fixed automatically. Open Inspect to see them."
                    .to_string()
            };
        }
        if input.unmeasured_checks > 0 {
            return if input.measured_checks > 0 {
                format!(
                    "Measured checks passed, and {} check(s) were not measured. Open Inspect to see them.",
                    input.unmeasured_checks
                )
            } else {
                format!(
                    "{} check(s) were not measured. Open Inspect to see them.",
                    input.unmeasured_checks
                )
            };
        }
        return "Checks were not measured. Open Inspect to see details.".to_string();
    }

    if input.pass {
        format!(
            "Done: {} fix(es) applied over {} pass(es), all checks pass.",
            input.applied_fixes,
            input.iterations + 1
        )
    } else if input.unverified {
        "Stopped: render completed but no receipt was produced, so checks were not measured."
            .to_string()
    } else if input.failed_checks == 0 && input.unmeasured_checks > 0 {
        if input.measured_checks > 0 {
            format!(
                "Stopped after {} pass(es): {} fix(es) applied; measured checks pass, and {} check(s) were not measured (see receipt).",
                input.iterations, input.applied_fixes, input.unmeasured_checks
            )
        } else {
            format!(
                "Stopped after {} pass(es): {} fix(es) applied; {} check(s) were not measured (see receipt).",
                input.iterations, input.applied_fixes, input.unmeasured_checks
            )
        }
    } else if input.failed_checks == 0 {
        "Stopped: checks were not measured (see receipt).".to_string()
    } else if input.stalled {
        if input.unmeasured_checks > 0 {
            format!(
                "Stopped: applied {} fix(es) but the remaining checks did not improve ({} not measured — needs a human or verify.judge).",
                input.applied_fixes, input.unmeasured_checks
            )
        } else {
            format!(
                "Stopped: applied {} fix(es) but the remaining checks did not improve (the mapped fix can't resolve them — needs a human or verify.judge).",
                input.applied_fixes
            )
        }
    } else if input.unmeasured_checks > 0 {
        format!(
            "Stopped after {} pass(es): {} fix(es) applied, some checks still fail ({} not measured; see receipt).",
            input.iterations, input.applied_fixes, input.unmeasured_checks
        )
    } else {
        format!(
            "Stopped after {} pass(es): {} fix(es) applied, some checks still fail (see receipt).",
            input.iterations, input.applied_fixes
        )
    }
}

#[cfg(test)]
mod autopilot_noop_tests;

/// autopilot.run{goal?, comment_id?, policy?, max_fix_iters?} — the Receipted
/// Autopilot (receipted workflow): render → verify → mechanically self-fix from the typed
/// receipt fix_actions → re-verify, capped, all under ONE auto-checkpoint so the
/// whole run reverts in one step.
///
/// The self-fix loop is the deterministic loop — no model in the loop. Each
/// failing check already carries a typed FixAction: a render-parameter fix
/// (lufs→normalize_loudness, uniform_border→fit:cover) is merged into the NEXT
/// render's args; a timeline-edit fix (cut_on_word→edit.trim snap-to-word-edge,
/// silence_at_edges→edit.trim_edges, caption overlap→captions.reflow) is applied
/// as its verb. The loop stops on a green receipt, when nothing more is
/// auto-fixable, or at max_fix_iters.
///
/// policy: "preview" (DEFAULT) renders + verifies once and returns the PLAN (what
/// it WOULD fix) WITHOUT applying — the user approves first; "auto_low_risk" runs
/// the self-fix loop applying the mechanical fixes. comment_id pre-applies that
/// review note's drafted changes (comment.apply) before the loop. Returns
/// {job_id, checkpoint}; the clean report lands in the job result. Job (the background-job contract).
pub(super) async fn autopilot_run(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {
        goal: Option<String>,
        comment_id: Option<String>,
        policy: Option<String>,
        max_fix_iters: Option<u32>,
    }
    let a: Args = parse_args(args)?;
    let policy = a.policy.unwrap_or_else(|| "preview".into());
    if !matches!(policy.as_str(), "preview" | "auto_low_risk") {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("unknown policy '{policy}'"),
            "valid: preview (default) | auto_low_risk",
        )
        .with_suggested_action("Pass policy:preview or policy:auto_low_risk to autopilot.run."));
    }
    let max_iters = a.max_fix_iters.unwrap_or(3).clamp(1, 6);
    // Register the job before the project owning its checkpoint can be replaced.
    let _transition = state.project_transition.lock().await;
    {
        let g = state.project.read().await;
        crate::request_control::origin::ensure_current_origin(g.as_ref())?;
        let store = g.as_ref().ok_or_else(no_project)?;
        let edl = cut_core::edl_from_project(&store.project);
        cut_media::render::check_command_budget(&store.project, &edl)?;
    }
    // Auto-checkpoint: the whole run reverts to here in one edit.restore/revert.
    let goal_label = a.goal.clone().unwrap_or_else(|| "autopilot polish".into());
    let cp = Box::pin(dispatch(
        state,
        "project.checkpoint",
        json!({"name": "autopilot-start", "rationale": format!("autopilot: {goal_label}")}),
        actor.clone(),
    ))
    .await;
    if !cp.ok {
        return Err(cp.error.unwrap_or_else(|| {
            CutError::new(
                error_codes::JOB_FAILED,
                "autopilot checkpoint failed",
                "project.checkpoint returned no error details after failing",
            ).with_suggested_action("Call project.checkpoint directly, resolve its failure, then run autopilot.run again.")
        }));
    }
    let cp_obj = cp.result.unwrap_or(Value::Null);
    let start_checkpoint = cp_obj
        .get("checkpoint")
        .and_then(|c| c.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let start_at_op = cp_obj
        .get("checkpoint")
        .and_then(|c| c.get("at_op"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    // Optional: pre-apply a review note's drafted changes before the loop.
    if let Some(cid) = &a.comment_id {
        let apply = Box::pin(dispatch(
            state,
            "comment.apply",
            json!({"comment_id": cid}),
            actor.clone(),
        ))
        .await;
        if !apply.ok {
            return Err(apply.error.unwrap_or_else(|| {
                CutError::new(
                    error_codes::JOB_FAILED,
                    "autopilot comment.apply failed",
                    "comment.apply returned ok:false without an error",
                ).with_suggested_action("Call comment.draft again for the affected comment, review its edits, then run autopilot.run again.")
            }));
        }
        if apply
            .result
            .as_ref()
            .and_then(|r| r.get("status"))
            .and_then(|v| v.as_str())
            == Some("failed")
        {
            let result = apply.result.unwrap_or(Value::Null);
            if let Some(mut inner) = result
                .get("applied")
                .and_then(Value::as_array)
                .and_then(|steps| {
                    steps
                        .iter()
                        .rev()
                        .find_map(|step| step.get("error").filter(|e| !e.is_null()))
                })
                .and_then(|value| serde_json::from_value::<CutError>(value.clone()).ok())
            {
                inner.message =
                    format!("The reviewed edit could not be applied. {}", inner.message);
                let guidance =
                    "Inspect the review result and revert its checkpoint if it partially applied.";
                inner.suggested_action = Some(match inner.suggested_action {
                    Some(action) if !action.is_empty() => format!("{action} {guidance}"),
                    _ => guidance.to_string(),
                });
                return Err(inner);
            }
            return Err(CutError::new(
                error_codes::JOB_FAILED,
                format!("autopilot comment.apply failed for '{cid}'"),
                result.to_string(),
            )
            .with_suggested_action(
                "inspect the comment.apply result and revert its checkpoint if it partially applied",
            ));
        }
    }

    let job = state.jobs.create("autopilot");
    let job_id = job.job_id.clone();
    let start_checkpoint_out = start_checkpoint.clone();
    let st = state.clone();
    let jobs = state.jobs.clone();
    jobs.spawn(&job_id, async move {
        let jid = job.job_id.clone();
        let receipts_dir = {
            let g = st.project.read().await;
            match g.as_ref() {
                Some(s) => s.receipts_dir(),
                None => return st.jobs.fail(&jid, no_project()),
            }
        };
        // Render args accumulate render-param fixes (normalize_loudness, fit)
        // across iterations. Draft preset keeps the verify loop fast.
        let mut render_args = serde_json::Map::new();
        render_args.insert("preset".into(), json!("draft"));
        // Autopilot asks for the editorial battery (loudness, edge silence)
        // that a plain export does not apply: that is what it fixes.
        render_args.insert("profile".into(), json!("talking_head"));
        render_args.insert(
            "rationale".into(),
            json!(format!("autopilot render: {goal_label}")),
        );
        let mut fixes_applied: Vec<Value> = Vec::new();
        let mut receipt_ids: Vec<String> = Vec::new();
        let mut iters = 0u32;
        let mut final_pass = false;
        let mut last_plan: Vec<Value> = Vec::new();
        let mut last_auto_fixable_count: usize = 0;
        let mut last_outcome: Option<cut_core::CheckOutcome> = None;
        let mut last_measured_checks: usize = 0;
        let mut unverified: Option<Value> = None;
        // No-progress guard state: the failing-check signature of the previous
        // pass, and whether the loop stopped because fixes weren't converging.
        let mut last_fail_sig: Option<Vec<String>> = None;
        let mut stalled = false;

        loop {
            st.jobs.progress(
                &jid,
                0.1 + (iters as f32 * 0.25).min(0.8),
                Some(format!("render + verify (pass {})", iters + 1)),
            );
            // 1. Render (a job) and wait for it.
            let rr = dispatch_send(
                &st,
                "render.final",
                Value::Object(render_args.clone()),
                actor.clone(),
            )
            .await;
            let render_job = match rr
                .ok
                .then(|| {
                    rr.result
                        .as_ref()
                        .and_then(|r| r.get("job_id"))
                        .and_then(|v| v.as_str())
                        .map(String::from)
                })
                .flatten()
            {
                Some(j) => j,
                None => {
                    return st.jobs.fail(
                        &jid,
                        rr.error.unwrap_or_else(|| {
                            CutError::new(
                                error_codes::JOB_FAILED,
                                "autopilot render dispatch failed",
                                "render.final returned no error details after failing",
                            ).with_suggested_action("Call render.final directly with the reviewed output settings, then run autopilot.run again after resolving the failure.")
                        }),
                    )
                }
            };
            let render_id = match rr
                .result
                .as_ref()
                .and_then(|r| r.get("render_id"))
                .and_then(|v| v.as_str())
                .map(String::from)
            {
                Some(id) => id,
                None => {
                    return st.jobs.fail(
                        &jid,
                        CutError::new(
                            error_codes::JOB_FAILED,
                            "autopilot render did not return a render_id",
                            "render.final result was missing render_id",
                        ).with_suggested_action("Check jobs.list for the render.final job; retry autopilot.run only if no render was started."),
                    )
                }
            };
            // Poll the render job to completion (cap ~180s).
            let mut waited = 0u64;
            let render_result: Option<Value> = loop {
                match st.jobs.get(&render_job) {
                    Some(j) if matches!(j.state, crate::jobs::JobState::Done) => {
                        break j.result.clone();
                    }
                    Some(j) if matches!(j.state, crate::jobs::JobState::Failed) => {
                        return st.jobs.fail(
                            &jid,
                            j.error.unwrap_or_else(|| {
                                CutError::new(
                                    error_codes::JOB_FAILED,
                                    "autopilot render failed",
                                    &render_job,
                                ).with_suggested_action("Check jobs.status for this render job, correct its failure, then run autopilot.run again.")
                            }),
                        );
                    }
                    _ => {
                        if waited > 180_000 {
                            return st.jobs.fail(
                                &jid,
                                process::autopilot_wait_timeout(&render_job),
                            );
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                        waited += 500;
                    }
                }
            };
            // 2. Read the fresh receipt for THIS render id + its fix_actions.
            // Never fall back to "latest": an unverified render writes no
            // receipt, and reading an older green receipt would fake a pass.
            let receipt = match read_receipt(&receipts_dir, Some(&render_id)) {
                Ok(r) => r,
                Err(e) if e.code == error_codes::NOT_FOUND => {
                    unverified = Some(json!({
                        "render_id": render_id,
                        "render_result": render_result,
                        "receipt_error": e,
                    }));
                    break;
                }
                Err(e) => return st.jobs.fail(&jid, e),
            };
            receipt_ids.push(receipt.render_id.clone());
            let outcome = receipt
                .outcome
                .clone()
                .unwrap_or_else(|| cut_core::check_outcome(&receipt.checks));
            last_measured_checks = receipt
                .checks
                .iter()
                .filter(|c| {
                    !cut_core::is_not_applicable(c) && !outcome.unmeasured.contains(&c.name)
                })
                .count();
            last_outcome = Some(outcome);
            if receipt.pass {
                final_pass = true;
                break;
            }
            // The plan = the auto-fixable actions this receipt exposes.
            last_auto_fixable_count = receipt
                .fix_actions
                .iter()
                .filter(|fa| fa.auto_fixable)
                .count();
            last_plan = receipt
                .fix_actions
                .iter()
                .map(|fa| json!({"check": fa.check, "fix_verb": fa.fix_verb, "auto_fixable": fa.auto_fixable, "rationale": fa.rationale}))
                .collect();
            // NO-PROGRESS GUARD: if we applied fixes last pass and the SAME set of
            // checks still fails, the fixes aren't converging (e.g. a caption
            // overlap reflow can't resolve, or a defect the mapped verb doesn't
            // actually repair). Stop honestly instead of burning every iteration
            // re-applying a fix that does nothing — and never fake a pass.
            let fail_sig: Vec<String> = {
                let mut v: Vec<String> = receipt
                    .checks
                    .iter()
                    .filter(|c| !c.pass)
                    .map(|c| c.name.clone())
                    .collect();
                v.sort();
                v
            };
            if iters > 0 && last_fail_sig.as_ref() == Some(&fail_sig) {
                stalled = true;
                break;
            }
            last_fail_sig = Some(fail_sig);
            // 3. PREVIEW policy: stop here and report the plan (don't apply).
            if policy == "preview" {
                break;
            }
            // 4. auto_low_risk: apply each auto-fixable fix mechanically.
            let mut applied = 0u32;
            for fa in &receipt.fix_actions {
                if !fa.auto_fixable {
                    continue;
                }
                match fa.fix_verb.as_str() {
                    // Render-param fixes: merge into the NEXT render's args.
                    "render.final" => {
                        if let Some(obj) = fa.fix_args.as_object() {
                            for (k, v) in obj {
                                render_args.insert(k.clone(), v.clone());
                            }
                            applied += 1;
                            fixes_applied.push(json!({"check": fa.check, "via": "render.final", "args": fa.fix_args}));
                        }
                    }
                    // cut_on_word: snap the offending boundary to the nearest word
                    // edge via edit.trim (translate boundary→src_in/out).
                    "edit.trim" => {
                        let clip = fa.fix_args.get("clip").cloned().unwrap_or(Value::Null);
                        let snap = fa
                            .fix_args
                            .get("snap_src_ms")
                            .cloned()
                            .unwrap_or(Value::Null);
                        let boundary = fa
                            .fix_args
                            .get("boundary")
                            .and_then(|v| v.as_str())
                            .unwrap_or("src_out");
                        if clip.is_null() || snap.is_null() {
                            continue;
                        }
                        let targs = if boundary == "src_in" {
                            json!({"clip": clip, "src_in_ms": snap, "rationale": "autopilot: snap cut to word edge"})
                        } else {
                            json!({"clip": clip, "src_out_ms": snap, "rationale": "autopilot: snap cut to word edge"})
                        };
                        let r = dispatch_send(&st, "edit.trim", targs, actor.clone()).await;
                        if autopilot_timeline_fix_applied(&r) {
                            applied += 1;
                            fixes_applied
                                .push(json!({"check": fa.check, "via": "edit.trim", "clip": clip}));
                        } else if !r.ok {
                            fixes_applied.push(json!({"check": fa.check, "via": "edit.trim", "clip": clip, "failed": r.error}));
                        }
                    }
                    // No-arg timeline fixes. NB: edit.trim_edges + captions.reflow
                    // declare additionalProperties:false and do NOT accept a
                    // `rationale` — passing one is invalid_args and the fix would
                    // silently not apply. Dispatch with the bare {} they accept.
                    "edit.trim_edges" | "captions.reflow" => {
                        let r = dispatch_send(&st, &fa.fix_verb, json!({}), actor.clone()).await;
                        if autopilot_timeline_fix_applied(&r) {
                            applied += 1;
                            fixes_applied.push(json!({"check": fa.check, "via": fa.fix_verb}));
                        } else if !r.ok {
                            // Surface a failed fix (honest — never a silent skip
                            // that reads as "nothing to fix").
                            fixes_applied.push(json!({"check": fa.check, "via": fa.fix_verb, "failed": r.error}));
                        }
                    }
                    _ => {}
                }
            }
            iters += 1;
            // Nothing mechanically fixable, or out of iterations → stop.
            if applied == 0 || iters >= max_iters {
                break;
            }
        }

        // Clean report: what changed (diff start→tip) + verdict.
        let tip = snapshot(&st)
            .await
            .map(|(_, _, _, at)| at)
            .unwrap_or_default();
        let diff = dispatch_send(
            &st,
            "project.diff",
            json!({"from": start_at_op, "to": tip}),
            actor.clone(),
        )
        .await;
        let diff_res = diff.result.unwrap_or(Value::Null);
        let applied_fix_count = autopilot_applied_fix_count(&fixes_applied);
        let failed_checks = last_outcome
            .as_ref()
            .map(|o| o.failed.len())
            .unwrap_or(0);
        let unmeasured_checks = last_outcome
            .as_ref()
            .map(|o| o.unmeasured.len())
            .unwrap_or(0);
        let summary = autopilot_summary(&AutopilotSummaryInput {
            policy: policy.clone(),
            pass: final_pass,
            auto_fixable_planned: last_auto_fixable_count,
            unverified: unverified.is_some(),
            stalled,
            iterations: iters,
            applied_fixes: applied_fix_count,
            failed_checks,
            unmeasured_checks,
            measured_checks: last_measured_checks,
        });
        // Failed measured checks leave the requested work partially done
        // (Finish::Problems). Unmeasured or unverified checks warn without
        // falsely claiming checks failed.
        let settled = final_pass && unverified.is_none();
        let warnings: Vec<String> = if settled { Vec::new() } else { vec![summary.clone()] };
        let only_unmeasured = !settled && (unverified.is_some() || failed_checks == 0);
        let finish = if settled {
            check_finish::Finish::Plain
        } else if only_unmeasured {
            check_finish::Finish::Warnings
        } else {
            check_finish::Finish::Problems
        };
        check_finish::finish(
            &st,
            &jid,
            finish,
            json!({
                "warnings": warnings,
                "summary_line": summary,
                "policy": policy,
                "goal": goal_label,
                "checks_pass": final_pass,
                "verified": unverified.is_none(),
                "unverified": unverified,
                "stalled": stalled,
                "iterations": iters,
                "fixes_applied": fixes_applied,
                "plan": last_plan,
                "changed": diff_res,
                "checkpoint": start_checkpoint,
                "receipt_ids": receipt_ids,
                "restore_hint": format!("edit.restore or project.revert to checkpoint {start_checkpoint} undoes the whole run"),
            }),
        );
    });
    Ok(VerbResult::ok(
        json!({"job_id": job_id, "checkpoint": start_checkpoint_out}),
    ))
}
