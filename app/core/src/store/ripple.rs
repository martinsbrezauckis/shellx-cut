use crate::{edit, linked_media, locked_track, CutError, OpEffect, Project, TrackKind};
use serde_json::{json, Value};

pub(super) const KEPT_TRACKS: &str = "_ripple_kept_tracks";
pub(super) const TRIM_PARTNER: &str = "_ripple_trim_partner";

/// Select participation only for a live operation, before its args are recorded.
pub(super) fn record(project: &Project, verb: &str, args: &mut Value) -> Result<(), CutError> {
    if let Some(fields) = args.as_object_mut() {
        fields.remove(KEPT_TRACKS);
        fields.remove(TRIM_PARTNER);
    }
    let delete = verb == "edit.ripple_delete";
    if verb != "edit._ripple_open_gap" && !args["ripple"].as_bool().unwrap_or(delete) {
        return Ok(());
    }

    let mut destinations = Vec::new();
    let mut locked_partner = None;
    let at = match verb {
        "edit.insert" => {
            destinations.extend(args["track"].as_str());
            args["at_ms"].as_u64()
        }
        "edit.move" => {
            destinations.extend(args["to_track"].as_str());
            if project.tracks.iter().any(|track| track.locked) {
                locked_partner = args["clip"]
                    .as_str()
                    .and_then(|clip| {
                        linked_media::resolve_for_ripple(project, clip, verb)
                            .ok()
                            .flatten()
                    })
                    .map(|link| link.track);
            }
            args["at_ms"].as_u64()
        }
        "edit.duplicate" => args["clip"].as_str().and_then(|id| {
            let (track, index) = project.find_clip(id)?;
            destinations.push(track);
            Some(
                project.track(track)?.clips[..=index]
                    .iter()
                    .map(crate::Clip::timeline_duration_ms)
                    .sum(),
            )
        }),
        "edit._ripple_open_gap" => {
            if let Some(tracks) = args["exclude_tracks"].as_array() {
                destinations.extend(tracks.iter().filter_map(Value::as_str));
            }
            args["at_ms"].as_u64()
        }
        "edit.ripple_delete" => {
            destinations.extend(args["track"].as_str());
            args["range_ms"][0].as_u64()
        }
        "edit.trim" => {
            let Some(clip) = args["clip"].as_str() else {
                return Ok(());
            };
            let Some((track, index)) = project.find_clip(clip) else {
                return Ok(());
            };
            destinations.push(track);
            let host = project.track(track).expect("clip track exists");
            let at = host.clips[..index]
                .iter()
                .map(crate::Clip::timeline_duration_ms)
                .sum();
            if args["linked"].as_bool().unwrap_or(true) {
                if let Some(link) = linked_media::resolve_for_ripple(project, clip, verb)? {
                    if !project.track(&link.track).is_some_and(|track| track.locked) {
                        args[TRIM_PARTNER] = json!(link.clip);
                    }
                }
            }
            Some(at)
        }
        _ => None,
    };
    let Some(at) = at else { return Ok(()) };
    let kept: Vec<_> = project
        .tracks
        .iter()
        .filter(|track| {
            track.locked
                && !destinations.contains(&track.id.as_str())
                && (locked_track::ripple_touches(track, at, delete)
                    || locked_partner.as_ref() == Some(&track.id))
        })
        .collect();
    if delete
        && destinations.is_empty()
        && !kept.is_empty()
        && !project
            .tracks
            .iter()
            .any(|track| !track.locked && locked_track::ripple_touches(track, at, true))
    {
        return locked_track::require_unlocked(kept[0]);
    }
    if !kept.is_empty() {
        args[KEPT_TRACKS] = json!(kept.iter().map(|track| &track.id).collect::<Vec<_>>());
    }
    Ok(())
}

pub(super) fn notice(project: &Project, kept_tracks: &[String], out_of_sync: Value) -> OpEffect {
    let labels: Vec<_> = project
        .tracks
        .iter()
        .enumerate()
        .filter_map(|(index, track)| {
            if !kept_tracks.contains(&track.id) {
                return None;
            }
            let count = project.tracks[..index]
                .iter()
                .filter(|other| other.kind == track.kind)
                .count()
                + 1;
            let prefix = match track.kind {
                TrackKind::Video => "V",
                TrackKind::Audio => "A",
                TrackKind::Caption => "C",
            };
            Some(format!("{prefix}{count}"))
        })
        .collect();
    let names = crate::asset_references::bounded_locations(&labels, 400);
    edit::fx(
        None,
        json!({
            "locked_tracks_unchanged": kept_tracks,
            "ripple_notice": format!("Locked tracks stayed in place: {names}."),
            "out_of_sync": out_of_sync,
        }),
    )
}
