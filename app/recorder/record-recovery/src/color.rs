//! How a stitch learns to read a checkpoint's picture: from the colour fields
//! that the checkpoint's own verification probe found, never from a second
//! probe and never from a guess.

use cut_media::video_color::ColorFacts;
use serde::{Deserialize, Serialize};

use crate::{ManifestError, MediaFacts};

/// The colour fields of a video stream; an absent field was not named. The
/// values come from a media file or a journal: they are only ever compared
/// with constants and never copied into a command or filter.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StreamColor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pix_fmt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matrix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primaries: Option<String>,
    /// The system that made the capture, written by this engine at publication.
    /// Only an untagged file is read by it, and a journal's claim is a hint:
    /// the sender of a received folder controls its pixels anyway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
}

/// The colour facts of a checkpoint as they were when this engine published it.
/// They are kept with the file's origin record outside the project folder, so
/// an edit of the project's journal cannot change how a trusted file is read.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct BoundColor {
    pub color: StreamColor,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl BoundColor {
    pub(crate) fn of(media: &MediaFacts) -> Option<Self> {
        Some(Self {
            color: media.color.as_deref().cloned()?,
            width: media.width,
            height: media.height,
        })
    }

    /// Replace the journal's claim with these facts.
    pub(crate) fn apply(self, media: &mut MediaFacts) {
        media.color = Some(Box::new(self.color));
        media.width = self.width;
        media.height = self.height;
    }
}

/// The colour fields of the first video stream in a verification probe.
pub(crate) fn stream_color(bytes: &[u8]) -> Result<StreamColor, ManifestError> {
    let probe: serde_json::Value = serde_json::from_slice(bytes)?;
    let video = probe["streams"]
        .as_array()
        .and_then(|streams| streams.iter().find(|s| s["codec_type"] == "video"));
    let facts = video.map(ColorFacts::from_stream).unwrap_or_default();
    Ok(StreamColor {
        pix_fmt: facts.pix_fmt,
        range: facts.range,
        matrix: facts.matrix,
        transfer: facts.transfer,
        primaries: facts.primaries,
        platform: None,
    })
}

/// The colour facts a verified checkpoint is converted by. Never guessed: media
/// that was not read for colour cannot be stitched.
pub(crate) fn source_color(media: &MediaFacts) -> Result<ColorFacts, ManifestError> {
    let color =
        media.color.as_deref().cloned().ok_or_else(|| {
            ManifestError::Invalid("checkpoint color facts were not verified".into())
        })?;
    Ok(ColorFacts {
        pix_fmt: color.pix_fmt,
        range: color.range,
        matrix: color.matrix,
        transfer: color.transfer,
        primaries: color.primaries,
        width: media.width.map_or(0, u64::from),
        height: media.height.map_or(0, u64::from),
        capture_platform: color.platform,
    })
}
