//! Explain the audio stream the render graph will make from the current edit.

use cut_core::{Asset, Edl, Project, TrackKind};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioMixState {
    NoAudio,
    Audible,
    Muted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AudioMixStatus {
    pub state: AudioMixState,
    pub message: String,
}

/// Mute/solo applies only to audio tracks. Video-track clips supply pixels;
/// the same source may be present on an audio track for sound.
pub fn audio_mix_status(project: &Project, edl: &Edl) -> AudioMixStatus {
    let mut has_audio_clip = false;
    for track in project.tracks.iter().filter(|t| t.kind == TrackKind::Audio) {
        if !track.clips.is_empty() && edl.track_segments(&track.id).any(|s| s.asset.is_some()) {
            has_audio_clip = true;
            if project.audio_track_audible(track) {
                return AudioMixStatus {
                    state: AudioMixState::Audible,
                    message: "Audio tracks are enabled in the export mix.".into(),
                };
            }
        }
    }
    if has_audio_clip {
        AudioMixStatus {
            state: AudioMixState::Muted,
            message: "All audio tracks are muted or soloed out. The export contains silence."
                .into(),
        }
    } else {
        AudioMixStatus {
            state: AudioMixState::NoAudio,
            message: "The timeline has no audio clips.".into(),
        }
    }
}

/// A positive stream start offset leaves an intentional gap in the source.
/// FFmpeg's `atrim` followed by `asetpts=PTS-STARTPTS` otherwise moves the
/// first decoded sample to time zero. Only offset sources need this filter;
/// common zero-start exports keep their existing graph and encoded bytes.
pub(super) fn source_audio_offset_filter(asset: Option<&Asset>) -> &'static str {
    let start = asset
        .and_then(|a| a.probe.as_ref())
        .and_then(|p| p.get("raw")?.get("streams")?.as_array())
        .and_then(|streams| streams.iter().find(|s| s["codec_type"] == "audio"))
        .and_then(|audio| audio["start_time"].as_str())
        .and_then(|value| value.parse::<f64>().ok());
    if start.is_some_and(|s| s.is_finite() && s > 0.001) {
        "aresample=async=1:first_pts=0,"
    } else {
        ""
    }
}
