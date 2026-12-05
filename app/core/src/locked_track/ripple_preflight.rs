//! Check sibling tracks before a ripple can change the target.
use crate::{Clip, CutError, Project, TrackKind};
use serde_json::Value;

pub(super) fn guard(project: &Project, verb: &str, args: &Value) -> Result<(), CutError> {
    let is_delete = verb == "edit.ripple_delete";
    let is_lowered = verb == "edit._ripple_open_gap";
    if !is_lowered && !args["ripple"].as_bool().unwrap_or(is_delete) {
        return Ok(());
    }
    let mut excluded = Vec::new();
    let at = match verb {
        "edit.insert" => {
            excluded.extend(args["track"].as_str());
            args["at_ms"].as_u64()
        }
        "edit.move" => {
            excluded.extend(args["to_track"].as_str());
            args["at_ms"].as_u64()
        }
        "edit.duplicate" => args["clip"].as_str().and_then(|id| {
            let (track_id, index) = project.find_clip(id)?;
            let track = project.track(track_id)?;
            excluded.push(track_id);
            Some(
                track.clips[..=index]
                    .iter()
                    .map(Clip::timeline_duration_ms)
                    .sum(),
            )
        }),
        "edit._ripple_open_gap" => {
            if let Some(tracks) = args["exclude_tracks"].as_array() {
                excluded.extend(tracks.iter().filter_map(Value::as_str));
            }
            args["at_ms"].as_u64()
        }
        "edit.ripple_delete" => args["range_ms"][0].as_u64(),
        _ => None,
    };
    let Some(at) = at else {
        return Ok(());
    };
    if is_delete {
        return Ok(());
    }
    for track in project.tracks.iter().filter(|track| {
        !track.locked
            && !excluded.contains(&track.id.as_str())
            && matches!(track.kind, TrackKind::Video | TrackKind::Audio)
    }) {
        let mut cursor = 0u64;
        for clip in &track.clips {
            let end = cursor.saturating_add(clip.timeline_duration_ms());
            if cursor < at && at < end {
                if let Clip::Media(media) = clip {
                    if media.speed_ramp.is_some() {
                        let mut error =
                            crate::edit::ramp_conflict(&media.id, "split at this position");
                        error.suggested_action =
                            Some("Clear the speed ramp first, then try the edit again.".into());
                        return Err(error);
                    }
                }
            }
            cursor = end;
        }
    }
    Ok(())
}
