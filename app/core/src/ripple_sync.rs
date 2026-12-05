//! Links that a recorded ripple was allowed to separate.
use crate::{linked_media::LinkedIndex, Clip, OpEffect, Project, TrackKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SyncLink {
    video_clip: String,
    audio_clip: String,
    asset: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SyncOffset {
    video_clip: String,
    audio_clip: String,
    offset_ms: i64,
}

pub(crate) fn candidates(project: &Project, kept_tracks: &[String]) -> Vec<SyncLink> {
    if kept_tracks.is_empty() {
        return Vec::new();
    }
    let index = LinkedIndex::new(project);
    let mut exact = BTreeMap::<_, (Vec<_>, Vec<_>)>::new();
    for track in &project.tracks {
        if track.kind == TrackKind::Caption {
            continue;
        }
        let kept = kept_tracks.contains(&track.id);
        for clip in &track.clips {
            let Clip::Media(clip) = clip else { continue };
            let Some(span) = index.span(&clip.id) else {
                continue;
            };
            let (video, audio) = exact
                .entry((&clip.asset, clip.src_in_ms, clip.src_out_ms, span))
                .or_default();
            if track.kind == TrackKind::Video {
                video.push((&clip.id, kept));
            } else {
                audio.push((&clip.id, kept));
            }
        }
    }
    exact
        .into_iter()
        .filter_map(|((asset, _, _, _), (video, audio))| {
            let [(picture, video_kept)] = video.as_slice() else {
                return None;
            };
            let [(sound, audio_kept)] = audio.as_slice() else {
                return None;
            };
            (video_kept != audio_kept).then(|| SyncLink {
                video_clip: (*picture).clone(),
                audio_clip: (*sound).clone(),
                asset: asset.clone(),
            })
        })
        .collect()
}

pub(crate) fn update(
    project: &mut Project,
    mut candidates: Vec<SyncLink>,
    effects: &[OpEffect],
) -> Vec<SyncOffset> {
    let existing = std::mem::take(&mut project.sync_links);
    if existing.is_empty() && candidates.is_empty() {
        return Vec::new();
    }

    fn extend_splits(links: &mut Vec<SyncLink>, effects: &[OpEffect]) {
        for effect in effects {
            let d = &effect.detail;
            let Some((from, right)) = d
                .get("left")
                .and_then(serde_json::Value::as_str)
                .zip(d.get("right").and_then(serde_json::Value::as_str))
                .or_else(|| {
                    d.get("split_from")?.as_str().zip(
                        d.get("split_right")
                            .or_else(|| d.get("split_clip"))?
                            .as_str(),
                    )
                })
            else {
                continue;
            };
            let additions: Vec<_> = links
                .iter()
                .filter_map(|link| {
                    let mut split = link.clone();
                    if split.video_clip == from {
                        split.video_clip = right.into();
                    } else if split.audio_clip == from {
                        split.audio_clip = right.into();
                    } else {
                        return None;
                    }
                    Some(split)
                })
                .collect();
            links.extend(additions);
        }
    }

    let mut existing = existing;
    extend_splits(&mut existing, effects);
    extend_splits(&mut candidates, effects);
    let media = media_index(project);
    let mut links: BTreeSet<_> = existing
        .into_iter()
        .filter(|link| media.contains(link))
        .collect();
    links.extend(
        candidates
            .into_iter()
            .filter(|link| media.offset(link).is_some()),
    );
    let offsets = links.iter().filter_map(|link| media.offset(link)).collect();
    project.sync_links = links.into_iter().collect();
    offsets
}

struct MediaIndex<'a> {
    laid: LinkedIndex,
    clips: BTreeMap<&'a str, (&'a crate::MediaClip, TrackKind)>,
}

fn media_index(project: &Project) -> MediaIndex<'_> {
    MediaIndex {
        laid: LinkedIndex::new(project),
        clips: project
            .tracks
            .iter()
            .flat_map(|track| {
                track.clips.iter().filter_map(|clip| {
                    let Clip::Media(clip) = clip else { return None };
                    Some((clip.id.as_str(), (clip, track.kind)))
                })
            })
            .collect(),
    }
}

impl MediaIndex<'_> {
    fn pair(&self, link: &SyncLink) -> Option<(&crate::MediaClip, &crate::MediaClip)> {
        let (video, TrackKind::Video) = self.clips.get(link.video_clip.as_str())? else {
            return None;
        };
        let (audio, TrackKind::Audio) = self.clips.get(link.audio_clip.as_str())? else {
            return None;
        };
        (video.asset == link.asset && audio.asset == link.asset).then_some((video, audio))
    }

    fn contains(&self, link: &SyncLink) -> bool {
        self.pair(link).is_some_and(|(video, audio)| {
            video.src_in_ms.max(audio.src_in_ms) < video.src_out_ms.min(audio.src_out_ms)
        })
    }

    fn offset(&self, link: &SyncLink) -> Option<SyncOffset> {
        let (video, audio) = self.pair(link)?;
        let lo = video.src_in_ms.max(audio.src_in_ms);
        let hi = video.src_out_ms.min(audio.src_out_ms);
        if lo >= hi {
            return None;
        }
        let time_at = |clip: &crate::MediaClip| -> Option<i128> {
            let (start, _) = self.laid.span(&clip.id)?;
            let offset = if clip.reverse {
                clip.src_out_ms - lo
            } else {
                lo - clip.src_in_ms
            };
            Some(i128::from(start) + i128::from(crate::types::src_off_to_tl(offset, clip.speed)))
        };
        let delta = time_at(video)? - time_at(audio)?;
        let offset_ms = i64::try_from(delta).ok()?;
        (offset_ms != 0).then(|| SyncOffset {
            video_clip: link.video_clip.clone(),
            audio_clip: link.audio_clip.clone(),
            offset_ms,
        })
    }
}

/// Current offsets, computed from the same source instant in both clips.
pub fn out_of_sync(project: &Project) -> Vec<SyncOffset> {
    if project.sync_links.is_empty() {
        return Vec::new();
    }
    let media = media_index(project);
    project
        .sync_links
        .iter()
        .filter_map(|link| media.offset(link))
        .collect()
}
