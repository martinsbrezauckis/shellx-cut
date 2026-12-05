//! Durable recording provenance and replay-only take edits. No recorder dependency.
use crate::{
    error::{codes, CutError},
    types::{Asset, Clip, Project},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
pub(crate) mod camera;
pub use camera::camera_look_for_clip;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoomOrigin {
    Auto,
    Manual,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoomSegment {
    pub id: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub scale: f64,
    pub cx: f64,
    pub cy: f64,
    pub ramp_in_ms: u64,
    pub ramp_out_ms: u64,
    pub origin: ZoomOrigin,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraLook {
    pub transform: crate::types::ClipTransform,
    pub keyframes: Vec<crate::types::Keyframe>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordingTake {
    pub id: String,
    pub capture_folder: String,
    pub source: String,
    pub events: String,
    pub pending_plan: String,
    pub applied_plan: String,
    /// Complete file checks for recording members. Each key is the member
    /// path named by the take or its plan; copying verifies the claim again.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub member_sha256: BTreeMap<String, String>,
    pub clip_ids: Vec<String>,
    pub asset: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_artifact: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_clip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_asset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_look: Option<CameraLook>,
    pub segments: Vec<ZoomSegment>,
}

impl RecordingTake {
    pub fn stale(&self) -> bool {
        self.pending_plan != self.applied_plan
    }
    /// Asset identity also finds split halves, copies, and nested clips. Explicit
    /// ids alone would lose newly allocated split ids. Replaced clips detach.
    pub fn owns(&self, clip: &crate::types::MediaClip) -> bool {
        clip.asset == self.asset
    }
}

pub fn take_for_clip<'a>(project: &'a Project, clip: &str) -> Option<&'a RecordingTake> {
    let (track, index) = project.find_clip(clip)?;
    let Clip::Media(media) = &project.track(track)?.clips[index] else {
        return None;
    };
    project.recordings.iter().find(|take| take.owns(media))
}

fn bad(message: &str) -> CutError {
    let action = match message {
        "camera clip is missing" | "camera must be media" => {
            "call project.state to find the recording's camera media clip, then retry screen_record.camera_reset or screen_record.make_editable on that recording"
        }
        "take id and asset must be unique" => {
            "reopen the original recording clip in Edit and call screen_record.make_editable again; report this if it repeats"
        }
        "take asset is missing" => {
            "restore the recording asset shown in project.state before calling screen_record.make_editable again"
        }
        "take clip is missing" | "take clip must be media" | "take clip does not play the recording asset" => {
            "choose the original recording media clip in project.state, then call screen_record.make_editable again"
        }
        "pending plan is missing" => {
            "call screen_record.zoom_list for this clip, set its zooms again, then call screen_record.take_refresh"
        }
        "take is missing" => {
            "call screen_record.zoom_list for the original recording clip, then retry its edit"
        }
        "take changed while the video was being updated" => {
            "call screen_record.take_refresh again to update the current zoom and camera plan"
        }
        "asset id is missing" | "asset id already exists" => {
            "call project.state to inspect the recording asset, then retry screen_record.take_refresh"
        }
        "zoom ids must be unique and segments ordered without overlap" => {
            "call screen_record.zoom_list, then set unique zoom ids and non-overlapping time ranges"
        }
        "invalid zoom scale or ramps" => {
            "set each zoom scale between 1 and 8 and keep its ramp times within the zoom span"
        }
        "zoom target is outside the frame" => {
            "move the zoom center inside the frame before calling screen_record.zoom_set"
        }
        "unsupported recording operation" => {
            "report this unsupported recording edit and keep the saved project unchanged"
        }
        _ => "inspect project.state for the recording and report this failed recording edit",
    };
    CutError::new(codes::INVALID_ARGS, "invalid recording edit", message)
        .with_suggested_action(action)
}

/// The history operations this module applies (the store dispatches them here).
pub(crate) fn is_op(verb: &str) -> bool {
    matches!(
        verb,
        "screen_record.take_link"
            | "screen_record.make_editable"
            | "screen_record.zoom_set"
            | "screen_record.take_refresh"
            | "screen_record.camera_reset"
    )
}

pub(crate) fn apply(project: &mut Project, verb: &str, args: &Value) -> Result<(), CutError> {
    crate::locked_track::guard_recording(project, verb, args)?;
    apply_inner(project, verb, args, true)
}

/// Describe a reset using the same transform effect fields as edit.transform,
/// plus the replaced keyframes. Recording provenance ops retain their effects.
pub(crate) fn effects(
    before: &Project,
    after: &Project,
    verb: &str,
    args: &Value,
) -> Vec<crate::OpEffect> {
    if verb == "screen_record.make_editable" {
        let Some(cam_id) = args["recording"]["camera_clip"].as_str() else {
            return vec![];
        };
        let (Some((after_track, after_idx)), Some((before_track, before_idx))) =
            (after.find_clip(cam_id), before.find_clip(cam_id))
        else {
            return vec![];
        };
        let (Some(after_tr), Some(before_tr)) =
            (after.track(after_track), before.track(before_track))
        else {
            return vec![];
        };
        let (Some(Clip::Media(new)), Some(Clip::Media(old))) = (
            after_tr.clips.get(after_idx),
            before_tr.clips.get(before_idx),
        ) else {
            return vec![];
        };
        return vec![crate::OpEffect {
            track: Some(after_track.to_owned()),
            detail: serde_json::json!({
                "clip": cam_id,
                "old_visible": before_tr.visible,
                "visible": after_tr.visible,
                "old_transform": old.transform,
                "new_transform": new.transform,
                "old_keyframes": old.keyframes,
                "keyframes": new.keyframes,
            })
            .as_object()
            .unwrap()
            .clone(),
        }];
    }
    if verb != "screen_record.camera_reset" {
        return vec![];
    }
    // Called only after apply succeeded on a clone, so both camera slices
    // exist; an effect is a description, so anything unexpected records none.
    let Some(clip) = args["clip"].as_str() else {
        return vec![];
    };
    let (Some((track, index)), Some((old_track, old_index))) =
        (after.find_clip(clip), before.find_clip(clip))
    else {
        return vec![];
    };
    let (Some(Clip::Media(new)), Some(Clip::Media(old))) = (
        after.track(track).and_then(|t| t.clips.get(index)),
        before.track(old_track).and_then(|t| t.clips.get(old_index)),
    ) else {
        return vec![];
    };
    vec![crate::OpEffect {
        track: Some(track.to_owned()),
        detail: serde_json::json!({"clip":clip,"old_transform":old.transform,"new_transform":new.transform,
            "shape":new.transform.as_ref().map(|t| t.shape).unwrap_or_default(),
            "old_keyframes":old.keyframes,"keyframes":new.keyframes})
            .as_object().unwrap().clone(),
    }]
}

// Existing durable journals may contain the former unrestricted camera look.
// Only materialization of those saved ops uses this route.
pub(crate) fn apply_saved(project: &mut Project, verb: &str, args: &Value) -> Result<(), CutError> {
    apply_inner(project, verb, args, false)
}

fn apply_inner(
    project: &mut Project,
    verb: &str,
    args: &Value,
    enforce_bound: bool,
) -> Result<(), CutError> {
    match verb {
        "screen_record.camera_reset" => {
            let clip = args["clip"]
                .as_str()
                .ok_or_else(|| bad("camera clip is missing"))?;
            let look = if enforce_bound {
                camera_look_for_clip(project, clip)?
            } else {
                camera::camera_look_for_clip_legacy(project, clip)?
            };
            let (track, index) = project
                .find_clip(clip)
                .ok_or_else(|| bad("camera clip is missing"))?;
            let track = track.to_owned();
            let Clip::Media(media) = &mut project.track_mut(&track).unwrap().clips[index] else {
                return Err(bad("camera must be media"));
            };
            media.transform = Some(look.transform);
            media.keyframes = look.keyframes;
        }
        "screen_record.take_link" => {
            let take: RecordingTake = serde_json::from_value(args["recording"].clone())?;
            if take.id.is_empty()
                || project.recordings.iter().any(|t| {
                    t.id == take.id
                        || t.asset == take.asset
                        || (take.camera_look.is_some()
                            && take.camera_asset.is_some()
                            && t.camera_asset == take.camera_asset)
                })
            {
                return Err(bad("take id and asset must be unique"));
            }
            if !project.assets.contains_key(&take.asset) {
                return Err(bad("take asset is missing"));
            }
            validate_segments(&take.segments)?;
            if enforce_bound {
                camera::validate_take_camera(project, &take)?;
            } else {
                camera::validate_take_camera_legacy(project, &take)?;
            }
            project.recordings.push(take);
        }
        "screen_record.make_editable" => {
            let take: RecordingTake = serde_json::from_value(args["recording"].clone())?;
            if take.id.is_empty()
                || take.clip_ids.is_empty()
                || project.recordings.iter().any(|t| {
                    t.id == take.id
                        || t.asset == take.asset
                        || (take.camera_look.is_some()
                            && take.camera_asset.is_some()
                            && t.camera_asset == take.camera_asset)
                })
            {
                return Err(bad("take id and asset must be unique"));
            }
            if !project.assets.contains_key(&take.asset) {
                return Err(bad("take asset is missing"));
            }
            for id in &take.clip_ids {
                let Some((track, index)) = project.find_clip(id) else {
                    return Err(bad("take clip is missing"));
                };
                let Clip::Media(media) = &project.track(track).unwrap().clips[index] else {
                    return Err(bad("take clip must be media"));
                };
                if media.asset != take.asset {
                    return Err(bad("take clip does not play the recording asset"));
                }
            }
            validate_segments(&take.segments)?;
            if enforce_bound {
                camera::validate_take_camera(project, &take)?;
            } else {
                camera::validate_take_camera_legacy(project, &take)?;
            }
            let camera_clip = take.camera_clip.clone();
            let has_camera_look = take.camera_look.is_some();
            project.recordings.push(take);
            if has_camera_look {
                if let Some(cam_id) = camera_clip.as_deref() {
                    let look = if enforce_bound {
                        camera_look_for_clip(project, cam_id)?
                    } else {
                        camera::camera_look_for_clip_legacy(project, cam_id)?
                    };
                    let (cam_track, cam_idx) = project
                        .find_clip(cam_id)
                        .ok_or_else(|| bad("camera clip is missing"))?;
                    let cam_track = cam_track.to_owned();
                    let tr = project.track_mut(&cam_track).unwrap();
                    tr.visible = true;
                    let Clip::Media(media) = &mut tr.clips[cam_idx] else {
                        return Err(bad("camera must be media"));
                    };
                    media.transform = Some(look.transform);
                    media.keyframes = look.keyframes;
                }
            }
        }
        "screen_record.zoom_set" => {
            let segments: Vec<ZoomSegment> = serde_json::from_value(args["segments"].clone())?;
            validate_segments(&segments)?;
            let plan = args["pending_plan"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| bad("pending plan is missing"))?;
            let take = project
                .recordings
                .iter_mut()
                .find(|t| Some(t.id.as_str()) == args["take"].as_str())
                .ok_or_else(|| bad("take is missing"))?;
            take.segments = segments;
            take.pending_plan = plan.into();
            if let Some(digest) = args["pending_plan_sha256"].as_str() {
                if !crate::store::is_exact_sha256(digest) {
                    return Err(bad("pending plan has no complete file check"));
                }
                take.member_sha256.insert(plan.into(), digest.into());
            }
        }
        "screen_record.take_refresh" => {
            let id = args["take"]
                .as_str()
                .ok_or_else(|| bad("take is missing"))?;
            let index = project
                .recordings
                .iter()
                .position(|t| t.id == id)
                .ok_or_else(|| bad("take is missing"))?;
            let old = project.recordings[index].asset.clone();
            if args["applied_plan"].as_str()
                != Some(project.recordings[index].pending_plan.as_str())
            {
                return Err(bad("take changed while the video was being updated"));
            }
            let asset: Asset = serde_json::from_value(args["asset"].clone())?;
            let asset_id = args["asset_id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| bad("asset id is missing"))?;
            if project.assets.get(asset_id).is_some_and(|a| a != &asset) {
                return Err(bad("asset id already exists"));
            }
            project.assets.insert(asset_id.into(), asset);
            fn swap(tracks: &mut [crate::types::Track], old: &str, new: &str) {
                for track in tracks {
                    for clip in &mut track.clips {
                        if let Clip::Media(m) = clip {
                            if m.asset == old {
                                m.asset = new.into();
                            }
                        }
                    }
                }
            }
            swap(&mut project.tracks, &old, asset_id);
            for nest in &mut project.nests {
                swap(&mut nest.tracks, &old, asset_id);
            }
            for sequence in &mut project.sequences {
                swap(&mut sequence.tracks, &old, asset_id);
                for nest in &mut sequence.nests {
                    swap(&mut nest.tracks, &old, asset_id);
                }
            }
            project.recordings[index].asset = asset_id.into();
            project.recordings[index].applied_plan = project.recordings[index].pending_plan.clone();
        }
        _ => return Err(bad("unsupported recording operation")),
    }
    Ok(())
}

pub fn validate_segments(segments: &[ZoomSegment]) -> Result<(), CutError> {
    let mut end = 0;
    let mut ids = std::collections::BTreeSet::new();
    for s in segments {
        if s.id.is_empty() || !ids.insert(&s.id) || s.start_ms < end || s.start_ms >= s.end_ms {
            return Err(bad(
                "zoom ids must be unique and segments ordered without overlap",
            ));
        }
        let length = s.end_ms - s.start_ms;
        if !s.scale.is_finite()
            || !(1.0..=8.0).contains(&s.scale)
            || s.ramp_in_ms > length
            || s.ramp_out_ms > length - s.ramp_in_ms
        {
            return Err(bad("invalid zoom scale or ramps"));
        }
        let half = 0.5 / s.scale;
        if !s.cx.is_finite()
            || !s.cy.is_finite()
            || !(half..=1.0 - half).contains(&s.cx)
            || !(half..=1.0 - half).contains(&s.cy)
        {
            return Err(bad("zoom target is outside the frame"));
        }
        end = s.end_ms;
    }
    Ok(())
}
