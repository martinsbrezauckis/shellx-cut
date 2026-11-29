//! Protect track contents and lock state when replacing a timeline.
use crate::{error::CutError, Clip, Nest, Project, Track};
use serde_json::Value;

fn refuse_lock_change(track: &Track) -> Result<(), CutError> {
    let id = crate::error::refusal_value(&track.id, 80);
    Err(CutError::new(
        crate::error::codes::CONFLICT,
        "Track lock cannot be changed by replacing the timeline",
        format!("Replacing the timeline would lock track '{id}'."),
    )
    .with_suggested_action("Create or restore the track unlocked, then use edit.track_lock with its full track id and on:true."))
}

fn tracks(before: &[Track], after: &[Track]) -> Result<(), CutError> {
    for (position, track) in before.iter().enumerate().filter(|(_, track)| track.locked) {
        // Compare by position, including the id: received projects can contain
        // duplicate ids, so looking up the first id is not a safe comparison.
        if after
            .get(position)
            .and_then(|next| serde_json::to_value(next).ok())
            != serde_json::to_value(track).ok()
        {
            return super::require_unlocked(track);
        }
    }
    for (position, track) in after.iter().enumerate().filter(|(_, track)| track.locked) {
        if !before
            .get(position)
            .is_some_and(|old| old.locked && old.id == track.id)
        {
            return refuse_lock_change(track);
        }
    }
    Ok(())
}

pub(super) fn guard(project: &Project, args: &Value) -> Result<(), CutError> {
    if let Some(value) = args.get("tracks") {
        if let Ok(next) = serde_json::from_value::<Vec<Track>>(value.clone()) {
            tracks(&project.tracks, &next)?;
        }
    }
    if let Some(value) = args.get("nests") {
        if let Ok(next) = serde_json::from_value::<Vec<Nest>>(value.clone()) {
            for (index, nest) in project.nests.iter().enumerate() {
                let occurrence = project.nests[..index]
                    .iter()
                    .filter(|old| old.id == nest.id)
                    .count();
                let matching = next
                    .iter()
                    .filter(|candidate| candidate.id == nest.id)
                    .nth(occurrence);
                tracks(
                    &nest.tracks,
                    matching.map_or(&[][..], |candidate| candidate.tracks.as_slice()),
                )?;
            }
            for (index, nest) in next.iter().enumerate() {
                let occurrence = next[..index].iter().filter(|old| old.id == nest.id).count();
                if project
                    .nests
                    .iter()
                    .filter(|old| old.id == nest.id)
                    .nth(occurrence)
                    .is_none()
                {
                    tracks(&[], &nest.tracks)?;
                }
            }
        }
    }
    if let Some(styles) = args.get("caption_styles").and_then(Value::as_object) {
        for track in project
            .tracks
            .iter()
            .chain(project.nests.iter().flat_map(|n| &n.tracks))
            .filter(|t| t.locked)
        {
            for clip in &track.clips {
                if let Clip::Caption(caption) = clip {
                    let style = caption.style_ref.as_deref().unwrap_or("Default");
                    let before = project
                        .caption_styles
                        .get(style)
                        .and_then(|v| serde_json::to_value(v).ok());
                    if before.as_ref() != styles.get(style) {
                        return super::require_unlocked(track);
                    }
                }
            }
        }
    }
    Ok(())
}
