//! What the stitch tells the person about a saved take that is not exact.
//!
//! A check that fails no longer discards the take: it is saved with what was
//! captured and these sentences say what is wrong with it. They are recorded
//! beside the output with its hash, so a later stitch of the same capture
//! (recovery, a repeated Stop) accepts that same file with the same notes.
//! Only notes this engine saved here count: the notes file and the take have
//! origin records outside the capture folder (`cut_media::cache_trust`). Notes
//! that came with a folder from elsewhere never excuse a take that fails the
//! checkpoint contract.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::manifest::{is_plain_regular_file, sha256};
use crate::{ManifestError, MediaFacts};

const NOTES_FILE: &str = "stitch-notes.json";
const NOTES_SCHEMA: &str = "shellx-cut/stitch-notes/1";
const MAX_NOTES_BYTES: u64 = 64 * 1024;
const LOST_PART_NOTE: &str =
    "One screen part could not be read back, so the preceding picture is shown for that time.";
const UNEXPECTED_AUDIO_NOTE: &str = "The saved screen video unexpectedly contains a sound track.";
const FRAME_TIMING_NOTE: &str = "The saved video's frame timing is uneven.";
const FRAME_COUNT_NOTE: &str = "The saved video's frame count differs from its parts.";
const PART_DURATION_NOTE: &str = "The saved video's duration differs from its parts.";
const SCREEN_DURATION_NOTE: &str =
    "The saved video's duration differs from the recorded screen time.";
const UNKNOWN_NOTE: &str = "The saved recording needs review.";

#[derive(Serialize, Deserialize)]
struct Recorded {
    schema: String,
    output: String,
    output_sha256: String,
    notes: Vec<String>,
}

pub(super) fn lost_segment_at(_start_ms: u64, _end_ms: u64, _error: &ManifestError) -> String {
    LOST_PART_NOTE.into()
}

fn replay_note(note: String) -> String {
    // Earlier trusted engine notes included measured values and sometimes a
    // private media error. Repeated Stop admits only the known app sentences.
    if note == LOST_PART_NOTE
        || (note.starts_with("The screen from ")
            && note.contains(
                " could not be read back, so the picture before it is shown for that time (",
            ))
    {
        LOST_PART_NOTE.into()
    } else if note == UNEXPECTED_AUDIO_NOTE {
        UNEXPECTED_AUDIO_NOTE.into()
    } else if note == FRAME_TIMING_NOTE
        || note.starts_with("The saved video's frame timing is uneven:")
    {
        FRAME_TIMING_NOTE.into()
    } else if note == FRAME_COUNT_NOTE
        || (note.starts_with("The saved video has ") && note.contains(", but its parts have "))
    {
        FRAME_COUNT_NOTE.into()
    } else if note == PART_DURATION_NOTE
        || (note.starts_with("The saved video is ") && note.contains(", but its parts add up to "))
    {
        PART_DURATION_NOTE.into()
    } else if note == SCREEN_DURATION_NOTE
        || (note.starts_with("The saved video is ")
            && note.contains(", but the screen was recorded for "))
    {
        SCREEN_DURATION_NOTE.into()
    } else {
        UNKNOWN_NOTE.into()
    }
}

pub(super) fn contract_mismatches(
    media: &MediaFacts,
    admitted: Option<record_core::FrameRate>,
    (parts_ms, parts_frames): (u64, u64),
    elapsed_ms: u64,
    (parts_tolerance_ms, elapsed_tolerance_ms): (u64, u64),
) -> Vec<String> {
    let mut notes = Vec::new();
    if media.has_audio {
        notes.push(UNEXPECTED_AUDIO_NOTE.into());
    }
    if let Some(rate) = admitted {
        if media.avg_frame_rate != Some(rate) || media.r_frame_rate != Some(rate) {
            notes.push(FRAME_TIMING_NOTE.into());
        }
    }
    if media.decoded_video_frames.abs_diff(parts_frames) > 1 {
        notes.push(FRAME_COUNT_NOTE.into());
    }
    if media.duration_ms.abs_diff(parts_ms) > parts_tolerance_ms {
        notes.push(PART_DURATION_NOTE.into());
    }
    if media.duration_ms.abs_diff(elapsed_ms) > elapsed_tolerance_ms {
        notes.push(SCREEN_DURATION_NOTE.into());
    }
    notes
}

pub(super) fn record(
    root: &Path,
    part: &Path,
    output_name: &str,
    notes: &[String],
) -> Result<String, ManifestError> {
    let output_sha256 = sha256(part)?;
    let recorded = Recorded {
        schema: NOTES_SCHEMA.into(),
        output: output_name.into(),
        output_sha256: output_sha256.clone(),
        notes: notes.to_vec(),
    };
    let path = root.join(NOTES_FILE);
    crate::atomic::replace_synced(&path, &serde_json::to_vec(&recorded)?)
        .map_err(|source| ManifestError::Io { path, source })?;
    Ok(output_sha256)
}

/// After the take `output` (whose hash [`record`] returned) is published with
/// notes: record that this engine saved both, so a later stitch here keeps
/// accepting the take with them.
#[cfg(all(test, unix))]
pub(super) fn remember_take(output: &Path, output_sha256: &str) {
    cut_media::cache_trust::remember_hash(output, output_sha256);
    remember_notes(output);
}

pub(super) fn remember_notes(output: &Path) {
    if let Some(root) = output.parent() {
        cut_media::cache_trust::remember(&root.join(NOTES_FILE));
    }
}

/// The notes this engine recorded for exactly this output file, if any.
pub(super) fn recorded_for(root: &Path, output: &Path) -> Option<Vec<String>> {
    let path = root.join(NOTES_FILE);
    if !is_plain_regular_file(&path).ok()?
        || std::fs::metadata(&path).ok()?.len() > MAX_NOTES_BYTES
        || !cut_media::cache_trust::trusted(&path)
    {
        return None;
    }
    let recorded: Recorded = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let name = output.file_name()?.to_str()?;
    let hash = sha256(output).ok()?;
    (recorded.schema == NOTES_SCHEMA
        && recorded.output == name
        && hash == recorded.output_sha256
        && cut_media::cache_trust::trusted_hash(output, &hash))
    .then(|| recorded.notes.into_iter().map(replay_note).collect())
}

const PROGRESS_FILE: &str = "stitch-progress.json";

/// How far a running stitch is, for the person waiting on Stop. Best effort.
pub(super) fn write_progress(root: &Path, parts_done: usize, parts_total: usize) {
    let body = serde_json::json!({ "parts_done": parts_done, "parts_total": parts_total });
    let _ = crate::atomic::replace_synced(&root.join(PROGRESS_FILE), body.to_string().as_bytes());
}

/// `(parts_done, parts_total)` of the capture's stitch, when one has started.
pub fn stitch_progress(root: &Path) -> Option<(u64, u64)> {
    let path = root.join(PROGRESS_FILE);
    if !is_plain_regular_file(&path).ok()? || std::fs::metadata(&path).ok()?.len() > 4096 {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    Some((
        value["parts_done"].as_u64()?,
        value["parts_total"].as_u64()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_part_note_does_not_publish_error_text() {
        let error = ManifestError::Io {
            path: "/marker-secret/capture.manifest.jsonl".into(),
            source: std::io::Error::other("marker-native-error"),
        };
        let note = lost_segment_at(100, 200, &error);
        assert_eq!(
            note,
            "One screen part could not be read back, so the preceding picture is shown for that time."
        );
        assert!(!note.contains("marker-secret"));
        assert!(!note.contains("marker-native-error"));
    }

    #[test]
    fn trusted_legacy_failed_part_note_is_fixed_on_replay() {
        let legacy = "The screen from 0.1 s to 0.2 s could not be read back, so the picture before it is shown for that time (checkpoint I/O at /marker-secret/capture.manifest.jsonl: marker-native-error).";
        let note = replay_note(legacy.into());
        assert_eq!(
            note,
            "One screen part could not be read back, so the preceding picture is shown for that time."
        );
        assert!(!note.contains("marker-secret"));
        assert!(!note.contains("marker-native-error"));
    }

    #[test]
    fn unknown_and_legacy_mismatch_notes_replay_as_fixed_categories() {
        assert_eq!(
            replay_note("/marker-secret/marker-native-error".into()),
            "The saved recording needs review."
        );
        assert_eq!(
            replay_note(
                "The saved video has marker-native-error frames, but its parts have 12.".into()
            ),
            "The saved video's frame count differs from its parts."
        );
    }

    fn media(duration_ms: u64, frames: u64, rate: (u64, u64)) -> MediaFacts {
        MediaFacts {
            duration_ms,
            decoded_video_frames: frames,
            has_audio: false,
            width: None,
            height: None,
            codec_name: None,
            avg_frame_rate: record_core::FrameRate::new(rate.0, rate.1).ok(),
            r_frame_rate: record_core::FrameRate::new(30, 1).ok(),
            color: None,
        }
    }

    #[test]
    fn progress_is_readable_while_the_stitch_runs() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(stitch_progress(dir.path()), None);
        write_progress(dir.path(), 2, 5);
        assert_eq!(stitch_progress(dir.path()), Some((2, 5)));
    }

    #[test]
    fn an_exact_take_has_no_notes_and_each_mismatch_is_named() {
        let thirty = record_core::FrameRate::new(30, 1).ok();
        let exact = media(62_233, 1_867, (30, 1));
        assert!(
            contract_mismatches(&exact, thirty, (62_233, 1_867), 62_233, (120, 1_120)).is_empty()
        );
        let off = media(61_000, 1_830, (1_829, 61));
        let notes = contract_mismatches(&off, thirty, (62_233, 1_867), 64_000, (120, 1_120));
        assert_eq!(off.duration_ms, 61_000);
        assert_eq!(off.decoded_video_frames, 1_830);
        assert_eq!(
            off.avg_frame_rate,
            record_core::FrameRate::new(1_829, 61).ok()
        );
        assert_eq!(
            notes.iter().map(String::as_str).collect::<Vec<_>>(),
            vec![
                "The saved video's frame timing is uneven.",
                "The saved video's frame count differs from its parts.",
                "The saved video's duration differs from its parts.",
                "The saved video's duration differs from the recorded screen time.",
            ]
        );
    }
}
