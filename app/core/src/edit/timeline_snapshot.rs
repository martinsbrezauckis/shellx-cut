//! Validate imported/replayed timeline snapshots before mutating project state.

use std::collections::{BTreeMap, HashSet};

use crate::error::{codes, CutError};
use crate::recording::RecordingTake;
use crate::types::{
    is_valid_blend_mode, is_valid_chroma_color, is_valid_transition, Adjustment, Asset,
    CaptionStyle, Clip, ClipEffect, Marker, MatteBg, MediaClip, Nest, Project, Sequence, Track,
    TrackKind, TranscriptIgnore,
};

pub(crate) fn apply_set_timeline(
    project: &mut Project,
    args: &serde_json::Value,
) -> Result<(), CutError> {
    #[derive(serde::Deserialize)]
    struct Snapshot {
        tracks: Vec<Track>,
        markers: Vec<Marker>,
        #[serde(default)]
        caption_styles: Option<BTreeMap<String, CaptionStyle>>,
        #[serde(default)]
        adjustments: Option<Vec<Adjustment>>,
        #[serde(default)]
        nests: Option<Vec<Nest>>,
        #[serde(default)]
        recordings: Option<Vec<RecordingTake>>,
        #[serde(default)]
        transcript_ignores: Option<Vec<TranscriptIgnore>>,
        #[serde(default)]
        sync_links: Option<Vec<crate::ripple_sync::SyncLink>>,
    }
    let s: Snapshot = serde_json::from_value(args.clone())?;
    let effective_adjustments = s.adjustments.as_deref().unwrap_or(&project.adjustments);
    let effective_nests = s.nests.as_deref().unwrap_or(&project.nests);
    let effective_recordings = s.recordings.as_deref().unwrap_or(&project.recordings);
    let effective_transcript_ignores = s
        .transcript_ignores
        .as_deref()
        .unwrap_or(&project.transcript_ignores);

    validate_timeline_state(
        &project.assets,
        &s.tracks,
        &s.markers,
        effective_adjustments,
        effective_nests,
        effective_recordings,
        effective_transcript_ignores,
    )?;

    project.tracks = s.tracks;
    project.markers = s.markers;
    if let Some(styles) = s.caption_styles {
        project.caption_styles = styles;
    }
    if let Some(adjustments) = s.adjustments {
        project.adjustments = adjustments;
    }
    if let Some(nests) = s.nests {
        project.nests = nests;
    }
    if let Some(recordings) = s.recordings {
        project.recordings = recordings;
    }
    if let Some(sync_links) = s.sync_links {
        project.sync_links = sync_links;
    }
    if let Some(transcript_ignores) = s.transcript_ignores {
        project.transcript_ignores = transcript_ignores;
    }
    Ok(())
}

pub(crate) fn validate_sequence_snapshot(
    sequence: &Sequence,
    assets: &BTreeMap<String, Asset>,
) -> Result<(), CutError> {
    validate_timeline_state(
        assets,
        &sequence.tracks,
        &sequence.markers,
        &sequence.adjustments,
        &sequence.nests,
        &[],
        &sequence.transcript_ignores,
    )
}

pub(crate) fn validate_project_timeline(project: &Project) -> Result<(), CutError> {
    validate_timeline_state(
        &project.assets,
        &project.tracks,
        &project.markers,
        &project.adjustments,
        &project.nests,
        &project.recordings,
        &project.transcript_ignores,
    )?;
    for sequence in &project.sequences {
        validate_sequence_snapshot(sequence, &project.assets)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_timeline_state(
    assets: &BTreeMap<String, Asset>,
    tracks: &[Track],
    markers: &[Marker],
    adjustments: &[Adjustment],
    nests: &[Nest],
    recordings: &[RecordingTake],
    transcript_ignores: &[TranscriptIgnore],
) -> Result<(), CutError> {
    let mut clip_ids = HashSet::new();
    let nest_ids = validate_nests(nests, assets, &mut clip_ids)?;
    validate_tracks_with_refs(tracks, false, Some((assets, &nest_ids)), &mut clip_ids)?;
    validate_markers(markers)?;
    validate_adjustments(adjustments)?;
    validate_recordings(recordings, assets)?;
    validate_transcript_ignores(transcript_ignores, assets)?;
    Ok(())
}

#[cfg(test)]
pub(super) fn validate_tracks(tracks: &[Track]) -> Result<(), CutError> {
    let mut clip_ids = HashSet::new();
    validate_tracks_with_refs(tracks, false, None, &mut clip_ids)
}

fn malformed(message: impl Into<String>, cause: impl Into<String>, action: &str) -> CutError {
    CutError::new(codes::INVALID_ARGS, message, cause).with_suggested_action(action)
}

fn check_unique_id<'a>(
    seen: &mut HashSet<&'a str>,
    id: &'a str,
    kind: &str,
) -> Result<(), CutError> {
    if id.is_empty() {
        return Err(malformed(
            format!("malformed timeline: empty {kind} id"),
            format!("the snapshot contains a {kind} with an empty id"),
            "restore an earlier project copy with valid identifiers",
        ));
    }
    if !seen.insert(id) {
        return Err(malformed(
            format!("malformed timeline: duplicate {kind} id"),
            format!("{kind} id '{id}' appears more than once in the snapshot"),
            "restore an earlier project copy without duplicate identifiers",
        ));
    }
    Ok(())
}

fn validate_nests<'a>(
    nests: &'a [Nest],
    assets: &BTreeMap<String, Asset>,
    clip_ids: &mut HashSet<&'a str>,
) -> Result<HashSet<&'a str>, CutError> {
    let mut nest_ids = HashSet::new();
    for nest in nests {
        check_unique_id(&mut nest_ids, &nest.id, "nest")?;
    }
    for nest in nests {
        validate_tracks_with_refs(&nest.tracks, true, Some((assets, &nest_ids)), clip_ids)?;
    }
    Ok(nest_ids)
}

fn validate_tracks_with_refs<'a>(
    tracks: &'a [Track],
    in_nest: bool,
    refs: Option<(&BTreeMap<String, Asset>, &HashSet<&str>)>,
    clip_ids: &mut HashSet<&'a str>,
) -> Result<(), CutError> {
    let mut track_ids = HashSet::new();
    for track in tracks {
        check_unique_id(&mut track_ids, &track.id, "track")?;
        if let Some(mode) = track.blend_mode.as_deref() {
            if !mode.is_empty() && !is_valid_blend_mode(mode) {
                return Err(malformed(
                    "malformed timeline: invalid track blend mode",
                    format!("track '{}' has unsupported blend mode '{mode}'", track.id),
                    "Restore an earlier project copy or replace the track blend mode with a supported edit.blend mode.",
                ));
            }
        }
        for window in &track.gain_windows {
            if window.range_ms[0] > window.range_ms[1] || !window.db.is_finite() {
                return Err(malformed(
                    "malformed timeline: invalid track gain window",
                    format!("track '{}' has an invalid gain window", track.id),
                    "restore an earlier project copy before replaying it",
                ));
            }
        }
        // Caption clip ids only have to be unique inside their own track:
        // `captions.translate` into one language twice (mode=track) wrote the
        // same `xl_<lang>_NNNN` ids on two caption tracks in every build
        // since June 2026, and those projects must keep opening.
        let mut caption_ids = HashSet::new();
        for clip in &track.clips {
            validate_clip(track, clip, in_nest, refs, clip_ids, &mut caption_ids)?;
        }
    }
    Ok(())
}

fn validate_clip<'a>(
    track: &Track,
    clip: &'a Clip,
    in_nest: bool,
    refs: Option<(&BTreeMap<String, Asset>, &HashSet<&str>)>,
    clip_ids: &mut HashSet<&'a str>,
    caption_ids: &mut HashSet<&'a str>,
) -> Result<(), CutError> {
    match (track.kind, clip) {
        (TrackKind::Caption, Clip::Caption(c)) => {
            check_unique_id(caption_ids, &c.id, "caption clip").map_err(|e| e.with_clip(&c.id))?;
            if c.range_ms[0] > c.range_ms[1] {
                return Err(malformed(
                    "malformed timeline: caption clip range is inverted",
                    format!(
                        "caption clip '{}' on track '{}' has inverted range [{}, {}]",
                        c.id, track.id, c.range_ms[0], c.range_ms[1]
                    ),
                    "restore an earlier project copy before replaying it",
                )
                .with_clip(&c.id));
            }
            // `style_ref` is not checked: a missing or unknown reference is
            // accepted everywhere, and `captions.set_text{style_ref:""}` has
            // always stored the empty string as given.
        }
        (TrackKind::Caption, _) => {
            return Err(malformed(
                "malformed timeline: caption track contains non-caption clip",
                format!("caption track '{}' contains a media or gap clip", track.id),
                "restore an earlier project copy before replaying it",
            ));
        }
        (TrackKind::Video | TrackKind::Audio, Clip::Caption(c)) => {
            // Accepted: `captions.add_text` finds its track by the id `txt1`
            // without checking the kind, so a person who had made a video
            // track with that id got a caption clip on it (every build since
            // 0.6.x). Only its id has to be usable.
            check_unique_id(caption_ids, &c.id, "caption clip").map_err(|e| e.with_clip(&c.id))?;
        }
        (TrackKind::Video | TrackKind::Audio, Clip::Gap(g)) => {
            if g.kind != "gap" {
                return Err(malformed(
                    "malformed timeline: invalid gap clip kind",
                    format!(
                        "gap clip on track '{}' has kind '{}' instead of 'gap'",
                        track.id, g.kind
                    ),
                    "restore an earlier project copy before replaying it",
                ));
            }
        }
        (TrackKind::Video | TrackKind::Audio, Clip::Media(c)) => {
            check_unique_id(clip_ids, &c.id, "clip").map_err(|e| e.with_clip(&c.id))?;
            validate_media_clip(track, c, in_nest, refs)?;
        }
    }
    Ok(())
}

fn validate_effects(effects: &[ClipEffect], owner: &str) -> Result<(), CutError> {
    for effect in effects {
        if let ClipEffect::ChromaKey { color, .. } = effect {
            if !is_valid_chroma_color(color) {
                return Err(malformed(
                    "malformed timeline: invalid chroma key color",
                    format!("{owner} has unsupported chroma key color '{color}'"),
                    "restore an earlier project copy or replace the chroma key color",
                ));
            }
        }
    }
    Ok(())
}

fn validate_media_clip(
    track: &Track,
    c: &MediaClip,
    in_nest: bool,
    refs: Option<(&BTreeMap<String, Asset>, &HashSet<&str>)>,
) -> Result<(), CutError> {
    if let Some(kind) = c.xfade_kind.as_deref() {
        if !is_valid_transition(kind) {
            return Err(malformed(
                "malformed timeline: invalid clip transition",
                format!(
                    "clip '{}' on track '{}' has unsupported transition '{kind}'",
                    c.id, track.id
                ),
                "Restore an earlier project copy or replace the clip transition with a supported edit.crossfade style.",
            )
            .with_clip(&c.id));
        }
    }
    if c.src_in_ms > c.src_out_ms {
        return Err(malformed(
            "malformed timeline: media clip source range is inverted",
            format!(
                "clip '{}' on track '{}' has src_in_ms {} > src_out_ms {}",
                c.id, track.id, c.src_in_ms, c.src_out_ms
            ),
            "repair the timeline snapshot before replaying it",
        )
        .with_clip(&c.id));
    }
    if !c.speed.is_finite() || c.speed <= 0.0 {
        return Err(malformed(
            "malformed timeline: invalid clip speed",
            format!(
                "clip '{}' on track '{}' has non-positive or non-finite speed {}",
                c.id, track.id, c.speed
            ),
            "restore an earlier project copy before replaying it",
        )
        .with_clip(&c.id));
    }
    validate_effects(&c.effects, &format!("clip '{}'", c.id)).map_err(|e| e.with_clip(&c.id))?;
    let mut marker_ids = HashSet::new();
    for marker in &c.markers {
        check_unique_id(&mut marker_ids, &marker.id, "clip marker")
            .map_err(|e| e.with_clip(&c.id))?;
    }

    let Some((assets, nest_ids)) = refs else {
        return Ok(());
    };
    match c.nest.as_deref() {
        Some(nest_id) if in_nest => {
            return Err(malformed(
                "malformed timeline: nested clip cannot reference another nest",
                format!(
                    "clip '{}' on nested track '{}' references nest '{nest_id}'",
                    c.id, track.id
                ),
                "restore an earlier project copy before replaying it",
            )
            .with_clip(&c.id));
        }
        Some(nest_id) => {
            if !nest_ids.contains(nest_id) {
                return Err(malformed(
                    "malformed timeline: clip references missing nest",
                    format!(
                        "clip '{}' on track '{}' references missing nest '{nest_id}'",
                        c.id, track.id
                    ),
                    "restore an earlier project copy that still contains the referenced compound clip",
                )
                .with_clip(&c.id));
            }
            // `clip.asset` is not compared with the nest id: `edit.replace` on a
            // nest clip sets `asset` and leaves `nest`, so such clips exist.
        }
        None => check_asset_ref(&c.asset, assets, || {
            format!("clip '{}' on track '{}'", c.id, track.id)
        })
        .map_err(|e| e.with_clip(&c.id))?,
    }
    if let Some(MatteBg::Asset { asset }) = c.matte.as_ref().and_then(|m| m.bg.as_ref()) {
        check_asset_ref(asset, assets, || {
            format!(
                "the matte background of clip '{}' on track '{}'",
                c.id, track.id
            )
        })
        .map_err(|e| e.with_clip(&c.id))?;
    }
    Ok(())
}

/// A reference to an asset id. The asset does not have to exist: `media.remove`
/// is deliberately outside the undo stack and only counted clips in earlier
/// builds, so a person's own history can
/// restore a clip, matte background, recording take or transcript ignore
/// whose asset was removed afterwards. Such a project must keep opening, and
/// it shows the missing media as it always did. What is required is that a
/// missing id is still one safe file-name component (the rule `media.import`
/// applies), so a received journal cannot carry a path through an id.
fn check_asset_ref(
    id: &str,
    assets: &BTreeMap<String, Asset>,
    owner: impl FnOnce() -> String,
) -> Result<(), CutError> {
    if assets.contains_key(id) {
        return Ok(());
    }
    crate::store::validate_asset_id(id).map_err(|_| {
        malformed(
            "malformed timeline: asset reference is not a valid asset id",
            format!(
                "{} names '{id}', which is neither a project asset nor a valid asset id",
                owner()
            ),
            "restore an earlier project copy before replaying it",
        )
    })
}

fn validate_markers(markers: &[Marker]) -> Result<(), CutError> {
    let mut ids = HashSet::new();
    for marker in markers {
        check_unique_id(&mut ids, &marker.id, "marker")?;
    }
    Ok(())
}

fn validate_adjustments(adjustments: &[Adjustment]) -> Result<(), CutError> {
    let mut ids = HashSet::new();
    for adj in adjustments {
        check_unique_id(&mut ids, &adj.id, "adjustment")?;
        if adj.range_ms[0] > adj.range_ms[1] {
            return Err(malformed(
                "malformed timeline: adjustment range is inverted",
                format!(
                    "adjustment '{}' has inverted range [{}, {}]",
                    adj.id, adj.range_ms[0], adj.range_ms[1]
                ),
                "restore an earlier project copy before replaying it",
            ));
        }
        validate_effects(&adj.effects, &format!("adjustment '{}'", adj.id))?;
    }
    Ok(())
}

fn validate_recordings(
    recordings: &[RecordingTake],
    assets: &BTreeMap<String, Asset>,
) -> Result<(), CutError> {
    let mut ids = HashSet::new();
    for take in recordings {
        check_unique_id(&mut ids, &take.id, "recording take")?;
        check_asset_ref(&take.asset, assets, || {
            format!("recording take '{}'", take.id)
        })?;
        if let Some(cam_asset) = take.camera_asset.as_deref() {
            check_asset_ref(cam_asset, assets, || {
                format!("the camera of recording take '{}'", take.id)
            })?;
        }
        if take.camera_look.is_some()
            && (take.camera_asset.as_deref().is_none_or(str::is_empty)
                || take.camera_asset.as_deref() == Some(take.asset.as_str()))
        {
            return Err(malformed(
                "malformed timeline: recording take has invalid camera asset link",
                format!(
                    "recording take '{}' carries a camera_look without a distinct camera_asset",
                    take.id
                ),
                "restore an earlier project copy before replaying it",
            ));
        }
        if take.camera_clip.as_deref() == Some("") || take.clip_ids.iter().any(String::is_empty) {
            return Err(malformed(
                "malformed timeline: recording take has empty clip reference",
                format!(
                    "recording take '{}' contains an empty clip identifier",
                    take.id
                ),
                "restore an earlier project copy before replaying it",
            ));
        }
        // Note: `clip_ids` and `camera_clip` are provenance records that are not
        // updated when later edits split or delete clips, so absent clip IDs can
        // appear in valid snapshots after clip edits and are intentionally allowed.
    }
    Ok(())
}

fn validate_transcript_ignores(
    ignores: &[TranscriptIgnore],
    assets: &BTreeMap<String, Asset>,
) -> Result<(), CutError> {
    for ignore in ignores {
        check_asset_ref(&ignore.asset, assets, || {
            "a transcript ignore entry".to_string()
        })?;
        if ignore.word_range[0] > ignore.word_range[1] {
            return Err(malformed(
                "malformed timeline: transcript ignore word_range is inverted",
                format!(
                    "transcript ignore for asset '{}' has inverted word_range [{}, {}]",
                    ignore.asset, ignore.word_range[0], ignore.word_range[1]
                ),
                "restore an earlier project copy before replaying it",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_blend_mode_suggests_recovery() {
        let mut project = Project::new("test", crate::types::ProjectSettings::default());
        project.tracks[0].blend_mode = Some("invalid".into());
        let error = validate_tracks(&project.tracks).unwrap_err();
        assert_eq!(error.suggested_action.as_deref(), Some("Restore an earlier project copy or replace the track blend mode with a supported edit.blend mode."));
    }
}
