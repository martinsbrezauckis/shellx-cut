//! Refuse recovery until paused sound and marker times are compacted together.

use std::path::{Path, PathBuf};

use cut_core::{error_codes, CutError};
use serde_json::{json, Value};

use super::pending_recordings::Note;

pub(crate) const MESSAGE: &str = "This recording was paused. This version of ShellX Cut cannot recover a paused recording yet. Its folder is kept.";
const ACTION: &str = "Keep the recording folder; do not retry.";
const INCOMPLETE_STOP: &str = "the paused recording has no complete, intact receipt";

pub(crate) fn check(capture_dir: &Path) -> Result<(), CutError> {
    // Interrupted recovery still needs the coordinated sound and marker cut.
    if record_recovery::read_manifest(capture_dir).is_ok_and(|manifest| manifest.has_pauses())
        || requires_pause_proof(capture_dir)
    {
        return Err(CutError::new(
            error_codes::CONFLICT,
            MESSAGE,
            "The pause spans have not been applied to this recording's sound.",
        )
        .with_suggested_action(ACTION));
    }
    Ok(())
}

/// Direct recovery can use verified native checkpoints for settings cuts or
/// a take that ended with an ordinary pause still open.
pub(super) fn recoverable_pause_manifest(
    capture_dir: &Path,
) -> Result<Option<record_recovery::CaptureManifest>, CutError> {
    let candidate = record_recovery::read_manifest(capture_dir).ok();
    if let Some(manifest) = candidate.filter(|manifest| {
        !manifest.settings_cuts().is_empty() || plain_pause_candidate(capture_dir, manifest)
    }) {
        let root = canonical_root(capture_dir)?;
        validate_capture_identity(&root, &manifest)?;
        if manifest.checkpoints.is_empty() {
            return Err(refusal("the recording has no verified screen checkpoints"));
        }
        return Ok(Some(manifest));
    }
    check(capture_dir)?;
    Ok(None)
}

fn plain_pause_candidate(capture_dir: &Path, manifest: &record_recovery::CaptureManifest) -> bool {
    if manifest.open_pause_start_ms().is_none()
        || manifest.checkpoints.is_empty()
        || manifest.has_open_segment()
        || super::capture_registry::is_capture_active(&manifest.start.capture_id)
        || !std::fs::symlink_metadata(
            capture_dir.join(record_recovery::RECORDING_SESSION_JOURNAL_FILE),
        )
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        return false;
    }
    let Some(receipt) = &manifest.receipt else {
        // A dead owner can be sealed by the existing verified checkpoint path.
        return true;
    };
    if manifest.has_torn_tail() {
        return false;
    }
    let source = match (&receipt.state, receipt.source.as_deref()) {
        (record_recovery::RecoveryState::Complete, Some("source.mp4")) => "source.mp4",
        (
            record_recovery::RecoveryState::Recovered | record_recovery::RecoveryState::Quarantined,
            Some("recovered.mp4"),
        ) => "recovered.mp4",
        _ => return false,
    };
    // The offer uses the producer's presence record only. Before import the
    // exact source bytes still have to match the checkpoint and pause binding.
    record_recovery::paused_source_origin_recorded(&capture_dir.join(source))
}

/// Project notices can offer the plain-pause case without routing other
/// paused recordings through the existing background scanner.
pub(super) fn project_recovery_refusal(capture_dir: &Path) -> Option<&'static str> {
    // The same decision `screen_record.recover` takes first
    // (`recoverable_pause_manifest`), and the same sound admission its
    // `collect` applies to every admitted paused manifest, settings cuts
    // included: whatever recover goes on with is not refused here.
    match recoverable_pause_manifest(capture_dir) {
        Ok(None) => None,
        Ok(Some(manifest)) => super::paused_audio::InterruptedSound::admit(capture_dir, &manifest)
            .err()
            .map(|_| super::paused_audio::RECOVERY_MESSAGE),
        _ => Some(MESSAGE),
    }
}

/// Status can use producer-recorded metadata after checking the pause facts.
pub(super) fn completed_project_refusal(capture_dir: &Path) -> Option<&'static str> {
    match live_pause_source(capture_dir, &capture_dir.join("source.mp4"), true) {
        Ok(None) => None,
        Ok(Some((root, source, manifest)))
            if record_recovery::source_origin_stat_matches(&root, &manifest, &source)
                .unwrap_or(false) =>
        {
            None
        }
        _ => Some(MESSAGE),
    }
}

/// Recover only a producer-owned source against the exact admitted cuts and
/// pauses. The receipt is path-free and does not by itself establish origin.
pub(super) fn admit_recovered_source(
    capture_dir: &Path,
    manifest: &record_recovery::CaptureManifest,
    source: &Path,
) -> Result<(), CutError> {
    let root = canonical_root(capture_dir)?;
    validate_capture_identity(&root, manifest)?;
    if source != capture_dir.join("source.mp4") && source != capture_dir.join("recovered.mp4") {
        return Err(refusal("the recovery receipt names a different source"));
    }
    if !record_recovery::source_origin_matches(&root, manifest, source)
        .map_err(|_| refusal("The saved screen source could not be verified."))?
    {
        return Err(refusal(
            "the recovered screen source differs from its producer record",
        ));
    }
    Ok(())
}

/// Refuse an interrupted paused take before parsing its project or removing its
/// pending note. Completed live takes continue to the full source proof below.
pub(crate) fn check_stop_completion(capture_dir: &Path) -> Result<(), CutError> {
    if let Ok(manifest) = record_recovery::read_manifest(capture_dir) {
        if manifest.has_pauses() {
            if manifest.has_torn_tail()
                || manifest.has_open_segment()
                || !manifest.receipt.as_ref().is_some_and(|receipt| {
                    receipt.state == record_recovery::RecoveryState::Complete
                        && receipt.source.as_deref() == Some("source.mp4")
                })
            {
                return Err(refusal(INCOMPLETE_STOP));
            }
            return Ok(());
        }
    }
    reject_missing_pause_facts(capture_dir)
}

pub(crate) fn stop_publication_timeout(capture_dir: &Path) -> Option<CutError> {
    (requires_pause_proof(capture_dir)
        || record_recovery::read_manifest(capture_dir).is_ok_and(|manifest| manifest.has_pauses()))
    .then(|| refusal(INCOMPLETE_STOP))
}

/// Admit the producer's already-bound source before its project projection
/// becomes visible to Stop. The producer owns the origin record at publication.
pub(crate) fn admit_live_source(capture_dir: &Path, source: &Path) -> Result<(), CutError> {
    let root = canonical_root(capture_dir)?;
    let manifest = record_recovery::read_manifest(&root)
        .map_err(|_| refusal("The recording journal could not be read."))?;
    if !manifest.has_pauses() {
        reject_missing_pause_facts(&root)?;
        return Ok(()); // Ordinary captures keep their previous fast path.
    }
    let receipt_is_complete = manifest.receipt.as_ref().is_none_or(|receipt| {
        receipt.state == record_recovery::RecoveryState::Complete
            && receipt.source.as_deref() == Some("source.mp4")
    });
    if !receipt_is_complete || manifest.has_torn_tail() || manifest.has_open_segment() {
        return Err(refusal(
            "the paused capture has an incomplete or conflicting journal",
        ));
    }
    let source = canonical_source(&root, source)?;
    if manifest.checkpoints.is_empty() {
        return Err(refusal("the paused capture has no screen checkpoints"));
    }
    validate_capture_identity(&root, &manifest)?;
    if !record_recovery::source_origin_matches(&root, &manifest, &source)
        .map_err(|_| refusal("The saved screen source could not be verified."))?
    {
        return Err(refusal(
            "the producer did not publish this source for these pause and checkpoint facts",
        ));
    }
    Ok(())
}

/// Admit a completed live take only when its finalized source is the exact
/// bytes recorded by the producer for these checkpoint and pause facts.
pub(crate) fn verified_live_pauses(
    capture_dir: &Path,
    source: &Path,
    require_complete_receipt: bool,
) -> Result<Option<record_recovery::PauseSpans>, CutError> {
    Ok(
        verified_live_manifest(capture_dir, source, require_complete_receipt)?
            .map(|manifest| manifest.pause_spans().clone()),
    )
}

pub(crate) struct LiveBakeSound {
    pub(crate) mic: Option<std::path::PathBuf>,
    pub(crate) camera_tail_mic: Option<CameraTailMic>,
    pub(crate) system: Option<std::path::PathBuf>,
    pub(crate) timing: Option<super::system_audio::SystemAudioTiming>,
}

pub(crate) struct CameraTailMic {
    pub(crate) duration_ms: u64,
    pub(crate) reaches_stop: bool,
}

/// Both automatic and explicit timeline import consume the compacted sound
/// beside the pair's verified source. Regeneration is hash-checked and never
/// overwrites the original sound or an earlier pause derivative.
pub(crate) fn completed_bake_sound(
    capture_dir: &Path,
    source: &Path,
    separate_camera_tail: bool,
) -> Result<LiveBakeSound, CutError> {
    let manifest = verified_live_manifest(capture_dir, source, true)?;
    let mic = super::optional_plain_file_in_dir(
        capture_dir,
        "mic.wav",
        "recording microphone audio",
        ACTION,
    )?;
    let system = super::optional_plain_file_in_dir(
        capture_dir,
        "system.wav",
        "recording system audio",
        ACTION,
    )?;
    let mic_reaches_stop = mic
        .as_deref()
        .filter(|_| separate_camera_tail)
        .map(|mic| {
            manifest
                .as_ref()
                .and_then(|manifest| {
                    super::paused_audio::camera_tail_mic_reaches_stop(capture_dir, manifest, mic)
                })
                .ok_or_else(|| {
                    CutError::new(
                        error_codes::CONFLICT,
                        "The camera-only recording's microphone could not be verified.",
                        "The microphone WAV does not match the recording's producer proof.",
                    )
                    .with_suggested_action(
                        "Keep the original recording folder. Its saved files are still available.",
                    )
                })
        })
        .transpose()?;
    super::optional_plain_file_in_dir(
        capture_dir,
        super::system_audio::SYSTEM_AUDIO_TIMING_FILE,
        "recording system-audio timing",
        ACTION,
    )?;
    let mut timing = if system.is_some() {
        super::system_audio::read_timing(capture_dir)?
    } else {
        None
    };
    let (mic, system) =
        if let Some(pauses) = manifest.as_ref().map(|manifest| manifest.pause_spans()) {
            if let Some(timing) = timing.as_mut() {
                timing.first_packet_offset_ms = super::paused_audio::optional_compact_offset(
                    Some(pauses),
                    timing.first_packet_offset_ms,
                );
            }
            let (mic, system, _) =
                super::paused_audio::materialize(capture_dir, pauses, mic, system, None)?;
            (mic, system)
        } else {
            (mic, system)
        };
    let camera_tail_mic = mic
        .as_deref()
        .zip(mic_reaches_stop)
        .map(|(mic, reaches_stop)| {
            super::switchable_microphone::verified_wav_duration_ms(mic).map(|duration_ms| {
                CameraTailMic {
                    duration_ms,
                    reaches_stop,
                }
            })
        })
        .transpose()?
        .filter(|mic| mic.duration_ms > 0);
    Ok(LiveBakeSound {
        mic,
        camera_tail_mic,
        system,
        timing,
    })
}

#[derive(Default)]
pub(crate) struct RecordedCameraCuts {
    pub(crate) start_presentation: Option<record_recovery::RecordedCameraPresentation>,
    pub(crate) cuts: Vec<record_recovery::SettingsCut>,
}

pub(crate) fn verified_live_layout_cuts(
    capture_dir: &Path,
    source: &Path,
) -> Result<RecordedCameraCuts, CutError> {
    if source.file_name() != Some(std::ffi::OsStr::new("source.mp4")) {
        return Ok(RecordedCameraCuts::default());
    }
    let Some(manifest) = verified_live_manifest(capture_dir, source, true)? else {
        return Ok(RecordedCameraCuts::default());
    };
    let start_presentation = match cut_core::store::read_bounded_cache(
        &capture_dir.join(".capture.json"),
        1024 * 1024,
    ) {
        cut_core::store::BoundedCacheRead::Bytes(bytes) => serde_json::from_slice::<Value>(&bytes)
            .ok()
            .filter(|marker| {
                marker["capture_id"].as_str() == Some(manifest.start.capture_id.as_str())
            })
            .and_then(|marker| serde_json::from_value(marker["camera_presentation"].clone()).ok()),
        _ => None,
    };
    Ok(RecordedCameraCuts {
        start_presentation,
        cuts: manifest.settings_cuts().to_vec(),
    })
}

pub(super) fn verified_live_manifest(
    capture_dir: &Path,
    source: &Path,
    require_complete_receipt: bool,
) -> Result<Option<record_recovery::CaptureManifest>, CutError> {
    let Some((root, source, manifest)) =
        live_pause_source(capture_dir, source, require_complete_receipt)?
    else {
        return Ok(None);
    };
    if !record_recovery::source_origin_matches(&root, &manifest, &source)
        .map_err(|_| refusal("The saved screen source could not be verified."))?
    {
        return Err(refusal(
            "the finalized screen source differs from its producer record",
        ));
    }
    Ok(Some(manifest))
}

fn live_pause_source(
    capture_dir: &Path,
    source: &Path,
    require_complete_receipt: bool,
) -> Result<Option<(PathBuf, PathBuf, record_recovery::CaptureManifest)>, CutError> {
    let journal = capture_dir.join(record_recovery::MANIFEST_FILE);
    if std::fs::symlink_metadata(&journal)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        reject_missing_pause_facts(capture_dir)?;
        return Ok(None); // An unmarked legacy capture has no pause journal.
    }
    let root = canonical_root(capture_dir)?;
    let manifest = record_recovery::read_manifest(&root)
        .map_err(|_| refusal("The recording journal could not be read."))?;
    if !manifest.has_pauses() {
        reject_missing_pause_facts(&root)?;
        return Ok(None);
    }
    if manifest.has_torn_tail() || manifest.has_open_segment() {
        return Err(refusal(
            "the paused recording's journal is unfinished or damaged",
        ));
    }
    if require_complete_receipt
        && !manifest.receipt.as_ref().is_some_and(|receipt| {
            receipt.state == record_recovery::RecoveryState::Complete
                && receipt.source.as_deref() == Some("source.mp4")
        })
    {
        return Err(refusal("the paused recording has no complete receipt"));
    }
    let source = canonical_source(&root, source)?;
    validate_capture_identity(&root, &manifest)?;
    Ok(Some((root, source, manifest)))
}

fn requires_pause_proof(capture_dir: &Path) -> bool {
    // Query the producer's fixed name, independently of a substituted source
    // or a missing/rewritten manifest. A marker requires proof; it grants none.
    record_recovery::paused_source_origin_recorded(&capture_dir.join("source.mp4"))
}

fn reject_missing_pause_facts(capture_dir: &Path) -> Result<(), CutError> {
    if requires_pause_proof(capture_dir) {
        return Err(refusal(
            "this source was paused, but its pause journal is missing or changed",
        ));
    }
    Ok(())
}

fn canonical_root(capture_dir: &Path) -> Result<std::path::PathBuf, CutError> {
    let root = capture_dir
        .canonicalize()
        .map_err(|_| refusal("The recording folder could not be accessed."))?;
    if !record_recovery::is_plain_dir(&root)
        .map_err(|_| refusal("The recording folder could not be accessed."))?
    {
        return Err(refusal("the recording folder is not a local directory"));
    }
    Ok(root)
}

fn canonical_source(root: &Path, source: &Path) -> Result<std::path::PathBuf, CutError> {
    if !record_recovery::is_plain_regular_file(source)
        .map_err(|_| refusal("The saved screen source could not be verified."))?
    {
        return Err(refusal("the screen source is not a local regular file"));
    }
    let source = source
        .canonicalize()
        .map_err(|_| refusal("The saved screen source could not be verified."))?;
    if source != root.join("source.mp4") {
        return Err(refusal(
            "the screen source is not this capture's source.mp4",
        ));
    }
    Ok(source)
}

fn validate_capture_identity(
    root: &Path,
    manifest: &record_recovery::CaptureManifest,
) -> Result<(), CutError> {
    let capture_id = root
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| refusal("the capture folder has no valid identity"))?;
    if manifest.start.capture_id != capture_id {
        return Err(refusal("the checkpoint journal belongs to another capture"));
    }
    Ok(())
}

fn refusal(detail: &str) -> CutError {
    CutError::new(error_codes::CONFLICT, MESSAGE, detail).with_suggested_action(ACTION)
}

pub(crate) fn pending_row(note: &Note, project_name: &str, folder: &Path) -> Value {
    json!({
        "capture_id": note.capture_id,
        "project_path": note.project_dir.display().to_string(),
        "project_name": project_name,
        "started_unix_ms": note.started_unix_ms,
        "situation": "interrupted",
        "added_to_timeline": note.added_to_timeline,
        "can_recover": false,
        "recovery_state": null,
        "checkpoints": null,
        "files_folder": folder.display().to_string(),
        "message": MESSAGE,
        "suggested_action": ACTION,
    })
}
