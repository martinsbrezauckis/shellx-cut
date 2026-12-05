//! Refusals for edits and placements on a locked track.
use crate::{
    error::{codes, CutError},
    Project, Track,
};
use serde_json::Value;

#[cfg(test)]
mod classification_fixture_tests;
#[cfg(test)]
mod classification_tests;
mod ripple_preflight;
mod snapshot;

/// Refuse edits or placements on the given locked track.
pub fn require_unlocked(track: &Track) -> Result<(), CutError> {
    if !track.locked {
        return Ok(());
    }
    let id = crate::error::refusal_value(&track.id, 80);
    let action = if id == track.id {
        let quoted = serde_json::to_string(&id).expect("track id serializes");
        format!("Call edit.track_lock with {{track:{quoted}, on:false}}, or choose a clip on another track.")
    } else {
        "Find the track in project.state and call edit.track_lock with its full id and on:false, or choose another track.".to_owned()
    };
    Err(CutError::new(
        codes::CONFLICT,
        "Track is locked",
        format!("Track '{id}' is locked."),
    )
    .with_suggested_action(action))
}

/// Transcript cleanup promises a cut across the whole timeline. Refuse before
/// the first cut if a locked track would make that cleanup incomplete.
pub fn guard_transcript_ripple(project: &Project, at_ms: u64) -> Result<(), CutError> {
    for track in project
        .tracks
        .iter()
        .filter(|track| track.locked && ripple_touches(track, at_ms, true))
    {
        require_unlocked(track).map_err(|mut error| {
            error.code = codes::GUARDRAIL.into();
            error
        })?;
    }
    Ok(())
}

pub(crate) fn ripple_touches(track: &Track, at: u64, delete: bool) -> bool {
    track.duration_ms() > at
        || (track.kind == crate::TrackKind::Caption
            && !delete
            && track
                .clips
                .iter()
                .any(|clip| matches!(clip, crate::Clip::Caption(c) if c.range_ms[1] == at)))
        || (delete
            && track
                .gain_windows
                .iter()
                .any(|window| window.range_ms[1] > at))
}

fn track_id(project: &Project, id: &str) -> Result<(), CutError> {
    if let Some(track) = project.track(id) {
        require_unlocked(track)?;
    }
    Ok(())
}

pub(crate) fn clip_id(project: &Project, id: &str) -> Result<(), CutError> {
    if let Some(track) = project
        .tracks
        .iter()
        .find(|t| t.clips.iter().any(|c| c.id() == Some(id)))
    {
        require_unlocked(track)?;
    }
    Ok(())
}

/// Validate direct edit targets before mutating a live project. History replay
/// calls the pinned dispatcher directly and is deliberately unaffected. Direct
/// `cut_core::edit` functions are internal primitives; live dispatch is the authority.
pub(crate) fn guard(project: &Project, verb: &str, args: &Value) -> Result<(), CutError> {
    ripple_preflight::guard(project, verb, args)?;
    let clip_verbs = [
        "edit.trim",
        "edit.slip",
        "edit.slide_edit",
        "edit.move",
        "edit.duplicate",
        "edit.replace",
        "edit.fade",
        "edit.keyframe",
        "edit.grade_window",
        "edit.speed",
        "edit.speed_ramp",
        "edit.grade",
        "edit.grade_stack",
        "edit.color_space",
        "edit.effect",
        "edit.reverse",
        "edit.stabilize",
        "edit.freeze",
        "edit.animate",
        "edit.add_mask",
        "edit.redact",
        "edit.transform",
        "edit.crop",
        "edit.matte",
        "edit.set_asset",
        "edit._set_clip_markers",
        "captions.set_text",
        "captions.set_range",
        "edit.gain",
        "edit.eq",
        "edit.mute_range",
    ];
    if clip_verbs.contains(&verb) {
        if let Some(id) = args.get("clip").and_then(Value::as_str) {
            clip_id(project, id)?;
        }
    }
    if verb == "edit.nest" {
        if let Some(clips) = args.get("clips").and_then(Value::as_array) {
            for id in clips.iter().filter_map(Value::as_str) {
                clip_id(project, id)?;
            }
        }
    }
    if [
        "edit.split",
        "edit.roll",
        "edit.crossfade",
        "edit.insert",
        "edit.fit_to_fill",
        "edit.remove_track",
        "edit.fade",
        "edit.gain",
        "edit.duck",
    ]
    .contains(&verb)
    {
        let key = if verb == "edit.duck" {
            "music_track"
        } else {
            "track"
        };
        if let Some(id) = args.get(key).and_then(Value::as_str) {
            track_id(project, id)?;
        }
    }
    if verb == "edit.ripple_delete" && args["ripple"].as_bool().unwrap_or(true) {
        if let Some(id) = args["track"].as_str() {
            track_id(project, id)?;
        }
    }
    if verb == "edit.ripple_delete"
        && args["ripple"].as_bool() == Some(false)
        && project.tracks.iter().any(|track| track.locked)
    {
        let mut preview = project.clone();
        if crate::store::apply_edit_verb_pinned(&mut preview, verb, args, None).is_ok() {
            for track in project.tracks.iter().filter(|track| track.locked) {
                if preview.track(&track.id).map(|next| &next.clips) != Some(&track.clips) {
                    require_unlocked(track)?;
                }
            }
        }
    }
    if verb == "edit.move" {
        if let Some(id) = args.get("to_track").and_then(Value::as_str) {
            track_id(project, id)?;
        }
    }
    if verb == "edit.overwrite" {
        for key in ["video_track", "audio_track"] {
            if let Some(id) = args.get(key).and_then(Value::as_str) {
                track_id(project, id)?;
            }
        }
    }
    if verb == "edit._set_timeline" {
        snapshot::guard(project, args)?;
    }

    Ok(())
}

/// Check recording clip edits before preparing their output.
pub fn guard_recording(project: &Project, verb: &str, args: &Value) -> Result<(), CutError> {
    if verb == "screen_record.camera_reset" {
        if let Some(id) = args.get("clip").and_then(Value::as_str) {
            clip_id(project, id)?;
        }
    }
    if verb == "screen_record.make_editable" && !args["recording"]["camera_look"].is_null() {
        if let Some(id) = args["recording"]["camera_clip"].as_str() {
            clip_id(project, id)?;
        }
    }
    if matches!(
        verb,
        "screen_record.take_refresh" | "screen_record.zoom_set"
    ) {
        if let Some(take) = project
            .recordings
            .iter()
            .find(|take| Some(take.id.as_str()) == args["take"].as_str())
        {
            let tracks = project
                .tracks
                .iter()
                .chain(project.nests.iter().flat_map(|nest| nest.tracks.iter()))
                .chain(
                    project
                        .sequences
                        .iter()
                        .flat_map(|sequence| sequence.tracks.iter()),
                )
                .chain(
                    project
                        .sequences
                        .iter()
                        .flat_map(|sequence| sequence.nests.iter())
                        .flat_map(|nest| nest.tracks.iter()),
                );
            for track in tracks {
                if track.clips.iter().any(
                    |clip| matches!(clip, crate::Clip::Media(media) if media.asset == take.asset),
                ) {
                    require_unlocked(track)?;
                }
            }
        }
    }
    Ok(())
}
