//! Check sibling tracks before a ripple can change the target.
use crate::{
    error::{codes, CutError},
    Clip, Project, TrackKind,
};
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
        // Single-track deletes affect only the selected track, not siblings.
        if let Some(target) = args["track"].as_str() {
            excluded.extend(
                project
                    .tracks
                    .iter()
                    .filter(|t| t.id != target)
                    .map(|t| t.id.as_str()),
            );
        }
    }
    guard_linked(
        project,
        at,
        if is_delete {
            args["track"].as_str()
        } else {
            None
        },
    )?;
    let locked: Vec<_> = project
        .tracks
        .iter()
        .filter(|track| {
            track.locked && !excluded.contains(&track.id.as_str()) && touches(track, at, is_delete)
        })
        .collect();
    if !locked.is_empty() {
        let locations: Vec<_> = locked
            .iter()
            .map(|track| format!("'{}'", crate::error::refusal_value(&track.id, 80)))
            .collect();
        let names = crate::asset_references::bounded_locations(&locations, 450);
        let action_items: Vec<_> = locked
            .iter()
            .map(|track| {
                let display = crate::error::refusal_value(&track.id, 80);
                if display == track.id {
                    format!(
                        "edit.track_lock with {{track:{}, on:false}}",
                        serde_json::to_string(&display).expect("track id serializes")
                    )
                } else {
                    "edit.track_lock with the full track id from project.state and on:false"
                        .to_owned()
                }
            })
            .collect();
        let actions = crate::asset_references::bounded_locations(&action_items, 400);
        let cause = if locked.len() == 1 {
            format!("Track {names} is locked and this ripple would change its content.")
        } else {
            format!("Tracks {names} are locked and this ripple would change their content.")
        };
        return Err(CutError::new(codes::GUARDRAIL, "Track is locked", cause)
            .with_suggested_action(format!(
                "To unlock the track, call {actions}, or run the command without ripple."
            )));
    }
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

fn touches(track: &crate::Track, at: u64, is_delete: bool) -> bool {
    if track.kind == TrackKind::Caption {
        return track
            .clips
            .iter()
            .any(|clip| matches!(clip, Clip::Caption(c) if (c.range_ms[1] > at || (!is_delete && c.range_ms[1] == at))));
    }
    matches!(track.kind, TrackKind::Video | TrackKind::Audio)
        && (track.duration_ms() > at
            || (is_delete && track.gain_windows.iter().any(|w| w.range_ms[1] > at)))
}

// Use the same exact source and timeline match as linked editing.
fn guard_linked(project: &Project, at: u64, only_track: Option<&str>) -> Result<(), CutError> {
    if !project.tracks.iter().any(|track| track.locked) {
        return Ok(());
    }
    let edl = crate::edl_from_project(project);
    let span_for = |id: &str| {
        let mut segments = edl
            .segments
            .iter()
            .filter(|s| s.clip_id.as_deref() == Some(id));
        let first = segments.next()?;
        Some(segments.fold(
            (first.timeline_in_ms, first.timeline_out_ms),
            |(start, end), s| (start.min(s.timeline_in_ms), end.max(s.timeline_out_ms)),
        ))
    };
    for track in project.tracks.iter().filter(|t| {
        !t.locked
            && only_track.is_none_or(|id| t.id == id)
            && matches!(t.kind, TrackKind::Video | TrackKind::Audio)
    }) {
        let mut start = 0u64;
        for clip in &track.clips {
            let end = start.saturating_add(clip.timeline_duration_ms());
            if end > at {
                if let Clip::Media(media) = clip {
                    let opposite = if track.kind == TrackKind::Video {
                        TrackKind::Audio
                    } else {
                        TrackKind::Video
                    };
                    for locked in project
                        .tracks
                        .iter()
                        .filter(|t| t.locked && t.kind == opposite)
                    {
                        for other in &locked.clips {
                            if let Clip::Media(partner) = other {
                                let span = span_for(&media.id);
                                if span.is_some()
                                    && span == span_for(&partner.id)
                                    && media.asset == partner.asset
                                    && media.src_in_ms == partner.src_in_ms
                                    && media.src_out_ms == partner.src_out_ms
                                {
                                    let display = crate::error::refusal_value(&locked.id, 80);
                                    let action = if display == locked.id {
                                        format!("To unlock the track, call edit.track_lock with {{track:{}, on:false}}, or run the command without ripple.", serde_json::to_string(&display).expect("track id serializes"))
                                    } else {
                                        "Find the track in project.state and call edit.track_lock with its full id and on:false, or run the command without ripple.".to_owned()
                                    };
                                    return Err(CutError::new(codes::GUARDRAIL, "Linked clips would be separated", format!("Track '{}' is locked and the linked clips on tracks '{}' and '{}' would no longer stay together.", crate::error::refusal_value(&locked.id, 80), crate::error::refusal_value(&track.id, 80), crate::error::refusal_value(&locked.id, 80)))
                                        .with_clip(&media.id)
                                        .with_suggested_action(action));
                                }
                            }
                        }
                    }
                }
            }
            start = end;
        }
    }
    Ok(())
}
