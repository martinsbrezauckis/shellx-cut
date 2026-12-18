//! Persisted system-audio timing and timeline placement.
//!
//! Native system-audio WAVs publish the first real backend packet offset on the
//! shared recorder clock. A finalized no-packet WAV explicitly records an
//! unknown offset and polish refuses to place it rather than shifting it onto
//! the gap-padded timeline. Older captures with no sidecar retain legacy
//! zero-offset behavior.

use super::system_audio_capture::{
    capture_system_audio_until, capture_system_audio_until_with_pause_gate,
};
use cut_core::{error_codes, CutError};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

mod publication;

pub(crate) const SYSTEM_AUDIO_TIMING_FILE: &str = "system-audio.json";
const SYSTEM_AUDIO_TIMING_SCHEMA: &str = "shellx-cut/system-audio-timing/1";
pub(super) const MAX_SYSTEM_AUDIO_TIMING_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SystemAudioTiming {
    pub schema: String,
    pub first_packet_offset_ms: Option<u64>,
}

impl SystemAudioTiming {
    pub(super) fn from_offset(offset_ms: u64) -> Self {
        Self {
            schema: SYSTEM_AUDIO_TIMING_SCHEMA.into(),
            first_packet_offset_ms: Some(offset_ms),
        }
    }
}

/// A live packet or a muxed stream does not establish that it carried sound.
/// Inspect the validated, pause-free WAV independently of the microphone.
pub(crate) async fn saved_signal_note(system: Option<&Path>, omitted: bool) -> Option<String> {
    let path = system?.to_owned();
    if omitted {
        return Some("Cut received no system audio. Play something and run Test system audio before your next take.".into());
    }
    // Same -60 dBFS peak threshold as the system audio probe (ceil(0.001 * 32767)).
    match tokio::task::spawn_blocking(move || record_recovery::wav_signal_detected(&path, 33)).await {
        Ok(Ok(true)) => None,
        Ok(Ok(false)) => Some("System audio was silent or very quiet in the parts Cut checked. If you expected sound, play something and run Test system audio.".into()),
        _ => Some("Cut could not check the saved system audio. Play back the recording to check the sound.".into()),
    }
}

pub(super) fn has_pending_timing(capture_dir: &Path) -> Result<bool, CutError> {
    publication::timing_publication_is_pending(capture_dir)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SystemAudioPlacement {
    Insert { at_ms: u64, source_duration_ms: u64 },
    Skip { warning: String },
}

pub(crate) fn timing_path(capture_dir: &Path) -> PathBuf {
    capture_dir.join(SYSTEM_AUDIO_TIMING_FILE)
}

pub(crate) fn capture_system_audio_artifact_with_pause_gate(
    out: &Path,
    duration_ms: Option<u64>,
    stop: Arc<AtomicBool>,
    capture_started: Instant,
    meter: Option<Arc<record_capture::RollingAudioLevel>>,
    gate: Option<record_capture::PauseGate>,
) -> Result<(), CutError> {
    capture_system_audio_artifact_inner(out, duration_ms, stop, capture_started, meter, gate)
}

fn capture_system_audio_artifact_inner(
    out: &Path,
    duration_ms: Option<u64>,
    stop: Arc<AtomicBool>,
    capture_started: Instant,
    meter: Option<Arc<record_capture::RollingAudioLevel>>,
    gate: Option<record_capture::PauseGate>,
) -> Result<(), CutError> {
    let capture_dir = out.parent().ok_or_else(|| {
        CutError::new(
            error_codes::IO,
            "system audio could not be saved",
            "the system audio file has no parent folder",
        )
        .with_suggested_action("Report this message to support, then start a new recording.")
    })?;
    // Publish a durable intent marker before the recorder can publish a WAV. If
    // cutd dies after the WAV rename but before its timing receipt, a later polish
    // refuses the incomplete current-format artifact instead of treating it as a
    // legacy zero-offset recording.
    publication::begin_timing_publication(capture_dir)?;
    let capture = if gate.is_some() {
        capture_system_audio_until_with_pause_gate(
            out,
            duration_ms,
            stop,
            capture_started,
            meter.clone(),
            gate,
        )
    } else {
        capture_system_audio_until(out, duration_ms, stop, capture_started, meter.clone())
    };
    if let Some(meter) = meter {
        meter.mark_stopped();
    }
    let capture = match capture {
        Ok(capture) => capture,
        Err(error) => {
            publication::discard_incomplete_timing_publication(out, capture_dir);
            return Err(error);
        }
    };
    let timing = SystemAudioTiming {
        schema: SYSTEM_AUDIO_TIMING_SCHEMA.to_string(),
        first_packet_offset_ms: capture.and_then(|capture| capture.first_packet_offset_ms),
    };
    if let Err(error) = publication::write_timing(capture_dir, &timing) {
        // Do not leave a WAV that legacy placement would incorrectly assume
        // starts at zero if its required timing sidecar was not saved.
        publication::discard_incomplete_timing_publication(out, capture_dir);
        return Err(error);
    }
    if let Err(error) = publication::clear_timing_publication(capture_dir) {
        publication::discard_incomplete_timing_publication(out, capture_dir);
        return Err(error);
    }
    Ok(())
}

pub(crate) fn read_timing(capture_dir: &Path) -> Result<Option<SystemAudioTiming>, CutError> {
    if publication::timing_publication_is_pending(capture_dir)? {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "The system-audio timing publication is incomplete.",
            "the recording's system-audio timing publication is incomplete",
        ).with_suggested_action("Keep this recording's files; restore its matching timing file from backup, or make a new recording with screen_record.start."));
    }
    let path = timing_path(capture_dir);
    if !publication::local_regular_file_or_absent(&path, "inspect system-audio timing")? {
        return Ok(None);
    }
    let file = std::fs::File::open(&path).map_err(|error| timing_read_error(error.kind()))?;
    let metadata = file
        .metadata()
        .map_err(|error| timing_read_error(error.kind()))?;
    if !metadata.is_file() || metadata.len() > MAX_SYSTEM_AUDIO_TIMING_BYTES {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "The system-audio timing exceeds its 64 KiB limit.",
            "the timing file is not a regular file or exceeds 64 KiB",
        ).with_suggested_action("Keep the recording files and restore the matching timing file from backup, or make a new recording."));
    }
    let mut bytes = Vec::new();
    file.take(MAX_SYSTEM_AUDIO_TIMING_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| timing_read_error(error.kind()))?;
    if bytes.len() as u64 > MAX_SYSTEM_AUDIO_TIMING_BYTES {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "The system-audio timing exceeds its 64 KiB limit.",
            "the timing file grew beyond 64 KiB while it was being read",
        ).with_suggested_action("Keep the recording files and restore the matching timing file from backup, or make a new recording."));
    }
    let timing: SystemAudioTiming = serde_json::from_slice(&bytes).map_err(|_| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "The system-audio timing is damaged.",
            "the system-audio timing file cannot be read as valid recording timing",
        ).with_suggested_action("Keep the recording files; restore the matching timing file from backup, or make a new recording with screen_record.start.")
    })?;
    if timing.schema != SYSTEM_AUDIO_TIMING_SCHEMA {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "The system-audio timing format is unsupported.",
            "the system-audio timing file uses a format this version cannot read",
        ).with_suggested_action("Open the recording in the Cut version that made it, or make a new recording with screen_record.start."));
    }
    Ok(Some(timing))
}

pub(super) fn timing_read_error(kind: std::io::ErrorKind) -> CutError {
    let cause = match kind {
        std::io::ErrorKind::NotFound => "The system-audio timing file is missing.",
        std::io::ErrorKind::PermissionDenied => {
            "Cut does not have permission to read the system-audio timing file."
        }
        _ => "The system-audio timing file could not be read.",
    };
    CutError::new(
        error_codes::IO,
        "Cut could not read when the system sound started.",
        cause,
    )
    .with_suggested_action("Make the timing file for this recording available and try again.")
}

pub(crate) fn plan_placement(
    insert_at_ms: u64,
    video_duration_ms: Option<u64>,
    system_duration_ms: Option<u64>,
    timing: Option<&SystemAudioTiming>,
) -> SystemAudioPlacement {
    let Some(timing) = timing else {
        // Older captures began at the recorder clock by contract.
        return match (video_duration_ms, system_duration_ms) {
            (Some(video), Some(system)) if video > 0 => SystemAudioPlacement::Insert {
                at_ms: insert_at_ms,
                source_duration_ms: video.min(system),
            },
            _ => SystemAudioPlacement::Skip {
                warning: "system audio has no probe duration; skipped to avoid an unbounded timeline clip".into(),
            },
        };
    };
    let Some(offset_ms) = timing.first_packet_offset_ms else {
        return SystemAudioPlacement::Skip {
            warning:
                "system audio has no proven first-packet offset; no system-audio clip was inserted"
                    .into(),
        };
    };
    let Some(at_ms) = insert_at_ms.checked_add(offset_ms) else {
        return SystemAudioPlacement::Skip {
            warning: "system-audio packet offset overflowed the timeline position".into(),
        };
    };
    let (Some(video_duration_ms), Some(system_duration_ms)) =
        (video_duration_ms, system_duration_ms)
    else {
        return SystemAudioPlacement::Skip {
            warning: "system audio has no probe duration; skipped to preserve its recorded offset"
                .into(),
        };
    };
    let Some(remaining_video_ms) = video_duration_ms.checked_sub(offset_ms) else {
        return SystemAudioPlacement::Skip {
            warning:
                "system audio started after the recording ended; no system-audio clip was inserted"
                    .into(),
        };
    };
    let source_duration_ms = remaining_video_ms.min(system_duration_ms);
    if source_duration_ms == 0 {
        return SystemAudioPlacement::Skip {
            warning: "system audio has no playable duration after its packet offset".into(),
        };
    }
    SystemAudioPlacement::Insert {
        at_ms,
        source_duration_ms,
    }
}

#[cfg(test)]
mod tests;
