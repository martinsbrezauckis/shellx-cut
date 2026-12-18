//! Graph input resolution and cache-backed alpha stream collection.
//!
//! This owns the ordered FFmpeg `-i` list shared by software and GPU graph
//! builders: project media, replace-matte backgrounds, and cached alpha inputs.

use super::{input_paths::strip_verbatim_prefix, mask_uses_geq, matte, source_dims};
use cut_core::{error_codes, CutError, Edl, EdlSegment, Project, TrackKind};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One `-i` input of the graph. Stills (kind=image probes) are fed with
/// `-loop 1` so the single frame becomes an infinite stream the segment
/// chain can trim to the clip duration (the renderer "loops the still").
pub(super) struct GraphInput {
    pub(super) path: PathBuf,
    /// True when the asset probed as a still image (probe.kind == "image").
    pub(super) image: bool,
    /// Present only when decoding a proxy. Its pixels may already be SDR even
    /// when the original is HDR, and its geometry always needs conforming.
    pub(super) proxy_color: Option<super::source_color::SourceColor>,
    /// GPU fast-track: NVDEC-decode THIS input to CUDA frames (graph_args emits
    /// `-hwaccel cuda` for it). Per-INPUT (not whole-graph) because the GPU path
    /// keeps the expensive BASE track on the GPU (NVDEC→scale_cuda→nvenc) while
    /// OVERLAY inputs decode on the CPU — the small overlay needs CPU-only filters
    /// (pad/colorchannelmixer/transparent-filler) before a single hwupload into
    /// `overlay_cuda` (2b-ii). Software graph: always false (system-memory frames).
    pub(super) gpu_decode: bool,
    /// Decoder thread cap for a very large source (item 82); None = automatic.
    pub(super) decode_threads: Option<u32>,
}

/// Absolute path to a clip's baked matte alpha under the project cache. The
/// renderer (reader) and the server bake step (writer) both route through
/// `ClipMatte::cache_filename` so they always agree.
pub(super) fn matte_alpha_path(
    project_dir: &Path,
    asset_hash: &str,
    m: &cut_core::ClipMatte,
) -> Result<PathBuf, CutError> {
    cut_core::matte_cache::alpha_path(project_dir, asset_hash, m)
}

/// Graph-input map key for a matte alpha file (distinct from asset-id keys so a
/// matte and a same-named asset never collide).
pub(super) fn matte_input_key(alpha_path: &Path) -> String {
    format!("matte::{}", alpha_path.display())
}

/// Absolute path to a clip's baked mask alpha PNG under the project cache. Content-
/// addressed by the mask geometry + frame size (`ClipMask::cache_tag`), so identical
/// masks share one baked file and a render reuses it.
pub(super) fn mask_alpha_path(
    project_dir: &Path,
    mask: &cut_core::ClipMask,
    w: u32,
    h: u32,
) -> PathBuf {
    project_dir
        .join("cache")
        .join("mask")
        .join(format!("{}.png", mask.cache_tag(w, h)))
}

/// Graph-input map key for a mask alpha file (distinct from asset/matte keys).
pub(super) fn mask_input_key(alpha_path: &Path) -> String {
    format!("mask::{}", alpha_path.display())
}

/// Absolute path to a power-window's baked shape-alpha PNG (edit.grade_window). The
/// window's geometry is lowered to an ephemeral [`cut_core::ClipMask`]
/// (`WindowShape::to_mask`), so the alpha bake + content-address reuse the proven mask
/// path verbatim — identical window shapes (across windows or clips) share one baked file.
/// Stored under a distinct `gwindow/` cache dir so a window alpha and a same-shaped mask
/// alpha never collide.
pub(super) fn window_alpha_path(
    project_dir: &Path,
    win: &cut_core::WindowShape,
    w: u32,
    h: u32,
) -> PathBuf {
    project_dir
        .join("cache")
        .join("gwindow")
        .join(format!("{}.png", win.to_mask().cache_tag(w, h)))
}

/// Graph-input map key for a power-window alpha file (distinct from asset/matte/mask keys).
pub(super) fn window_input_key(alpha_path: &Path) -> String {
    format!("gwindow::{}", alpha_path.display())
}

pub(super) fn segment_video_track_visible(project: &Project, seg: &EdlSegment) -> bool {
    if seg.track_kind != TrackKind::Video {
        return true;
    }
    match project.track(&seg.track) {
        Some(track) => track.visible,
        // EDL segments normally reference live project tracks. If an imported or
        // legacy EDL lacks that track, preserve the historical render behavior.
        None => true,
    }
}

pub(super) fn bake_mask_png_atomic(
    mask: &cut_core::ClipMask,
    w: u32,
    h: u32,
    alpha_path: &Path,
) -> Result<(), CutError> {
    if let Some(parent) = alpha_path.parent() {
        let cache = parent.parent().ok_or_else(|| {
            CutError::new(
                error_codes::INVALID_ARGS,
                "The mask folder cannot be used",
                format!("{} has no parent folder", parent.display()),
            )
            .with_suggested_action("Reopen the project and try again; if the problem persists, report the folder shown.")
        })?;
        let project = cache.parent().ok_or_else(|| {
            CutError::new(
                error_codes::INVALID_ARGS,
                "The mask folder is not inside a project",
                format!("{} has no project folder", cache.display()),
            )
            .with_suggested_action("Reopen the project and try again; if the problem persists, report the folder shown.")
        })?;
        super::ensure_plain_internal_child(project, cache)?;
        super::ensure_plain_internal_child(cache, parent)?;
    }
    // Item 155: reuse only an alpha this engine baked (cache_trust); a planted
    // or copied one is baked again and replaced by the write below.
    if super::plain_internal_file_exists(alpha_path)? && crate::cache_trust::trusted(alpha_path) {
        return Ok(());
    }
    let parent = alpha_path
        .parent()
        .expect("mask cache parent checked above");
    let reserved = tempfile::Builder::new()
        .prefix(".cut-mask-")
        .suffix(".png")
        .tempfile_in(parent)?;
    let tmp = reserved.into_temp_path();
    crate::mask::bake_mask_png(mask, w, h, &tmp)?;
    super::plain_internal_file_exists(alpha_path)?;
    match std::fs::rename(&tmp, alpha_path) {
        Ok(()) => {
            crate::cache_trust::remember(alpha_path);
            Ok(())
        }
        Err(e)
            if super::plain_internal_file_exists(alpha_path)?
                && crate::cache_trust::trusted(alpha_path) =>
        {
            drop(e);
            Ok(())
        }
        Err(e) => Err(CutError::new(
            error_codes::FFMPEG,
            format!("The mask image {} could not be saved", alpha_path.display()),
            e.to_string(),
        )
        .with_path_in_text_outside_cause(alpha_path)
        .with_suggested_action(
            "Check access and free space at the reported path, then try again.",
        )),
    }
}

/// The composition and encoded frame can differ when a project is exported
/// to another aspect. Resolve both once, including for segmented exports.
#[derive(Clone, Copy)]
pub(super) struct RenderGeometry {
    pub output: (u32, u32),
    pub picture: (u32, u32),
}

impl RenderGeometry {
    pub(super) fn resolve(project: &Project, edl: &Edl, opts: &super::RenderOptions) -> Self {
        use super::{Fit, Resolution};
        let output = opts.output_geometry(project, edl);
        // Explicit contain preserves the preview's coordinate system for all
        // layers. Cover reframes per clip and MatchSource uses source geometry.
        let picture =
            if opts.fit == Fit::Contain && matches!(opts.resolution, Resolution::Explicit { .. }) {
                let (w, h) = output;
                let pw = f64::from(project.settings.width.max(1));
                let ph = f64::from(project.settings.height.max(1));
                let scale = (f64::from(w) / pw).min(f64::from(h) / ph);
                (
                    super::even_size_px(pw * scale, w),
                    super::even_size_px(ph * scale, h),
                )
            } else {
                output
            };
        RenderGeometry { output, picture }
    }

    /// Add the black bars after the last composition step, including captions.
    pub(super) fn pad(self, graph: &mut String, video: &mut String) {
        use std::fmt::Write;
        if self.picture != self.output {
            let (w, h) = self.output;
            writeln!(
                graph,
                "[{video}]pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black[vframed];"
            )
            .unwrap();
            *video = "vframed".into();
        }
    }
}

/// Preview output geometry: scale `(w,h)` to height `ph`, preserving aspect and
/// even yuv420 dimensions. No-op when `ph >= h`; previews never upscale.
pub(super) fn preview_geometry(w: u32, h: u32, ph: u32) -> (u32, u32) {
    if h == 0 || ph == 0 || ph >= h {
        return (w & !1, h & !1);
    }
    let pw = ((w as u64 * ph as u64 + (h as u64) / 2) / h as u64) as u32;
    ((pw.max(2)) & !1, (ph.max(2)) & !1)
}

/// Whether an asset's proxy can safely replace its raw source in a preview.
/// Requires an existing clean downscale with matching aspect and no source-pixel
/// geometry such as crop or stabilization. Coordinate-free effects remain valid
/// at proxy resolution; ineligible assets fall back to the raw source.
fn asset_proxy_ok(project: &Project, edl: &Edl, asset_id: &str, asset: &cut_core::Asset) -> bool {
    let _ = project;
    if asset.proxy.is_none() {
        return false;
    }
    let Some((sw, sh)) = source_dims(asset) else {
        return false;
    };
    let src_ar = sw as f64 / sh as f64;
    let proxy_ar = crate::proxy::PROXY_WIDTH as f64 / crate::proxy::PROXY_HEIGHT as f64;
    if (src_ar - proxy_ar).abs() > 0.01 {
        return false; // letterboxed proxy — bars would composite as content
    }
    !edl.segments.iter().any(|s| {
        s.asset.as_deref() == Some(asset_id) && (s.crop.is_some() || s.stabilize.is_some())
    })
}

/// Add one imported media asset to a graph, once.  Matte replacement can refer
/// to an asset that has no timeline segment of its own, so the normal timeline
/// input collection and `MatteBg::Asset` share this resolver.
fn add_graph_asset_input(
    project: &Project,
    edl: &Edl,
    project_dir: &Path,
    use_proxy: bool,
    asset_id: &str,
    clip_id: Option<&str>,
    inputs: &mut Vec<GraphInput>,
    input_idx: &mut BTreeMap<String, usize>,
) -> Result<(), CutError> {
    if input_idx.contains_key(asset_id) {
        return Ok(());
    }
    let asset = project.assets.get(asset_id).ok_or_else(|| {
        let err = CutError::new(
            error_codes::NOT_FOUND,
            format!("File {asset_id} referenced by the timeline is missing from the project"),
            "the timeline refers to a file that is not listed in this project",
        )
        .with_suggested_action("Restore an earlier project copy or import the file again and replace the affected clip.");
        match clip_id {
            Some(clip) => err.with_clip(clip),
            None => err,
        }
    })?;
    // Decode the proxy when it is coordinate-safe. `export.frame` passes
    // `use_proxy=false` for full-resolution source; a missing proxy falls back.
    let proxy_rel = if use_proxy && asset_proxy_ok(project, edl, asset_id, asset) {
        asset.proxy.clone()
    } else {
        None
    };
    let mut path = PathBuf::from(proxy_rel.as_deref().unwrap_or(asset.path.as_str()));
    if path.is_relative() {
        path = project_dir.join(path); // Asset (and proxy) paths may be project-relative.
    }
    let mut proxy = proxy_rel.is_some();
    if proxy && !path.exists() {
        proxy = false;
        // Proxy vanished — fall back to the raw source so the preview still renders.
        path = PathBuf::from(&asset.path);
        if path.is_relative() {
            path = project_dir.join(path);
        }
    }
    // Rust canonicalization stamps Windows paths with `\\?\`, but the shipped
    // FFmpeg build cannot open that extended form. Keep canonical paths for
    // ownership checks and persistence, then hand external media tools the
    // equivalent plain drive/UNC path.
    path = strip_verbatim_prefix(&path);
    if !path.exists() {
        return Err(CutError::new(
            error_codes::NOT_FOUND,
            format!(
                "media file for asset {asset_id} not found: {}",
                path.display()
            ),
            "source file moved or deleted since import",
        )
        .with_suggested_action(
            "repoint the asset at the file's new location via media.relink {asset, path} \
             (media.check lists offline assets), or restore the file",
        ));
    }
    // Stills are looped at the input (-loop 1) so the trim chain can cut
    // the clip's duration out of an infinite single-frame stream.
    let probe = super::source_facts::input_probe(&path)?;
    let image = probe.kind == "image";
    input_idx.insert(asset_id.to_string(), inputs.len());
    // gpu_decode defaults false (CPU decode); build_graph_gpu flips it on for
    // BASE-track inputs only (NVDEC). The software path leaves it false.
    let decode_threads = probe
        .width
        .zip(probe.height)
        .and_then(|(w, h)| super::resources::decoder_threads(w, h));
    inputs.push(GraphInput {
        path,
        image,
        proxy_color: proxy.then(|| super::source_color::source_color_from_raw(&probe.raw)),
        gpu_decode: false,
        decode_threads,
    });
    Ok(())
}

pub(super) fn collect_graph_inputs(
    project: &Project,
    edl: &Edl,
    project_dir: &Path,
    use_proxy: bool,
    with_video: bool,
    output_w: u32,
    output_h: u32,
) -> Result<(Vec<GraphInput>, BTreeMap<String, usize>), CutError> {
    let mut input_idx: BTreeMap<String, usize> = BTreeMap::new();
    let mut inputs: Vec<GraphInput> = Vec::new();
    for seg in edl.segments.iter().filter(|s| s.asset.is_some()) {
        if !segment_video_track_visible(project, seg) {
            continue;
        }
        let asset_id = seg.asset.as_deref().unwrap();
        add_graph_asset_input(
            project,
            edl,
            project_dir,
            use_proxy,
            asset_id,
            seg.clip_id.as_deref(),
            &mut inputs,
            &mut input_idx,
        )?;
    }
    // Matte alpha mattes (edit.matte): each matted segment needs its baked alpha
    // as a PARALLEL input so the overlay chain can alphamerge it onto the clip.
    // Keyed by the cache path so clips sharing one baked matte share one `-i`.
    // The alpha is baked by edit.matte (content-addressed); a missing file is a
    // clear error, never a silent un-matted render.
    if with_video {
        // A replacement may use an imported image/video that is not otherwise
        // placed on the timeline. It is still a normal project asset and follows
        // the same path/proxy/loop rules as every other graph input.
        for seg in edl.segments.iter().filter(|s| {
            s.matte.is_some() && s.asset.is_some() && segment_video_track_visible(project, s)
        }) {
            if let Some(matte::ReplacementBackground::Asset(asset_id)) =
                matte::replacement_background(seg.matte.as_ref())?
            {
                add_graph_asset_input(
                    project,
                    edl,
                    project_dir,
                    use_proxy,
                    asset_id,
                    seg.clip_id.as_deref(),
                    &mut inputs,
                    &mut input_idx,
                )?;
            }
        }
        for seg in edl.segments.iter().filter(|s| {
            s.matte.is_some() && s.asset.is_some() && segment_video_track_visible(project, s)
        }) {
            let m = seg.matte.as_ref().unwrap();
            let asset_id = seg.asset.as_deref().unwrap();
            let asset = project.assets.get(asset_id).ok_or_else(|| {
                CutError::new(
                    error_codes::NOT_FOUND,
                    format!("File {asset_id} used by a mask is missing from the project"),
                    "the masked clip refers to a file that is not listed in this project",
                )
                .with_suggested_action("Restore an earlier project copy or import the file again and replace the affected clip.")
            })?;
            let alpha_path = matte_alpha_path(project_dir, &asset.hash, m)?;
            let key = matte_input_key(&alpha_path);
            if input_idx.contains_key(&key) {
                continue;
            }
            if super::plain_internal_file_exists(&alpha_path)?
                && !crate::cache_trust::trusted(&alpha_path)
            {
                // Item 155: an alpha this engine did not bake (planted, or the
                // project was copied from another computer) is never used.
                return Err(CutError::new(
                    error_codes::NOT_FOUND,
                    format!(
                        "the matte for clip {} was not made on this computer: {}",
                        seg.clip_id.as_deref().unwrap_or(asset_id),
                        alpha_path.display()
                    ),
                    "a matte alpha is used only when this computer baked it; one that came with \
                     the project could show a different cut-out than the edit says",
                )
                .with_suggested_action(
                    "render with render.final (it bakes the matte again first), or re-apply \
                     edit.matte on the clip; the matting tool must be installed",
                ));
            }
            if !super::plain_internal_file_exists(&alpha_path)? {
                return Err(CutError::new(
                    error_codes::NOT_FOUND,
                    format!(
                        "baked matte alpha missing for clip {}: {}",
                        seg.clip_id.as_deref().unwrap_or(asset_id),
                        alpha_path.display()
                    ),
                    "the matte alpha is baked by edit.matte (content-addressed); it is absent",
                )
                .with_suggested_action(
                    "re-apply edit.matte on the clip to bake its alpha (the matting sidecar must be reachable), then render",
                ));
            }
            let matte_dir = alpha_path.parent().expect("matte alpha has a parent");
            super::require_plain_internal_dir(
                matte_dir.parent().expect("matte cache has a parent"),
            )?;
            super::require_plain_internal_dir(matte_dir)?;
            input_idx.insert(key, inputs.len());
            inputs.push(GraphInput {
                path: alpha_path,
                image: false,
                proxy_color: None,
                gpu_decode: false,
                decode_threads: None,
            });
        }
        // Vector/freeform masks (edit.add_mask): each masked segment needs its baked
        // GRAY alpha PNG as a PARALLEL input so the chain can maskedmerge the region
        // effect. Unlike mattes (baked by a slow sidecar), a mask is rasterized HERE
        // (resvg, ~ms) and cached content-addressed — so it bakes on first render and
        // reuses thereafter. Keyed by the cache path → clips sharing one mask share `-i`.
        let (mw, mh) = (output_w, output_h);
        for seg in edl.segments.iter().filter(|s| {
            // A TRACKED rect/ellipse mask paints its alpha procedurally (geq) — no PNG
            // to bake. Only STATIC (or polygon) masks need a baked shape input here.
            s.mask.as_ref().is_some_and(|m| !mask_uses_geq(m))
                && s.asset.is_some()
                && segment_video_track_visible(project, s)
        }) {
            let m = seg.mask.as_ref().unwrap();
            let alpha_path = mask_alpha_path(project_dir, m, mw, mh);
            let key = mask_input_key(&alpha_path);
            if input_idx.contains_key(&key) {
                continue;
            }
            bake_mask_png_atomic(m, mw, mh, &alpha_path)?;
            input_idx.insert(key, inputs.len());
            inputs.push(GraphInput {
                path: alpha_path,
                image: true, // a single still PNG (looped at the input like other stills)
                proxy_color: None,
                gpu_decode: false,
                decode_threads: None,
            });
        }
        // Power windows (edit.grade_window): each window needs its baked shape-alpha PNG as a
        // PARALLEL input so the chain can alphamerge the GRADED copy into the region. The
        // alpha is rasterized exactly like a mask (resvg, ~ms) and cached content-addressed by
        // the window geometry — identical window shapes (within a clip, across clips) share one
        // `-i`. Windows are STATIC (no geq path), so every window bakes a PNG here.
        for seg in edl.segments.iter().filter(|s| {
            !s.grade_windows.is_empty()
                && s.asset.is_some()
                && segment_video_track_visible(project, s)
        }) {
            for gw in &seg.grade_windows {
                let alpha_path = window_alpha_path(project_dir, &gw.window, mw, mh);
                let key = window_input_key(&alpha_path);
                if input_idx.contains_key(&key) {
                    continue;
                }
                bake_mask_png_atomic(&gw.window.to_mask(), mw, mh, &alpha_path)?;
                input_idx.insert(key, inputs.len());
                inputs.push(GraphInput {
                    path: alpha_path,
                    image: true, // a single still PNG (looped at the input like other stills)
                    proxy_color: None,
                    gpu_decode: false,
                    decode_threads: None,
                });
            }
        }
    }
    Ok((inputs, input_idx))
}
