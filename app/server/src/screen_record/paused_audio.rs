//! Derive pause-free sound from the immutable wall-time WAVs of a live take.

use cut_core::store::{plain_file_state, PlainFileState};
use cut_core::{error_codes, CutError};
use record_recovery::{CaptureManifest, IndexedWav, PauseSpan, PauseSpans, RecoveryState};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const RETRY: &str =
    "Keep the original recording files and retry Stop after checking the recording folder.";

fn tail_mic_binding(
    capture_dir: &Path,
    manifest: &CaptureManifest,
    reaches_stop: bool,
) -> Result<String, CutError> {
    let paused = record_recovery::paused_source_binding(capture_dir, manifest).map_err(error)?;
    let stop = if reaches_stop { ":at-stop" } else { "" };
    Ok(format!("shellx-cut/camera-tail-mic/1:{paused}{stop}"))
}

/// Called by the live microphone producer when sealing its private WAV stage.
pub(super) fn camera_tail_mic_producer_binding(
    capture_dir: &Path,
    reaches_stop: bool,
) -> Result<Option<String>, CutError> {
    let manifest = record_recovery::read_manifest(capture_dir).map_err(error)?;
    manifest
        .settings_cuts()
        .iter()
        .any(|cut| {
            cut.screen_end.is_some()
                && cut.camera_presentation
                    == Some(record_recovery::RecordedCameraPresentation::Separate)
        })
        .then(|| tail_mic_binding(capture_dir, &manifest, reaches_stop))
        .transpose()
}

/// The private proof also says whether the producer's last run reached Stop.
pub(super) fn camera_tail_mic_reaches_stop(
    capture_dir: &Path,
    manifest: &CaptureManifest,
    mic: &Path,
) -> Option<bool> {
    // Validate the native PCM extent and RIFF bound before hashing.
    super::switchable_microphone::verified_wav_duration_ms(mic).ok()?;
    [true, false].into_iter().find(|&reaches_stop| {
        tail_mic_binding(capture_dir, manifest, reaches_stop)
            .is_ok_and(|binding| cut_media::cache_trust::trusted_bound(mic, &binding))
    })
}

pub(super) const RECOVERY_MESSAGE: &str =
    "The recording files were kept. Cut could not verify the saved system sound. Contact support for recovery.";
pub(super) const RECOVERY_ACTION: &str =
    "Keep the recording files and contact support for recovery.";

pub(super) struct InterruptedSound {
    wav: IndexedWav,
    shifted_pauses: PauseSpans,
    offset_ms: u64,
    pub(super) estimated: bool,
}

impl InterruptedSound {
    /// The interrupted path is available only through the paused take guard.
    /// The final timing marker stays authoritative for ordinary Stop and Polish.
    pub(super) fn admit(
        capture_dir: &Path,
        manifest: &CaptureManifest,
    ) -> Result<Option<Self>, CutError> {
        if !super::system_audio::has_pending_timing(capture_dir).map_err(|_| recovery_refusal())? {
            return Ok(None);
        }
        let pause_ms = manifest
            .open_pause_start_ms()
            .ok_or_else(recovery_refusal)?;
        if manifest.has_torn_tail()
            || manifest.has_open_segment()
            || manifest.receipt.as_ref().map_or_else(
                || {
                    super::recovery::owner::effective_owner(
                        &manifest.start,
                        &manifest.start.capture_id,
                    ) != record_recovery::OwnerState::Dead
                },
                |receipt| receipt.state == RecoveryState::Complete,
            )
        {
            return Err(recovery_refusal());
        }
        let finished = capture_dir.join("system.wav");
        let from_part = plain_file_state(&finished) == PlainFileState::Missing;
        let input = if from_part {
            super::recovery::audio_parts::only_part(capture_dir, "system-wav")
                .ok_or_else(recovery_refusal)?
        } else {
            finished
        };
        let wav = IndexedWav::open(&input).map_err(|_| recovery_refusal())?;
        let estimated = wav.origin_ms().is_none();
        let offset_ms = if let Some(origin) = wav.origin_ms() {
            origin
        } else {
            // The older PipeWire part has no absolute clock. For the first
            // sealed Pause, the pre-Pause PCM gives a latest possible origin.
            // Use the midpoint only when the entire interval is at most 64 ms
            // (at most 32 ms error, about one frame at 30 fps).
            const MAX_LEGACY_ORIGIN_RANGE_MS: u64 = 64;
            let latest = wav
                .legacy_pipewire_duration_ms()
                .filter(|_| {
                    from_part
                        && manifest.pause_spans().spans().is_empty()
                        && manifest
                            .checkpoints
                            .last()
                            .is_some_and(|cp| cp.facts.end_ms == pause_ms)
                })
                .and_then(|duration| pause_ms.checked_sub(duration))
                .filter(|&range| range <= MAX_LEGACY_ORIGIN_RANGE_MS)
                .ok_or_else(recovery_refusal)?;
            latest / 2
        };
        let shifted_pauses =
            system_pauses(manifest.pause_spans(), offset_ms).map_err(|_| recovery_refusal())?;
        wav.validate_cut(&shifted_pauses)
            .map_err(|_| recovery_refusal())?;
        Ok(Some(Self {
            wav,
            shifted_pauses,
            offset_ms,
            estimated,
        }))
    }

    pub(super) fn save(
        self,
        capture_dir: &Path,
        pauses: &PauseSpans,
        mic: Option<PathBuf>,
    ) -> Result<(Option<PathBuf>, PathBuf, u64), CutError> {
        let mic = mic
            .map(|input| cut(capture_dir, &input, "mic-paused.wav", pauses))
            .transpose()?;
        let system = save_cut(capture_dir, "system-paused.wav", |_, mut file| {
            self.wav
                .cut(&mut file, &self.shifted_pauses)
                .map_err(error)?;
            file.sync_all().map_err(error)
        })?;
        let timing = super::system_audio::SystemAudioTiming::from_offset(self.offset_ms);
        materialize_timing(capture_dir, pauses, timing)?;
        Ok((mic, system, compact_offset(pauses, self.offset_ms)))
    }
}

fn recovery_refusal() -> CutError {
    CutError::new(
        error_codes::INVALID_ARGS,
        RECOVERY_MESSAGE,
        "The indexed system sound could not be matched to the sealed pause.",
    )
    .with_suggested_action(RECOVERY_ACTION)
}

/// A repeat Stop may name the derived mic from its previous reply. Rebuild it
/// from the original recorder leaf and compare the no-replace output below.
pub(super) fn original_mic_input(
    capture_dir: &Path,
    canonical_source: &Path,
    selected: Option<PathBuf>,
) -> Result<Option<PathBuf>, CutError> {
    let root = canonical_source
        .parent()
        .ok_or_else(|| error("source has no capture folder"))?;
    match selected {
        Some(path) if path == root.join("mic-paused.wav") => super::plain_existing_file_under_dir(
            capture_dir,
            &capture_dir.join("mic.wav"),
            "original capture microphone audio",
            RETRY,
        )
        .map(Some),
        Some(path) if path == root.join("mic.wav") => Ok(Some(path)),
        Some(_) => Err(CutError::new(
            error_codes::CONFLICT,
            "The paused recording's microphone source could not be verified.",
            "only the original mic.wav or its verified pause-free derivative is accepted",
        )
        .with_suggested_action(RETRY)),
        None => Ok(None),
    }
}

pub(super) fn materialize(
    capture_dir: &Path,
    pauses: &PauseSpans,
    mic: Option<PathBuf>,
    system: Option<PathBuf>,
    system_timing_path: Option<PathBuf>,
) -> Result<(Option<PathBuf>, Option<PathBuf>, Option<PathBuf>), CutError> {
    let timing = system
        .as_ref()
        .map(|_| super::system_audio::read_timing(capture_dir))
        .transpose()?
        .flatten();
    let system_offset_ms = timing
        .as_ref()
        .and_then(|timing| timing.first_packet_offset_ms);
    let mic = mic
        .map(|input| cut(capture_dir, &input, "mic-paused.wav", pauses))
        .transpose()?;
    let system = system
        .map(|input| {
            let shifted = system_pauses(pauses, system_offset_ms.unwrap_or(0))?;
            cut(capture_dir, &input, "system-paused.wav", &shifted)
        })
        .transpose()?;
    let timing_path = if system.is_some() {
        timing
            .map(|timing| materialize_timing(capture_dir, pauses, timing))
            .transpose()?
    } else {
        system_timing_path
    };
    Ok((mic, system, timing_path))
}

pub(super) fn compact_offset(pauses: &PauseSpans, offset_ms: u64) -> u64 {
    pauses.compact(offset_ms)
}

pub(super) fn optional_compact_offset(
    pauses: Option<&PauseSpans>,
    offset: Option<u64>,
) -> Option<u64> {
    offset.map(|value| pauses.map_or(value, |pauses| compact_offset(pauses, value)))
}

pub(super) fn materialize_timing(
    capture_dir: &Path,
    pauses: &PauseSpans,
    mut timing: super::system_audio::SystemAudioTiming,
) -> Result<PathBuf, CutError> {
    timing.first_packet_offset_ms = timing
        .first_packet_offset_ms
        .map(|offset| compact_offset(pauses, offset));
    let bytes = serde_json::to_vec(&timing).map_err(error)?;
    let final_path = capture_dir.join("system-audio-paused.json");
    let (stage, mut file) =
        record_recovery::create_staging_file(capture_dir, "paused-timing").map_err(error)?;
    let result = (|| {
        file.write_all(&bytes).map_err(error)?;
        file.sync_all().map_err(error)?;
        drop(file);
        publish_or_match(capture_dir, &stage, &final_path)
    })();
    let _ = std::fs::remove_file(&stage);
    result.map(|()| final_path)
}

fn system_pauses(pauses: &PauseSpans, offset_ms: u64) -> Result<PauseSpans, CutError> {
    let spans = pauses
        .spans()
        .iter()
        .filter(|span| span.end_ms > offset_ms)
        .map(|span| {
            PauseSpan::new(
                span.start_ms.saturating_sub(offset_ms),
                span.end_ms - offset_ms,
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(error)?;
    let open = pauses
        .open_start_ms()
        .map(|start| start.saturating_sub(offset_ms));
    PauseSpans::with_open(spans, open).map_err(error)
}

fn cut(
    capture_dir: &Path,
    input: &Path,
    leaf: &str,
    pauses: &PauseSpans,
) -> Result<PathBuf, CutError> {
    save_cut(capture_dir, leaf, |stage, file| {
        drop(file);
        record_recovery::cut_wav_file(input, stage, pauses).map_err(error)?;
        Ok(())
    })
}

fn save_cut(
    capture_dir: &Path,
    leaf: &str,
    write: impl FnOnce(&Path, std::fs::File) -> Result<(), CutError>,
) -> Result<PathBuf, CutError> {
    let final_path = capture_dir.join(leaf);
    let (stage, file) =
        record_recovery::create_staging_file(capture_dir, "paused-sound").map_err(error)?;
    let result =
        write(&stage, file).and_then(|()| publish_or_match(capture_dir, &stage, &final_path));
    // The random stage belongs to this call only. A failed publish keeps both
    // original sound and any earlier derived output for inspection and retry.
    let _ = std::fs::remove_file(&stage);
    result.map(|()| final_path)
}

fn publish_or_match(capture_dir: &Path, stage: &Path, final_path: &Path) -> Result<(), CutError> {
    match record_recovery::publish_new_synced(stage, final_path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {
            let expected = super::capture_artifacts::sha256_file(stage).map_err(error)?;
            let existing = super::plain_existing_file_under_dir(
                capture_dir,
                final_path,
                "pause-free recording sound",
                RETRY,
            )?;
            let actual = super::capture_artifacts::sha256_file(&existing).map_err(error)?;
            if expected != actual {
                return Err(CutError::new(
                    error_codes::CONFLICT,
                    "The saved pause-free sound differs from this recording.",
                    "The existing pause-free sound does not match the original sound and pause spans.",
                )
                .with_suggested_action(RETRY));
            }
            Ok(())
        }
        Err(source) => Err(error(source)),
    }
}

pub(super) fn error(_detail: impl std::fmt::Display) -> CutError {
    CutError::new(
        error_codes::IO,
        "Cut could not save the paused recording's sound.",
        "A sound file could not be written.",
    )
    .with_suggested_action("Check access and free space, then try again.")
}
