//! Exact imported picture/sound linkage shared by timeline edits.
//! Links are inferred from opposite track kind, asset, source window and laid span.
use crate::error::codes;
use crate::{edl_from_project, Clip, CutError, Project, TrackKind};
use std::collections::BTreeMap;

pub struct LinkedMedia {
    pub clip: String,
    pub track: String,
    pub duration_ms: u64,
}

/// One EDL traversal per snapshot, reused for every candidate and affected clip.
pub(crate) struct LinkedIndex(BTreeMap<String, (u64, u64)>);
impl LinkedIndex {
    pub(crate) fn new(project: &Project) -> Self {
        let mut spans = BTreeMap::new();
        for s in edl_from_project(project).segments {
            let Some(id) = s.clip_id else { continue };
            let span = spans
                .entry(id)
                .or_insert((s.timeline_in_ms, s.timeline_out_ms));
            span.0 = span.0.min(s.timeline_in_ms);
            span.1 = span.1.max(s.timeline_out_ms);
        }
        Self(spans)
    }

    pub(crate) fn span(&self, id: &str) -> Option<(u64, u64)> {
        self.0.get(id).copied()
    }

    pub(crate) fn resolve(
        &self,
        project: &Project,
        clip_id: &str,
        verb: &str,
    ) -> Result<Option<LinkedMedia>, CutError> {
        self.resolve_with_lock_policy(project, clip_id, verb, false)
    }

    fn resolve_with_lock_policy(
        &self,
        project: &Project,
        clip_id: &str,
        verb: &str,
        allow_locked: bool,
    ) -> Result<Option<LinkedMedia>, CutError> {
        let (from_track, idx) = project
            .find_clip(clip_id)
            .ok_or_else(|| crate::edit::clip_not_found(clip_id))?;
        let track = project.track(from_track).expect("find_clip track exists");
        let Clip::Media(primary) = &track.clips[idx] else {
            return Err(CutError::new(
                codes::INVALID_ARGS,
                format!("'{clip_id}' is not a media clip"),
                format!("{verb} works on video or audio clips"),
            )
            .with_clip(clip_id)
            .with_suggested_action(
                "Choose a video or audio clip, or use a captions command for captions.",
            ));
        };
        let opposite = match track.kind {
            TrackKind::Video => TrackKind::Audio,
            TrackKind::Audio => TrackKind::Video,
            TrackKind::Caption => return Ok(None),
        };
        let primary_span = self.span(clip_id).ok_or_else(|| {
            CutError::new(
                codes::INVALID_ARGS,
                format!("clip '{clip_id}' has no timeline segment"),
                "the selected clip has no playable position on the timeline",
            )
            .with_clip(clip_id)
            .with_suggested_action("Open the project again and retry the edit.")
        })?;
        let mut matches = Vec::new();
        for track in project.tracks.iter().filter(|t| t.kind == opposite) {
            for clip in &track.clips {
                let Clip::Media(candidate) = clip else {
                    continue;
                };
                if candidate.asset == primary.asset
                    && candidate.src_in_ms == primary.src_in_ms
                    && candidate.src_out_ms == primary.src_out_ms
                    && self.span(&candidate.id) == Some(primary_span)
                {
                    matches.push((candidate.id.clone(), track.id.clone(), track.locked));
                }
            }
        }
        match matches.as_slice() {
            [] => Ok(None),
            [(clip, track, true)] if !allow_locked => Err(CutError::new(codes::GUARDRAIL,
                format!("The linked clip '{clip}' cannot move because track '{track}' is locked."),
                format!("applying {verb} to only one half would desynchronize the linked media pair"))
                .with_clip(clip_id).with_suggested_action(format!("Unlock track '{track}', or pass linked:false to deliberately edit one half."))),
            [(clip, track, _)] => Ok(Some(LinkedMedia { clip: clip.clone(), track: track.clone(), duration_ms: primary_span.1-primary_span.0 })),
            _ => Err(CutError::new(codes::GUARDRAIL,
                format!("clip '{clip_id}' has {} exact linked-media candidates", matches.len()),
                format!("the editor cannot choose a linked counterpart without risking the wrong {verb}"))
                .with_clip(clip_id).with_suggested_action(format!("Remove the duplicate linked candidate, or pass linked:false to apply {verb} to one clip."))),
        }
    }
}

pub fn resolve(
    project: &Project,
    clip_id: &str,
    verb: &str,
) -> Result<Option<LinkedMedia>, CutError> {
    LinkedIndex::new(project).resolve(project, clip_id, verb)
}

/// Resolve the same exact pair while allowing a locked partner to be left alone.
pub fn resolve_for_ripple(
    project: &Project,
    clip_id: &str,
    verb: &str,
) -> Result<Option<LinkedMedia>, CutError> {
    LinkedIndex::new(project).resolve_with_lock_policy(project, clip_id, verb, true)
}
