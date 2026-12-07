//! Pause-free sound files of a finished take, shared by `screen_record.stop`
//! and by the worker of a take that ends by itself.

use std::path::{Path, PathBuf};

use cut_core::CutError;

use super::super::{optional_plain_file_in_dir, plain_existing_file_under_dir};
use super::{capture_candidate, RETRY_CAPTURE_ACTION};

pub(super) type ResolvedSound = (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>);

/// The one step that turns a take's recorded sound into the files the editor
/// uses: a paused take gets its pause-free `mic-paused.wav` and
/// `system-paused.wav` (no-replace, hash-matched, so a repeat is harmless).
/// `screen_record.stop` runs it, and so does the worker of a take that ends by
/// itself, so a caller that never sends Stop gets the same files.
pub(super) fn resolve_sound(
    capture_dir: &Path,
    source_video: &Path,
    pauses: Option<&record_recovery::PauseSpans>,
    audio_raw: Option<&str>,
) -> Result<ResolvedSound, CutError> {
    // A declared audio path is authoritative and must be a contained plain file.
    let mic = match audio_raw {
        Some(raw) => Some(plain_existing_file_under_dir(
            capture_dir,
            &capture_candidate(capture_dir, raw),
            "capture audio",
            RETRY_CAPTURE_ACTION,
        )?),
        None => optional_plain_file_in_dir(
            capture_dir,
            "mic.wav",
            "capture microphone audio",
            RETRY_CAPTURE_ACTION,
        )?,
    };
    let mic = if pauses.is_some() {
        super::super::paused_audio::original_mic_input(capture_dir, source_video, mic)?
    } else {
        mic
    };
    let system = optional_plain_file_in_dir(
        capture_dir,
        "system.wav",
        "capture system audio",
        RETRY_CAPTURE_ACTION,
    )?;
    let system_timing_path = optional_plain_file_in_dir(
        capture_dir,
        crate::screen_record::system_audio::SYSTEM_AUDIO_TIMING_FILE,
        "capture system-audio timing",
        RETRY_CAPTURE_ACTION,
    )?;
    Ok(match pauses {
        Some(pauses) => super::super::paused_audio::materialize(
            capture_dir,
            pauses,
            mic,
            system,
            system_timing_path,
        )?,
        None => (mic, system, system_timing_path),
    })
}

/// Finish a completed take's sound without a Stop request. The caller has
/// already published the take's Complete receipt; an unpaused take has nothing
/// to cut and nothing is written.
pub(crate) fn finish_sound_for_completed_take(
    capture_dir: &Path,
    source_video_raw: &str,
    audio_raw: Option<&str>,
) -> Result<(), CutError> {
    let source_video = plain_existing_file_under_dir(
        capture_dir,
        &capture_candidate(capture_dir, source_video_raw),
        "capture source_video",
        RETRY_CAPTURE_ACTION,
    )?;
    let pauses =
        super::super::paused_take_guard::verified_live_pauses(capture_dir, &source_video, true)?;
    if pauses.is_some() {
        resolve_sound(capture_dir, &source_video, pauses.as_ref(), audio_raw)?;
    }
    Ok(())
}
