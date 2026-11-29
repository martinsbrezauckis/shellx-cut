//! Visual clip edits: geometry, color, matte, and motion.

use super::*;

/// Set (or clear) a clip's overlay geometry (verb `edit.transform`).
/// Normalized values (types.rs ClipTransform): x/y = top-left as a fraction
/// of frame width/height, scale = overlay width as a fraction of frame width
/// (height proportional). Identity (0, 0, 1) CLEARS the transform. Applies
/// to media clips on VIDEO tracks; the renderer reads it for clips on
/// overlay tracks (any video track after the first non-empty one). On the base track the
/// renderer places/scales the clip over black and applies opacity against black.
pub fn transform(
    project: &mut Project,
    clip_id: &str,
    t: crate::types::ClipTransform,
) -> Result<Vec<OpEffect>, CutError> {
    t.validate_shape()?;
    if !(t.scale > 0.0 && t.scale <= 1.0) {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("scale must be in (0, 1], got {}", t.scale),
            "scale is the overlay's width as a fraction of the frame; >1 zoom is out of scope for compositing v1",
        ).with_suggested_action("pass scale above 0 and at most 1 to edit.transform"));
    }
    if !(0.0..=1.0).contains(&t.x) || !(0.0..=1.0).contains(&t.y) {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("x/y must be within [0, 1], got ({}, {})", t.x, t.y),
            "positions are normalized to the frame; partially-offscreen placement is out of scope for compositing v1, so out-of-range x/y are rejected",
        ).with_suggested_action("pass x and y between 0 and 1 to edit.transform so the overlay stays on the frame"));
    }
    if !(0.0..=1.0).contains(&t.opacity) {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("opacity must be within [0, 1], got {}", t.opacity),
            "opacity is the overlay's alpha — 1 = fully opaque, 0 = invisible",
        )
        .with_suggested_action("pass opacity between 0 and 1 to edit.transform"));
    }
    let (track_id, idx) = project
        .find_clip(clip_id)
        .map(|(tr, i)| (tr.to_string(), i))
        .ok_or_else(|| clip_not_found(clip_id))?;
    t.validate_shape_track(project, &track_id)?;
    crate::recording::camera::hand_place(project, clip_id, &t);
    let track = project
        .tracks
        .iter_mut()
        .find(|x| x.id == track_id)
        .unwrap();
    if track.kind != TrackKind::Video {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not on a video track"),
            "transform positions/scales video pixels — audio/caption clips have none",
        )
        .with_suggested_action(
            "select a media clip on a video track from project.state for edit.transform",
        )
        .with_clip(clip_id));
    }
    match &mut track.clips[idx] {
        Clip::Media(c) => {
            let old = c.transform.clone();
            let new = if t.is_identity() { None } else { Some(t) };
            c.transform = new.clone();
            Ok(vec![fx(
                Some(&track_id),
                json!({"clip": clip_id, "old_transform": old, "new_transform": new, "shape": new.as_ref().map(|t| t.shape).unwrap_or_default()}),
            )])
        }
        _ => Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not a media clip"),
            "transform applies to media clips",
        )
        .with_suggested_action("select a video media clip from project.state for edit.transform")
        .with_clip(clip_id)),
    }
}

/// Set (or clear) a clip's SOURCE crop rectangle (verb `edit.crop`). Values are
/// source pixels (types.rs ClipCrop):
/// `crop` is the rectangle of source frame to KEEP. The canonical use is
/// removing a baked-in letterbox/pillarbox detected as the import's
/// `content_bbox` perception fact (an OBS canvas/window mismatch bakes black
/// bands into the source pixels — the editor must crop them off before the
/// frame is conformed, or they ship in the render).
///
/// COMPOSE ORDER: crop happens in SOURCE space, BEFORE conform/transform
/// (render.rs documents + implements this). A crop on the BASE track removes
/// the bands and the conform scale/pads the cropped picture to fill the
/// project frame; a crop on an overlay clip crops the source before the PiP
/// transform places it.
///
/// VALIDATION: when the asset is probed, the crop must lie fully inside the
/// source geometry (x+w ≤ width, y+h ≤ height) — an out-of-bounds crop is a
/// hard error (ffmpeg would clamp silently and the receipt could not reason
/// about it). An identity crop (origin + full source size) CLEARS the crop
/// (stored as None) so the no-op replays byte-identically. Applies to media
/// clips on video tracks only (audio/caption clips have no pixels).
pub fn crop(
    project: &mut Project,
    clip_id: &str,
    rect: crate::types::ClipCrop,
) -> Result<Vec<OpEffect>, CutError> {
    if rect.w == 0 || rect.h == 0 {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("crop w/h must be > 0, got {}x{}", rect.w, rect.h),
            "a zero-size crop would keep no pixels",
        )
        .with_suggested_action("pass positive w and h values to edit.crop for this clip")
        .with_clip(clip_id));
    }
    let (track_id, idx) = project
        .find_clip(clip_id)
        .map(|(tr, i)| (tr.to_string(), i))
        .ok_or_else(|| clip_not_found(clip_id))?;
    if project.track(&track_id).unwrap().kind != TrackKind::Video {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not on a video track"),
            "crop selects source pixels — audio/caption clips have none",
        )
        .with_suggested_action(
            "select a media clip on a video track from project.state for edit.crop",
        )
        .with_clip(clip_id));
    }
    // Look up the source geometry from the clip's asset probe (when probed)
    // to bounds-check and to recognise an identity (full-frame) crop.
    let asset_id = match &project.track(&track_id).unwrap().clips[idx] {
        Clip::Media(c) => c.asset.clone(),
        _ => {
            return Err(CutError::new(
                codes::INVALID_ARGS,
                format!("'{clip_id}' is not a media clip"),
                "crop applies to media clips",
            )
            .with_suggested_action("select a video media clip from project.state for edit.crop")
            .with_clip(clip_id))
        }
    };
    let src_geom: Option<(u32, u32)> = project
        .assets
        .get(&asset_id)
        .and_then(|a| a.probe.as_ref())
        .and_then(|p| {
            let w = p.get("width").and_then(|v| v.as_u64())? as u32;
            let h = p.get("height").and_then(|v| v.as_u64())? as u32;
            Some((w, h))
        });
    if let Some((sw, sh)) = src_geom {
        let out_of_bounds = rect.x.checked_add(rect.w).is_none_or(|right| right > sw)
            || rect.y.checked_add(rect.h).is_none_or(|bottom| bottom > sh);
        if out_of_bounds {
            return Err(CutError::new(
                codes::INVALID_ARGS,
                format!(
                    "crop {}x{}+{}+{} exceeds source geometry {sw}x{sh}",
                    rect.w, rect.h, rect.x, rect.y
                ),
                "the crop rectangle must lie fully inside the source frame",
            )
            .with_clip(clip_id)
            .with_suggested_action(
                "use the asset's content_bbox perception fact, or a sub-rectangle of the source",
            ));
        }
    }
    // Identity crop (full source frame) clears — but only when we KNOW the
    // source size; without a probe an origin crop of any size is kept as-is
    // (we cannot prove it is full-frame, and replay must be deterministic).
    let new = match src_geom {
        Some((sw, sh)) if rect.is_full_frame(sw, sh) => None,
        _ => Some(rect),
    };
    let track = project
        .tracks
        .iter_mut()
        .find(|x| x.id == track_id)
        .unwrap();
    let Clip::Media(c) = &mut track.clips[idx] else {
        unreachable!("media clip confirmed above");
    };
    let old = c.crop.clone();
    c.crop = new.clone();
    Ok(vec![fx(
        Some(&track_id),
        json!({"clip": clip_id, "old_crop": old, "new_crop": new}),
    )])
}

/// Set the color grade on a media clip (verb `edit.grade`). Stores a
/// `ClipGrade` (parametric eq contrast/brightness/saturation/gamma + optional
/// white-balance temperature + optional `.cube` LUT path). An IDENTITY grade
/// clears it to None (renders byte-identical to ungraded — so re-applying the
/// defaults is the "remove grade" gesture). Grade is a color operation on
/// pixels — audio/caption clips are refused. The LUT path (if any) is stored
/// verbatim; its existence/extension is validated at the DISPATCH layer (live
/// only), so replay stays filesystem-independent.
pub fn grade(
    project: &mut Project,
    clip_id: &str,
    grade: crate::types::ClipGrade,
) -> Result<Vec<OpEffect>, CutError> {
    let (track_id, idx) = project
        .find_clip(clip_id)
        .map(|(tr, i)| (tr.to_string(), i))
        .ok_or_else(|| clip_not_found(clip_id))?;
    if project.track(&track_id).unwrap().kind != TrackKind::Video {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not on a video track"),
            "grade is a color operation on video — audio/caption clips have no pixels",
        )
        .with_suggested_action(
            "select a media clip on a video track from project.state for edit.grade",
        )
        .with_clip(clip_id));
    }
    let track = project
        .tracks
        .iter_mut()
        .find(|x| x.id == track_id)
        .unwrap();
    let Clip::Media(c) = &mut track.clips[idx] else {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not a media clip"),
            "grade applies to media clips",
        )
        .with_suggested_action("select a video media clip from project.state for edit.grade")
        .with_clip(clip_id));
    };
    // Identity → None: no filter is emitted and the clip renders byte-identical
    // to ungraded (this is also how a grade is cleared — pass the defaults).
    let new = if grade.is_identity() {
        None
    } else {
        Some(grade)
    };
    let old = c.grade.clone();
    c.grade = new.clone();
    Ok(vec![fx(
        Some(&track_id),
        json!({"clip": clip_id, "old_grade": old, "new_grade": new}),
    )])
}

/// Set a LAYERED color-grade STACK on a media clip (verb `edit.grade_stack`). Stores a
/// `Vec<ClipGrade>` applied IN ORDER by the renderer (layer N grades layer N-1's output)
/// — a serial grading node-stack workflow, vs the single grade `edit.grade`
/// stores. The stack is the AUTHORITY when present: the single `grade` field is cleared
/// (set None) so the renderer reads only the stack.
///
/// Identity layers are dropped (each would emit no filter — exactly as `edit.grade`
/// collapses an identity grade to None), so an empty / all-identity `grades` clears BOTH
/// the stack and the single grade → the clip renders byte-identical to ungraded. A
/// SINGLE non-identity layer is stored as a one-element stack that emits the EXACT same
/// filter chain as the equivalent `edit.grade`, so it renders byte-identical to a plain
/// per-clip grade. Color op on pixels — audio/caption clips are refused. Pure replay
/// (clip fields only; no filesystem/network touch). Any `.cube` LUT path inside a layer
/// is stored verbatim and fenced (existence/extension) at the DISPATCH layer, like
/// `edit.grade`.
pub fn grade_stack(
    project: &mut Project,
    clip_id: &str,
    grades: Vec<crate::types::ClipGrade>,
) -> Result<Vec<OpEffect>, CutError> {
    let (track_id, idx) = project
        .find_clip(clip_id)
        .map(|(tr, i)| (tr.to_string(), i))
        .ok_or_else(|| clip_not_found(clip_id))?;
    if project.track(&track_id).unwrap().kind != TrackKind::Video {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not on a video track"),
            "grade is a color operation on video — audio/caption clips have no pixels",
        )
        .with_suggested_action(
            "select a media clip on a video track from project.state for edit.grade_stack",
        )
        .with_clip(clip_id));
    }
    let track = project
        .tracks
        .iter_mut()
        .find(|x| x.id == track_id)
        .unwrap();
    let Clip::Media(c) = &mut track.clips[idx] else {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not a media clip"),
            "grade applies to media clips",
        )
        .with_suggested_action("select a video media clip from project.state for edit.grade_stack")
        .with_clip(clip_id));
    };
    // Drop identity layers: each emits no filter, so keeping them would only bloat the
    // stored stack. An empty result == the clip is fully ungraded (byte-identical).
    let stack: Vec<crate::types::ClipGrade> =
        grades.into_iter().filter(|g| !g.is_identity()).collect();
    let old_stack = c.grade_stack.clone();
    let old_grade = c.grade.clone();
    c.grade_stack = stack.clone();
    // The stack supersedes the single grade — clear it so the renderer reads ONLY the
    // stack (and an empty stack leaves the clip ungraded, byte-identical to never-graded).
    c.grade = None;
    Ok(vec![fx(
        Some(&track_id),
        json!({
            "clip": clip_id,
            "old_grade": old_grade,
            "old_grade_stack": old_stack,
            "new_grade_stack": stack,
        }),
    )])
}

/// Add a GEOMETRIC POWER WINDOW to a media clip (verb `edit.grade_window`), REMOVE one by
/// index, or CLEAR all windows. A power window grades ONLY a REGION of the frame — the
/// geometric grade-window, the region-scoped-grade gap vs `edit.grade`'s whole-frame look. `window` = a
/// [`crate::types::WindowShape`] region (rect/ellipse/polygon, reusing the `edit.add_mask`
/// geometry vocabulary); `grade` = the SAME [`crate::types::ClipGrade`] params `edit.grade`
/// takes, applied INSIDE the region (outside is untouched).
///
/// APPEND semantics: each call PUSHES one window onto `MediaClip::grade_windows`, so
/// windows STACK (the renderer composites them in order — e.g. warm a face in one window,
/// cool the background in another). `remove_index = Some(i)` removes exactly one window;
/// `window = None` with no removal (verb `enabled:false`) CLEARS every window on the clip
/// (the `edit.add_mask` clear idiom). An IDENTITY grade is refused (a
/// window that grades nothing is a no-op — pass real grade params, or clear). Geometric
/// region only — HSL/luma QUALIFIERS (key by colour) are a documented follow-up.
///
/// v1 renders on the BASE (first) video track (the proven mask-composite path); an
/// overlay-track clip is refused with a clear message (overlay-clip windows are a
/// follow-up). A speed-RAMPED clip is refused (the multi-segment retime conflicts with the
/// region composite, exactly as `edit.add_mask`). Pure replay (clip fields only; no
/// filesystem/network touch).
pub fn grade_window(
    project: &mut Project,
    clip_id: &str,
    window: Option<crate::types::WindowShape>,
    grade: crate::types::ClipGrade,
    remove_index: Option<usize>,
) -> Result<Vec<OpEffect>, CutError> {
    use crate::types::MaskShape;
    let (track_id, idx) = project
        .find_clip(clip_id)
        .map(|(tr, i)| (tr.to_string(), i))
        .ok_or_else(|| clip_not_found(clip_id))?;
    if project.track(&track_id).unwrap().kind != TrackKind::Video {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not on a video track"),
            "a power window is a color operation on video — audio/caption clips have no pixels",
        )
        .with_suggested_action(
            "select a media clip on the base video track from project.state for edit.grade_window",
        )
        .with_clip(clip_id));
    }
    // v1 SCOPE: windows render on the BASE (first) video track — the same proven
    // region-composite path edit.add_mask uses. An overlay clip would render the window
    // as a silent no-op, so refuse it (overlay-clip windows are a follow-up). Clearing
    // Clearing/removing is always allowed (lets you remove windows regardless).
    let base_video = project
        .tracks
        .iter()
        .find(|t| t.kind == TrackKind::Video)
        .map(|t| t.id.as_str());
    if window.is_some() && remove_index.is_some() {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            "a power window append cannot also remove an existing window",
            "adding and removing a grade window are separate changes",
        )
        .with_suggested_action("pass shape and grade settings to add a window, remove_index to remove one, or enabled:false to clear all")
        .with_clip(clip_id));
    }
    if window.is_some() && base_video != Some(track_id.as_str()) {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is on an overlay video track; power windows currently render only on the BASE (first) video track"),
            "grade windows do not render on overlay video tracks",
        )
        .with_suggested_action("move this clip to the base video track, then call edit.grade_window again")
        .with_clip(clip_id));
    }
    // Validate geometry + grade BEFORE mutating (a bad window leaves state untouched).
    if let Some(w) = &window {
        let need = match w.shape {
            MaskShape::Rect => "rect needs 2 points (opposite corners)",
            MaskShape::Ellipse => "ellipse needs 2 points (center, radii)",
            MaskShape::Polygon => "polygon needs at least 3 points (vertices)",
        };
        let ok = match w.shape {
            MaskShape::Rect | MaskShape::Ellipse => w.points.len() == 2,
            MaskShape::Polygon => w.points.len() >= 3,
        };
        if !ok {
            return Err(CutError::new(
                codes::INVALID_ARGS,
                format!(
                    "window shape '{}' has {} points — {need}",
                    w.shape.as_str(),
                    w.points.len()
                ),
                need,
            )
            .with_suggested_action("pass two points for a rect or ellipse, or at least three for a polygon, to edit.grade_window")
            .with_clip(clip_id));
        }
        if w.feather < 0.0 || !w.feather.is_finite() {
            return Err(CutError::new(
                codes::INVALID_ARGS,
                "window feather must be a non-negative fraction of frame height",
                "feather 0 = hard edge; 0.02 ≈ a soft 2%-of-height edge",
            )
            .with_suggested_action("pass a non-negative finite feather value to edit.grade_window, such as 0.02 for a soft edge")
            .with_clip(clip_id));
        }
        // A window with an identity grade composites nothing — refuse it (the renderer
        // would emit no grade filter, so the window would be invisible). Keeps the stored
        // stack meaningful + the no-window render byte-identical.
        if grade.is_identity() {
            return Err(CutError::new(
                codes::INVALID_ARGS,
                "power window grade is identity (nothing to grade inside the region)",
                "the selected grade settings would leave the image unchanged",
            )
            .with_suggested_action("change contrast, brightness, saturation, gamma, temperature_k, or lut in edit.grade_window; use enabled:false to clear")
            .with_clip(clip_id));
        }
    }
    let track = project
        .tracks
        .iter_mut()
        .find(|x| x.id == track_id)
        .unwrap();
    let Clip::Media(c) = &mut track.clips[idx] else {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not a media clip"),
            "power windows apply to media clips",
        )
        .with_suggested_action("select a video media clip on the base track for edit.grade_window")
        .with_clip(clip_id));
    };
    if window.is_some() && c.speed_ramp.is_some() {
        return Err(ramp_conflict(clip_id, "edit.grade_window"));
    }
    let old = c.grade_windows.clone();
    match (remove_index, window) {
        (Some(i), None) => {
            if i >= c.grade_windows.len() {
                return Err(CutError::new(
                    codes::INVALID_ARGS,
                    format!(
                        "power window index {i} is out of range (clip has {} windows)",
                        c.grade_windows.len()
                    ),
                    "this clip has no grade window at that position",
                )
                .with_suggested_action("call project.state for this clip and pass a current zero-based remove_index to edit.grade_window")
                .with_clip(clip_id));
            }
            c.grade_windows.remove(i);
        }
        // Clear ALL windows (enabled:false) — byte-identical to a never-windowed clip.
        (None, None) => c.grade_windows.clear(),
        // APPEND one window — windows stack, composited in order by the renderer.
        (None, Some(w)) => c
            .grade_windows
            .push(crate::types::GradeWindow { window: w, grade }),
        (Some(_), Some(_)) => unreachable!("append/remove conflict was validated above"),
    }
    let new = c.grade_windows.clone();
    Ok(vec![fx(
        Some(&track_id),
        json!({"clip": clip_id, "old_grade_windows": old, "new_grade_windows": new}),
    )])
}

/// Tag (or clear) a media clip's INPUT color space (verb `edit.color_space`). Stores
/// `input_color_space = Some(space)` so the renderer converts the source INTO the
/// project working space (and on to output) before grade/effects; `None` clears the
/// tag (renders byte-identical to an untagged clip — the source is then assumed
/// already in the working space). A color operation on pixels → audio/caption clips
/// are refused. Pure replay (just a clip field) — no filesystem/network touch.
pub fn set_color_space(
    project: &mut Project,
    clip_id: &str,
    input: Option<crate::types::ColorSpace>,
) -> Result<Vec<OpEffect>, CutError> {
    let (track_id, idx) = project
        .find_clip(clip_id)
        .map(|(tr, i)| (tr.to_string(), i))
        .ok_or_else(|| clip_not_found(clip_id))?;
    if project.track(&track_id).unwrap().kind != TrackKind::Video {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not on a video track"),
            "color space tags VIDEO pixels — audio/caption clips have none",
        )
        .with_suggested_action(
            "select a media clip on a video track from project.state for edit.color_space",
        )
        .with_clip(clip_id));
    }
    let track = project
        .tracks
        .iter_mut()
        .find(|x| x.id == track_id)
        .unwrap();
    let Clip::Media(c) = &mut track.clips[idx] else {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not a media clip"),
            "color space applies to media clips",
        )
        .with_suggested_action("select a video media clip from project.state for edit.color_space")
        .with_clip(clip_id));
    };
    let old = c.input_color_space;
    c.input_color_space = input;
    Ok(vec![fx(
        Some(&track_id),
        json!({
            "clip": clip_id,
            "old_input": old.map(|s| s.as_str()),
            "new_input": input.map(|s| s.as_str()),
        }),
    )])
}

/// Set (or clear) a media clip's AI background MATTE (verb `edit.matte`). `matte`
/// = `Some(..)` stores the intent (the renderer composites the baked alpha);
/// `None` clears it (renders byte-identical to un-matted — the "remove background
/// removal" gesture). Matte is a pixel operation on video — audio/caption clips
/// are refused. `mode = remove` reveals a LOWER track, so it is refused on a
/// BASE-track clip (nothing under the canvas) exactly like chroma key; `replace`
/// fills its own background, so it is allowed on any video clip.
///
/// The ALPHA itself is a content-addressed cache artifact baked at the DISPATCH
/// layer (live-only, network) — core only stores the intent, so replay stays
/// pure + filesystem-independent. Returns the op effect (old + new) for the
/// receipt/undo.
pub fn matte(
    project: &mut Project,
    clip_id: &str,
    matte: Option<crate::types::ClipMatte>,
) -> Result<Vec<OpEffect>, CutError> {
    let (track_id, idx) = project
        .find_clip(clip_id)
        .map(|(tr, i)| (tr.to_string(), i))
        .ok_or_else(|| clip_not_found(clip_id))?;
    if project.track(&track_id).unwrap().kind != TrackKind::Video {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not on a video track"),
            "matte cuts the subject out of VIDEO — audio/caption clips have no pixels",
        )
        .with_suggested_action(
            "select a media clip on a video track from project.state for edit.matte",
        )
        .with_clip(clip_id));
    }
    // mode=remove reveals a LOWER track; the base canvas has nothing under it.
    // (replace fills its own bg, so it is allowed on the base.)
    if let Some(m) = &matte {
        if m.mode == crate::types::MatteMode::Remove {
            let is_base = project
                .tracks
                .iter()
                .find(|t| t.kind == TrackKind::Video && !t.clips.is_empty())
                .map(|t| t.id.as_str())
                == Some(track_id.as_str());
            if is_base {
                return Err(CutError::new(
                    codes::INVALID_ARGS,
                    format!("'{clip_id}' needs a layer below it"),
                    "matte remove drops the background to reveal a LOWER track; the base track has nothing under it",
                )
                .with_clip(clip_id)
                .with_suggested_action(
                    "place the background on the base track and this subject clip on a video track ABOVE it, then apply matte remove — or use mode=replace to fill its own background",
                ));
            }
        }
    }
    let track = project
        .tracks
        .iter_mut()
        .find(|x| x.id == track_id)
        .unwrap();
    let Clip::Media(c) = &mut track.clips[idx] else {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not a media clip"),
            "matte applies to media clips",
        )
        .with_suggested_action("select a video media clip from project.state for edit.matte")
        .with_clip(clip_id));
    };
    if c.speed_ramp.is_some() {
        return Err(ramp_conflict(clip_id, "edit.matte"));
    }
    let old = c.matte.clone();
    c.matte = matte.clone();
    Ok(vec![fx(
        Some(&track_id),
        json!({"clip": clip_id, "old_matte": old, "new_matte": matte}),
    )])
}

/// Set a media clip's REVERSE-playback flag (verb `edit.reverse`). When enabled
/// the renderer plays the clip BACKWARD (`reverse` video / `areverse` audio);
/// the timeline duration is UNCHANGED (a reversed N-frame clip is still N
/// frames). Applies to MEDIA clips on a video OR audio track (a caption clip has
/// no frames/samples to reverse). The clip-size RAM fence (reverse buffers the
/// whole clip in memory) lives at the DISPATCH layer (live-only) so replay stays
/// deterministic and filesystem-independent; core just records the flag.
/// Returns the op effect (old + new) for the receipt/undo.
pub fn reverse(
    project: &mut Project,
    clip_id: &str,
    enabled: bool,
) -> Result<Vec<OpEffect>, CutError> {
    let (track_id, idx) = project
        .find_clip(clip_id)
        .map(|(tr, i)| (tr.to_string(), i))
        .ok_or_else(|| clip_not_found(clip_id))?;
    let track = project
        .tracks
        .iter_mut()
        .find(|x| x.id == track_id)
        .unwrap();
    let Clip::Media(c) = &mut track.clips[idx] else {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not a media clip"),
            "reverse applies to media clips (video/audio); captions have nothing to reverse",
        )
        .with_suggested_action(
            "select a video or audio media clip from project.state for edit.reverse",
        )
        .with_clip(clip_id));
    };
    if c.speed_ramp.is_some() {
        return Err(ramp_conflict(clip_id, "edit.reverse"));
    }
    let old = c.reverse;
    c.reverse = enabled;
    Ok(vec![fx(
        Some(&track_id),
        json!({"clip": clip_id, "old_reverse": old, "reverse": enabled}),
    )])
}

/// Set (or clear) a media clip's VIDEO STABILIZATION (verb `edit.stabilize`).
/// enabled:true smooths camera shake (the renderer runs a `vidstabdetect` analysis
/// pre-pass + `vidstabtransform`); enabled:false clears it. `smoothing` is the
/// look-ahead/behind window in FRAMES (clamped 1..=100; higher = steadier but more
/// locked-down). VIDEO-track media clips only (stabilization is a picture
/// operation). CPU-only + the detect pre-pass → opts the timeline out of the GPU
/// fast-track. Returns the op effect (old + new) for the receipt/undo.
pub fn stabilize(
    project: &mut Project,
    clip_id: &str,
    smoothing: f64,
    enabled: bool,
) -> Result<Vec<OpEffect>, CutError> {
    let (track_id, idx) = project
        .find_clip(clip_id)
        .map(|(tr, i)| (tr.to_string(), i))
        .ok_or_else(|| clip_not_found(clip_id))?;
    if project.track(&track_id).unwrap().kind != TrackKind::Video {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not on a video track"),
            "stabilize smooths camera shake in the picture — audio/caption clips have no frame",
        )
        .with_suggested_action(
            "select a media clip on a video track from project.state for edit.stabilize",
        )
        .with_clip(clip_id));
    }
    let track = project
        .tracks
        .iter_mut()
        .find(|x| x.id == track_id)
        .unwrap();
    let Clip::Media(c) = &mut track.clips[idx] else {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not a media clip"),
            "stabilize applies to media clips",
        )
        .with_suggested_action("select a video media clip from project.state for edit.stabilize")
        .with_clip(clip_id));
    };
    if c.speed_ramp.is_some() {
        return Err(ramp_conflict(clip_id, "edit.stabilize"));
    }
    let new = if enabled {
        Some(crate::types::ClipStabilize {
            smoothing: smoothing.clamp(1.0, 100.0),
        })
    } else {
        None
    };
    let old = c.stabilize.clone();
    c.stabilize = new.clone();
    Ok(vec![fx(
        Some(&track_id),
        json!({"clip": clip_id, "old_stabilize": old, "stabilize": new}),
    )])
}

/// Set (or clear) a media clip's FREEZE-FRAME (verb `edit.freeze`). enabled:true
/// HOLDS the single source frame at `at_ms` (offset into the clip's visible
/// range, clamped to the last available frame) for the clip's whole timeline
/// slot; enabled:false clears it. VIDEO-track media clips only (freezing is a
/// picture operation — the audio plays through untouched). The timeline duration
/// is UNCHANGED (the held frame fills the existing slot). Returns the op effect
/// (old + new) for the receipt/undo.
pub fn freeze(
    project: &mut Project,
    clip_id: &str,
    at_ms: u64,
    enabled: bool,
) -> Result<Vec<OpEffect>, CutError> {
    let (track_id, idx) = project
        .find_clip(clip_id)
        .map(|(tr, i)| (tr.to_string(), i))
        .ok_or_else(|| clip_not_found(clip_id))?;
    if project.track(&track_id).unwrap().kind != TrackKind::Video {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not on a video track"),
            "freeze holds a picture frame — audio/caption clips have no frame to hold",
        )
        .with_suggested_action(
            "select a media clip on a video track from project.state for edit.freeze",
        )
        .with_clip(clip_id));
    }
    let track = project
        .tracks
        .iter_mut()
        .find(|x| x.id == track_id)
        .unwrap();
    let Clip::Media(c) = &mut track.clips[idx] else {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not a media clip"),
            "freeze applies to media clips",
        )
        .with_suggested_action("select a video media clip from project.state for edit.freeze")
        .with_clip(clip_id));
    };
    if c.speed_ramp.is_some() {
        return Err(ramp_conflict(clip_id, "edit.freeze"));
    }
    let new = if enabled {
        // Clamp the freeze point into the clip's visible source span so it always
        // names a real frame (the renderer also clamps to the last frame).
        let span = c.src_out_ms.saturating_sub(c.src_in_ms);
        let clamped = at_ms.min(span.saturating_sub(1));
        Some(crate::types::ClipFreeze { at_ms: clamped })
    } else {
        None
    };
    let old = c.freeze.clone();
    c.freeze = new.clone();
    Ok(vec![fx(
        Some(&track_id),
        json!({"clip": clip_id, "old_freeze": old, "freeze": new}),
    )])
}

/// Set (or clear) a media clip's Ken Burns ANIMATION (verb `edit.animate`). The
/// resolved `anim` (from/to zoom + focal centre) is CLAMPED (zoom into [1,10],
/// x/y into [0,1]) and stored; an identity animation (no zoom, centred at both
/// ends) clears it (stored None → byte-identical replay). VIDEO-track media clips
/// only. Returns the op effect (old + new) for the receipt/undo.
pub fn animate(
    project: &mut Project,
    clip_id: &str,
    anim: crate::types::ClipAnimation,
) -> Result<Vec<OpEffect>, CutError> {
    let (track_id, idx) = project
        .find_clip(clip_id)
        .map(|(tr, i)| (tr.to_string(), i))
        .ok_or_else(|| clip_not_found(clip_id))?;
    if project.track(&track_id).unwrap().kind != TrackKind::Video {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not on a video track"),
            "animate pans/zooms the picture — audio/caption clips have no frame",
        )
        .with_suggested_action(
            "select a media clip on a video track from project.state for edit.animate",
        )
        .with_clip(clip_id));
    }
    let track = project
        .tracks
        .iter_mut()
        .find(|x| x.id == track_id)
        .unwrap();
    let Clip::Media(c) = &mut track.clips[idx] else {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' is not a media clip"),
            "animate applies to media clips",
        )
        .with_suggested_action("select a video media clip from project.state for edit.animate")
        .with_clip(clip_id));
    };
    if c.speed_ramp.is_some() {
        return Err(ramp_conflict(clip_id, "edit.animate"));
    }
    // Clamp both ends into valid ranges (belt-and-suspenders over the verb layer;
    // the renderer also clamps). zoom >= 1 (zoompan requires it); x/y are fractions.
    let clamp = |s: &crate::types::AnimState| crate::types::AnimState {
        zoom: s.zoom.clamp(1.0, 10.0),
        x: s.x.clamp(0.0, 1.0),
        y: s.y.clamp(0.0, 1.0),
    };
    let anim = crate::types::ClipAnimation {
        from: clamp(&anim.from),
        to: clamp(&anim.to),
    };
    // Identity (no zoom, centred both ends) → None: emits nothing, byte-identical.
    let new = if anim.is_identity() { None } else { Some(anim) };
    // Mutually exclusive with a SCALE keyframe (both drive the same zoompan; the
    // keyframe channel is the multi-point eased form). Reject a non-clearing animate
    // when scale keyframes exist — the symmetric guard to edit::keyframe's. Clearing
    // (new=None) is always allowed. Keeps the "mutually exclusive" contract honest
    // from both directions, not just relying on the render's scale-takes-precedence.
    if new.is_some()
        && c.keyframes
            .iter()
            .any(|k| k.param == crate::types::KfParam::Scale)
    {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            format!("'{clip_id}' already has a scale keyframe track; edit.animate and scale keyframes are mutually exclusive (the keyframe channel is the multi-point eased form)"),
            "scale keyframes and edit.animate both control this clip's zoom",
        )
        .with_suggested_action("clear the scale keyframes with edit.keyframe {clip, param:'scale', points:[]}, then call edit.animate")
        .with_clip(clip_id));
    }
    let old = c.animation.clone();
    c.animation = new.clone();
    Ok(vec![fx(
        Some(&track_id),
        json!({"clip": clip_id, "old_animation": old, "animation": new}),
    )])
}
