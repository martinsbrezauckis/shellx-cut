//! Serializable recovery contract shared by the append journal and restart scanner.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub(crate) const SCHEMA: &str = "shellx-cut/record-checkpoints/1";
/// Recorded when the owner's own process identity could not be read.
pub(crate) const UNAVAILABLE_IDENTITY: &str = "unavailable";

#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    #[error("checkpoint manifest is corrupt: {0}")]
    Corrupt(String),
    #[error("checkpoint I/O at {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("checkpoint serialization: {0}")]
    Json(#[from] serde_json::Error),
    #[error("checkpoint input is invalid: {0}")]
    Invalid(String),
    #[error("recording recovery stopped: {0}")]
    StitchLimit(&'static str),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CaptureStart {
    pub schema: String,
    pub capture_id: String,
    pub owner_pid: u32,
    /// OS process-start identity, not merely a reusable PID.
    pub owner_identity: String,
    /// Per-capture nonce recorded with the owner identity and journal. It makes a
    /// stale owner record distinguishable even when paths and PIDs are recycled.
    #[serde(default)]
    pub owner_nonce: String,
    pub started_unix_ms: u64,
    pub checkpoint_interval_ms: u64,
    /// Admitted native output cadence. Legacy captures retain probe inference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_cadence: Option<record_core::FrameRate>,
}

impl CaptureStart {
    pub fn new(capture_id: impl Into<String>, checkpoint_interval_ms: u64) -> Self {
        Self {
            schema: SCHEMA.into(),
            capture_id: capture_id.into(),
            owner_pid: std::process::id(),
            owner_identity: match owner_probe(std::process::id()) {
                OwnerProbe::Identity(identity) => identity,
                OwnerProbe::Dead | OwnerProbe::Ambiguous => UNAVAILABLE_IDENTITY.into(),
            },
            owner_nonce: owner_nonce(),
            started_unix_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
                .unwrap_or(0),
            checkpoint_interval_ms,
            output_cadence: None,
        }
    }

    pub(crate) fn valid_output_cadence(&self) -> bool {
        self.output_cadence.is_none_or(|rate| {
            rate.den != 0
                && rate.num >= rate.den
                && u128::from(rate.num) <= 240 * u128::from(rate.den)
        })
    }
}

fn owner_nonce() -> String {
    let ticks = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0);
    format!("{:x}-{:x}", std::process::id(), ticks)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckpointFacts {
    /// First captured video time on the global EventTrack clock. Stitching uses
    /// this, rather than a reservation timestamp, when materializing restart
    /// gaps into the playable source timeline.
    pub start_ms: u64,
    pub end_ms: u64,
    /// The event-sidecar position of that same first frame. It is checked against
    /// `start_ms` so a stale/rebased segment can never silently shift events.
    pub event_offset_ms: u64,
    /// Global first-packet offset for an independently finalized audio sidecar,
    /// when the backend can prove one. Unknown is represented by `None`; never
    /// write a guessed zero merely because audio was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_offset_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Checkpoint {
    pub sequence: u64,
    pub file: String,
    pub bytes: u64,
    pub sha256: String,
    /// Facts measured from a completed container, before this record is published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<MediaFacts>,
    /// A final WGC segment with no accepted native frames may hold the last
    /// verified frame to preserve the elapsed capture span. This is generated
    /// video, not newly captured pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_last_frame_ms: Option<u64>,
    #[serde(flatten)]
    pub facts: CheckpointFacts,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MediaFacts {
    pub duration_ms: u64,
    pub decoded_video_frames: u64,
    pub has_audio: bool,
    /// Final video dimensions measured by the same FFprobe read. Older
    /// manifests remain absent rather than borrowing requested source geometry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// FFprobe's final container codec name. This is not an encoder
    /// implementation or a selectable quality profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec_name: Option<String>,
    /// Exact FFprobe facts from the same bounded verification pass. Older
    /// manifests have no rate evidence, which remains unknown rather than
    /// reconstructed from the legacy capture settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_frame_rate: Option<record_core::FrameRate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r_frame_rate: Option<record_core::FrameRate>,
    /// What the video stream named about its colours, read by the same
    /// verification probe. `None` means never read (an older journal), which is
    /// not the same as a stream that names nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Box<crate::StreamColor>>,
}

impl MediaFacts {
    /// Adapt final verified media facts to CaptureCadence@1 without launching
    /// another probe. Duration and decoded-frame counts are mandatory for a
    /// verified playable container; its exact rate facts remain optional.
    pub fn probed_cadence(&self) -> record_core::ProbedMediaCadence {
        record_core::ProbedMediaCadence {
            avg_frame_rate: self.avg_frame_rate,
            r_frame_rate: self.r_frame_rate,
            decoded_video_frames: Some(self.decoded_video_frames),
            duration_ms: Some(self.duration_ms),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct OpenCheckpoint {
    pub sequence: u64,
    pub staging: String,
    pub start_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryState {
    Complete,
    Recovered,
    Interrupted,
    Quarantined,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecoveryReceipt {
    pub state: RecoveryState,
    pub recovered_segments: u64,
    /// Exact loss is unknown while a final open segment did not publish.
    pub lost_tail_ms: Option<u64>,
    pub lost_tail_lower_bound_ms: u64,
    pub lost_tail_upper_bound_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_first_packet_offset_ms: Option<u64>,
    pub source: Option<String>,
    pub note: String,
}

/// A sealed receipt is part of the journal's integrity boundary, not merely a
/// status annotation. Keep these checks shared by the reader and writer so a
/// syntactically valid, impossible terminal state cannot hide an unsealed
/// capture or project a path back through the public status API.
pub(crate) fn valid_receipt(
    receipt: &RecoveryReceipt,
    checkpoints: &[Checkpoint],
    has_open_segment: bool,
    pauses: &crate::pause::PauseSpans,
) -> bool {
    let count = checkpoints.len() as u64;
    if receipt.recovered_segments > count {
        return false;
    }
    let kept_end_ms = receipt
        .recovered_segments
        .checked_sub(1)
        .and_then(|index| checkpoints.get(index as usize))
        .map(|checkpoint| pauses.compact_ms(checkpoint.facts.end_ms))
        .unwrap_or(0);
    let committed_end_ms = checkpoints
        .last()
        .map(|checkpoint| pauses.compact_ms(checkpoint.facts.end_ms))
        .unwrap_or(0);
    let known_loss = committed_end_ms.saturating_sub(kept_end_ms);
    let loss_is_coherent = if receipt.state == RecoveryState::Complete {
        receipt.lost_tail_ms == Some(0)
            && receipt.lost_tail_lower_bound_ms == 0
            && receipt.lost_tail_upper_bound_ms == Some(0)
    } else if has_open_segment || receipt.recovered_segments == count {
        receipt.lost_tail_ms.is_none()
            && receipt.lost_tail_lower_bound_ms == known_loss
            && receipt.lost_tail_upper_bound_ms.is_none()
    } else {
        receipt.lost_tail_ms == Some(known_loss)
            && receipt.lost_tail_lower_bound_ms == known_loss
            && receipt.lost_tail_upper_bound_ms == Some(known_loss)
    };
    if !loss_is_coherent {
        return false;
    }
    match receipt.state {
        RecoveryState::Complete => {
            !has_open_segment
                && receipt.recovered_segments == count
                && receipt.lost_tail_ms == Some(0)
                && receipt.lost_tail_lower_bound_ms == 0
                && receipt.lost_tail_upper_bound_ms == Some(0)
                && receipt.source.as_deref() == Some("source.mp4")
        }
        RecoveryState::Recovered => {
            receipt.recovered_segments > 0 && receipt.source.as_deref() == Some("recovered.mp4")
        }
        RecoveryState::Quarantined => {
            receipt.recovered_segments < count
                && ((receipt.recovered_segments == 0 && receipt.source.is_none())
                    || (receipt.recovered_segments > 0
                        && receipt.source.as_deref() == Some("recovered.mp4")))
        }
        RecoveryState::Interrupted => receipt.recovered_segments == 0 && receipt.source.is_none(),
    }
}

#[derive(Debug, Clone)]
pub struct CaptureManifest {
    pub start: CaptureStart,
    pub checkpoints: Vec<Checkpoint>,
    pub receipt: Option<RecoveryReceipt>,
    pub(crate) pauses: crate::pause::PauseSpans,
    pub(crate) settings_cuts: Vec<crate::SettingsCut>,
    pub(crate) openings: Vec<OpenCheckpoint>,
    pub(crate) torn_tail: bool,
    /// Bytes through the last synced newline; kept only while a final line tore.
    pub(crate) valid_prefix: Vec<u8>,
    /// Exact unsynced final bytes. Recovery quarantines these, never parses them.
    pub(crate) torn_tail_bytes: Option<Vec<u8>>,
}

impl CaptureManifest {
    pub fn next_sequence(&self) -> u64 {
        self.checkpoints.len() as u64
    }

    pub fn has_torn_tail(&self) -> bool {
        self.torn_tail
    }

    pub fn has_open_segment(&self) -> bool {
        !self.openings.is_empty()
    }

    /// Capture-clock start of the latest checkpoint that was opened but never
    /// published: the recording was still running at that moment.
    pub fn open_segment_start_ms(&self) -> Option<u64> {
        self.openings.iter().map(|open| open.start_ms).max()
    }

    pub fn pause_spans(&self) -> &crate::pause::PauseSpans {
        &self.pauses
    }

    pub fn settings_cuts(&self) -> &[crate::SettingsCut] {
        &self.settings_cuts
    }

    pub fn has_pauses(&self) -> bool {
        !self.pauses.is_empty()
    }

    pub fn is_paused(&self) -> bool {
        self.pauses.open_start_ms().is_some()
    }

    pub fn open_pause_start_ms(&self) -> Option<u64> {
        self.pauses.open_start_ms()
    }
}

pub(crate) enum OwnerProbe {
    Identity(String),
    Dead,
    Ambiguous,
}

#[cfg(target_os = "linux")]
pub(crate) fn owner_probe(pid: u32) -> OwnerProbe {
    let path = format!("/proc/{pid}/stat");
    if !std::path::Path::new(&path).exists() {
        return OwnerProbe::Dead;
    }
    std::fs::read_to_string(path)
        .ok()
        .and_then(|stat| {
            stat.rsplit_once(") ")?
                .1
                .split_whitespace()
                .nth(19)
                .map(str::to_string)
        })
        .and_then(|start| {
            std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
                .ok()
                .map(|boot| format!("{}:{}", boot.trim(), start))
        })
        .map(OwnerProbe::Identity)
        .unwrap_or(OwnerProbe::Ambiguous)
}
#[cfg(target_os = "macos")]
pub(crate) fn owner_probe(pid: u32) -> OwnerProbe {
    crate::macos_owner::owner_probe(pid)
}
#[cfg(windows)]
pub(crate) fn owner_probe(pid: u32) -> OwnerProbe {
    crate::windows_owner::owner_probe(pid)
}
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) fn owner_probe(_pid: u32) -> OwnerProbe {
    OwnerProbe::Ambiguous
}
