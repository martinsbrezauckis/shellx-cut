//! Live media references across the current and stored sequences, including nests.
use crate::{Clip, Project, Track};

/// A title or shape at the time of copying. Never grants authority to
/// regenerate the packaged movie or to use it without media verification.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableOverlay {
    pub asset: String,
    /// Bound to the baseline asset on package creation and replay, before any
    /// relinks. Older baselines carry this digest only on the asset itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    pub args: serde_json::Value,
}

impl Project {
    pub fn is_portable_overlay(&self, id: &str) -> bool {
        // An identical relink can point anywhere. The digest preserves
        // editability only, never permission to redraw at that location.
        let Some(digest) = self.assets.get(id).and_then(crate::Asset::portable_sha256) else {
            return false;
        };
        self.portable_overlays
            .values()
            .any(|overlay| overlay.asset == id && overlay.source_sha256.as_deref() == Some(digest))
    }
}

pub struct AssetReference<'a> {
    pub track: &'a Track,
    pub clip: &'a crate::MediaClip,
    pub nest_name: Option<&'a str>,
    pub asset: &'a str,
    pub primary: bool,
}

/// Tracks in the materialized sequence and inactive sequences, including nests.
pub fn tracks(project: &Project) -> Vec<(&Track, Option<&str>)> {
    let mut result = Vec::new();
    result.extend(project.tracks.iter().map(|track| (track, None)));
    for nest in &project.nests {
        result.extend(
            nest.tracks
                .iter()
                .map(|track| (track, Some(nest.name.as_deref().unwrap_or(&nest.id)))),
        );
    }
    let mut skipped_active = false;
    for sequence in &project.sequences {
        if !skipped_active && sequence.id == project.active_sequence {
            skipped_active = true;
            continue;
        }
        result.extend(sequence.tracks.iter().map(|track| (track, None)));
        for nest in &sequence.nests {
            result.extend(
                nest.tracks
                    .iter()
                    .map(|track| (track, Some(nest.name.as_deref().unwrap_or(&nest.id)))),
            );
        }
    }
    result
}

pub fn all(project: &Project) -> Vec<AssetReference<'_>> {
    let mut result = Vec::new();
    for (track, nest_name) in tracks(project) {
        for clip in &track.clips {
            if let Clip::Media(media) = clip {
                if media.nest.is_none() {
                    result.push(AssetReference {
                        track,
                        clip: media,
                        nest_name,
                        asset: &media.asset,
                        primary: true,
                    });
                }
                if let Some(crate::MatteBg::Asset { asset }) =
                    media.matte.as_ref().and_then(|matte| matte.bg.as_ref())
                {
                    result.push(AssetReference {
                        track,
                        clip: media,
                        nest_name,
                        asset,
                        primary: false,
                    });
                }
            }
        }
    }
    result
}

pub fn references<'a>(project: &'a Project, asset: &str) -> Vec<AssetReference<'a>> {
    all(project)
        .into_iter()
        .filter(|reference| reference.asset == asset)
        .collect()
}

fn locked_track_counts<'a>(project: &'a Project, assets: &[&str]) -> Vec<(&'a Track, usize)> {
    let mut counts: Vec<(&Track, usize)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for reference in all(project) {
        if reference.track.locked
            && assets.contains(&reference.asset)
            && seen.insert((
                reference.track as *const Track,
                reference.clip as *const crate::MediaClip,
            ))
        {
            if let Some((_, count)) = counts
                .iter_mut()
                .find(|(track, _)| std::ptr::eq(*track, reference.track))
            {
                *count += 1;
            } else {
                counts.push((reference.track, 1));
            }
        }
    }
    counts
}

/// Summarize locked tracks affected by the selected media-bin assets.
pub fn locked_tracks_affected(project: &Project, assets: &[&str]) -> Vec<serde_json::Value> {
    locked_track_counts(project, assets).into_iter().take(200).map(|(track, count)| {
        serde_json::json!({"id": track.id, "name": crate::error::refusal_value(&track.id, 80), "clip_count": count})
    }).collect()
}

pub fn locked_tracks_affected_more(project: &Project, assets: &[&str]) -> usize {
    locked_track_counts(project, assets)
        .len()
        .saturating_sub(200)
}

/// Join a small number of cleaned locations, keeping the complete sentence short.
pub(crate) fn bounded_locations(locations: &[String], budget: usize) -> String {
    let mut shown = Vec::new();
    let mut used = 0;
    for location in locations.iter().take(5) {
        let extra = location.len() + if shown.is_empty() { 0 } else { 2 };
        if used + extra > budget {
            break;
        }
        used += extra;
        shown.push(location.as_str());
    }
    let omitted = locations.len() - shown.len();
    let mut result = shown.join(", ");
    if omitted > 0 {
        if !result.is_empty() {
            result.push(' ');
        }
        result.push_str(&format!("and {omitted} more"));
    }
    result
}

fn metadata_uses(project: &Project, asset: &str) -> Vec<String> {
    let mut uses = Vec::new();
    for take in &project.recordings {
        if take.asset == asset {
            uses.push("a recording".to_owned());
        }
        if take.camera_asset.as_deref() == Some(asset) {
            uses.push("a recording's camera".to_owned());
        }
    }
    if project
        .transcript_ignores
        .iter()
        .any(|entry| entry.asset == asset)
    {
        uses.push("ignored transcript ranges".to_owned());
    }
    let mut skipped_active = false;
    for sequence in &project.sequences {
        if !skipped_active && sequence.id == project.active_sequence {
            skipped_active = true;
            continue;
        }
        if sequence
            .transcript_ignores
            .iter()
            .any(|entry| entry.asset == asset)
        {
            uses.push(format!(
                "ignored transcript ranges in sequence '{}'",
                crate::error::refusal_value(&sequence.name, 40)
            ));
        }
    }
    uses
}

/// Refuse removing media while any live clip still needs it.
pub fn require_unused(project: &Project, asset: &str) -> Result<(), crate::CutError> {
    let refs = references(project, asset);
    let mut locations = metadata_uses(project, asset);
    for reference in &refs {
        let track = crate::error::refusal_value(&reference.track.id, 40);
        let usage = if reference.primary {
            "a clip"
        } else {
            "the replaced background of a clip"
        };
        let location = match reference.nest_name {
            Some(name) => format!(
                "{usage} on track '{}' inside the nested sequence '{}'",
                track,
                crate::error::refusal_value(name, 40)
            ),
            None => format!("{usage} on track '{track}'"),
        };
        locations.push(location);
    }
    if locations.is_empty() {
        return Ok(());
    }
    locations.sort();
    locations.dedup();
    let locations = bounded_locations(&locations, 400);
    Err(crate::CutError::new(crate::error::codes::CONFLICT,
        format!("Media is still used by {} clip(s) or other project data", refs.len()),
        format!("{} clip(s) or other project data use this media: {locations}; removing it would leave them without their source.", refs.len()))
        .with_suggested_action("Keep the media in this project, or remove or replace those uses first and call media.remove again."))
}
