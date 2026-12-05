//! Validated capture artifacts consumed by `screen_record.stop`.

use std::io::Read;
use std::path::{Path, PathBuf};

use cut_core::CutError;
use record_core::CameraArtifact;
use sha2::{Digest, Sha256};

use super::{camera_join, optional_plain_file_in_dir, plain_existing_file_under_dir};

mod camera_timing;
pub(crate) use camera_timing::verified_camera_end;

const RETRY_CAPTURE_ACTION: &str =
    "discard the incomplete capture or retry recording before requesting screen_record.stop";
const MAX_CAPTURE_PROJECT_JSON_BYTES: u64 = 4 * 1024 * 1024;

pub(crate) struct StopArtifacts {
    pub(crate) source_video: PathBuf,
    /// New authoritative camera contract, retained with its relative artifact
    /// leaf while `video_path` is the already-contained resolved file.
    pub(crate) camera: Option<ValidatedCameraArtifact>,
    /// Legacy compatibility path consumed by existing webcam-overlay autoedit.
    pub(crate) webcam: Option<String>,
    pub(crate) studio_events: Option<String>,
    pub(crate) mic: Option<PathBuf>,
    pub(crate) system: Option<PathBuf>,
    pub(crate) system_timing: Option<String>,
    pauses: Option<record_recovery::PauseSpans>,
}

pub(crate) struct ValidatedCameraArtifact {
    pub(crate) artifact: CameraArtifact,
    pub(crate) video_path: PathBuf,
}

pub(crate) struct RawMuxInputs {
    pub(crate) source_video: PathBuf,
    pub(crate) mic: Option<PathBuf>,
    pub(crate) system: Option<PathBuf>,
    pub(crate) system_offset_ms: Option<u64>,
}

/// Resolve optional leaves before publication or ffmpeg. Missing leaves stay
/// absent; links, reparse points and other non-regular files fail closed.
pub(crate) fn resolve_stop_artifacts(
    capture_dir: &Path,
    source_video_raw: &str,
    camera_artifacts: impl IntoIterator<Item = CameraArtifact>,
    webcam_video_raw: Option<&str>,
    audio_raw: Option<&str>,
) -> Result<StopArtifacts, CutError> {
    let source_video = plain_existing_file_under_dir(
        capture_dir,
        &capture_candidate(capture_dir, source_video_raw),
        "capture source_video",
        RETRY_CAPTURE_ACTION,
    )?;
    let pauses = super::paused_take_guard::verified_live_pauses(capture_dir, &source_video, true)?;
    let camera = camera_join::resolve(capture_dir, camera_artifacts)?;
    let webcam = if let Some(camera) = camera.as_ref() {
        Some(camera.video_path.display().to_string())
    } else {
        webcam_video_raw
            .map(|raw| {
                plain_existing_file_under_dir(
                    capture_dir,
                    &capture_candidate(capture_dir, raw),
                    "capture webcam_video",
                    "discard the incomplete camera stream or retry recording before requesting screen_record.stop",
                )
                .map(|path| path.display().to_string())
            })
            .transpose()?
    };
    // Admit the live newline journal or legacy JSON as a contained plain file;
    // never follow a link or reparse point.
    let studio_events_path = optional_plain_file_in_dir(
        capture_dir,
        crate::screen_record_studio::STUDIO_EVENTS_FILENAME,
        "Studio event metadata",
        RETRY_CAPTURE_ACTION,
    )?
    .or(optional_plain_file_in_dir(
        capture_dir,
        crate::screen_record_studio::LEGACY_STUDIO_EVENTS_FILENAME,
        "legacy Studio event metadata",
        RETRY_CAPTURE_ACTION,
    )?);
    let studio_events = studio_events_path
        .as_deref()
        .map(|path| {
            crate::screen_record_studio::read_studio_events(path)?;
            Ok::<_, CutError>(path.display().to_string())
        })
        .transpose()?;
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
        super::paused_audio::original_mic_input(capture_dir, &source_video, mic)?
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
    let (mic, system, system_timing_path) = match pauses.as_ref() {
        Some(pauses) => {
            super::paused_audio::materialize(capture_dir, pauses, mic, system, system_timing_path)?
        }
        None => (mic, system, system_timing_path),
    };

    Ok(StopArtifacts {
        source_video,
        camera,
        webcam,
        studio_events,
        mic,
        system,
        system_timing: system_timing_path.map(|path| path.display().to_string()),
        pauses,
    })
}

/// Validate CameraArtifact@1, containment and the finalized SHA-256.
/// Core rejects traversal; this boundary requires a matching plain file.
pub(crate) fn resolve_camera_artifact(
    capture_dir: &Path,
    artifact: CameraArtifact,
) -> Result<ValidatedCameraArtifact, CutError> {
    artifact.validate().map_err(|_| {
        CutError::new(
            cut_core::error_codes::INVALID_ARGS,
            "capture camera_artifact is invalid",
            "The camera recording information is invalid.",
        )
        .with_suggested_action(
            "discard the incomplete camera artifact or retry recording before requesting screen_record.stop",
        )
    })?;
    let expected_capture_id = capture_dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            CutError::new(
                cut_core::error_codes::INVALID_ARGS,
                "the recording folder has no valid name",
                "the recording folder name is missing or cannot be read",
            )
            .with_suggested_action(
                "Keep the recording folder and report its location to support before trying again.",
            )
        })?;
    if artifact.capture_id != expected_capture_id {
        return Err(CutError::new(
            cut_core::error_codes::INVALID_ARGS,
            "capture camera artifact identity does not match its capture directory",
            "The camera recording does not belong to this take.",
        )
        .with_suggested_action(
            "discard the mismatched camera artifact or retry recording before requesting screen_record.stop",
        ));
    }
    let video_path = plain_existing_file_under_dir(
        capture_dir,
        &capture_dir.join(&artifact.video),
        "capture camera artifact",
        "discard the incomplete camera artifact or retry recording before requesting screen_record.stop",
    )?;
    let actual = sha256_file(&video_path).map_err(|_| {
        CutError::new(
            cut_core::error_codes::IO,
            "could not check the camera recording",
            "The camera recording file could not be accessed.",
        )
        .with_suggested_action(
            "discard the incomplete camera artifact or retry recording before requesting screen_record.stop",
        )
    })?;
    if actual != artifact.media.sha256 {
        return Err(CutError::new(
            cut_core::error_codes::INVALID_ARGS,
            "capture camera artifact integrity check failed",
            "The camera recording differs from its saved information.",
        )
        .with_suggested_action(
            "discard the modified camera artifact or retry recording before requesting screen_record.stop",
        ));
    }
    Ok(ValidatedCameraArtifact {
        artifact,
        video_path,
    })
}

/// Read the finalized camera artifact for polish to import as an editable clip.
pub(crate) fn camera_artifact_for_capture(
    capture_dir: &Path,
) -> Result<Option<ValidatedCameraArtifact>, CutError> {
    let Some(project_path) = optional_plain_file_in_dir(
        capture_dir,
        "project.json",
        "capture project metadata",
        RETRY_CAPTURE_ACTION,
    )?
    else {
        return Ok(None);
    };
    let file = std::fs::File::open(&project_path).map_err(|_| {
        CutError::new(
            cut_core::error_codes::IO,
            "could not read capture project metadata",
            "The recording information file could not be accessed.",
        )
        .with_suggested_action("Check access to the named recording file, then try again.")
    })?;
    let mut bytes = Vec::new();
    file.take(MAX_CAPTURE_PROJECT_JSON_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| {
            CutError::new(
                cut_core::error_codes::IO,
                "could not read capture project metadata",
                "The recording information file could not be accessed.",
            )
            .with_suggested_action("Check access to the named recording file, then try again.")
        })?;
    if bytes.len() as u64 > MAX_CAPTURE_PROJECT_JSON_BYTES {
        return Err(CutError::new(
            cut_core::error_codes::INVALID_ARGS,
            "the recording information file is too large",
            "the recording information exceeds the allowed size",
        )
        .with_suggested_action(
            "Keep the recording folder and report its location to support before trying again.",
        ));
    }
    let project: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| {
        CutError::new(
            cut_core::error_codes::INVALID_ARGS,
            "capture project metadata is not valid JSON",
            "The recording information file could not be read.",
        )
        .with_suggested_action("Restore the recording information file from a known good copy, or keep the folder and ask support for help.")
    })?;
    let Some(raw) = project.get("camera_artifact").cloned() else {
        return Ok(None);
    };
    let artifact: CameraArtifact = serde_json::from_value(raw).map_err(|_| {
        CutError::new(
            cut_core::error_codes::INVALID_ARGS,
            "capture project metadata camera_artifact is invalid",
            "The camera recording information is invalid.",
        )
        .with_suggested_action("Restore the recording information file from a known good copy, or keep the folder and ask support for help.")
    })?;
    resolve_camera_artifact(capture_dir, artifact).map(Some)
}

pub(super) fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

impl StopArtifacts {
    /// Reuse the already-validated local inputs for raw muxing.
    pub(crate) fn raw_mux_inputs(&self, capture_dir: &Path) -> Result<RawMuxInputs, CutError> {
        let timing = self
            .system
            .as_ref()
            .map(|_| crate::screen_record::system_audio::read_timing(capture_dir))
            .transpose()?
            .flatten();
        let mut system = self.system.clone();
        if timing
            .as_ref()
            .is_some_and(|timing| timing.first_packet_offset_ms.is_none())
        {
            system = None;
        }
        Ok(RawMuxInputs {
            source_video: self.source_video.clone(),
            mic: self.mic.clone(),
            system,
            system_offset_ms: super::paused_audio::optional_compact_offset(
                self.pauses.as_ref(),
                timing.and_then(|timing| timing.first_packet_offset_ms),
            ),
        })
    }
}

fn capture_candidate(capture_dir: &Path, raw: &str) -> PathBuf {
    let raw = Path::new(raw);
    if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        capture_dir.join(raw)
    }
}
