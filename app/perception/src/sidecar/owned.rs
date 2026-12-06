//! Owned sidecar adapters for server jobs and render stages.
//!
//! This leaf accepts `cut-media`'s process owner directly, keeping the
//! perception contract independent of the server job crate while ensuring the
//! Python child, its descendants, stdin writer, and diagnostic pipes finish
//! inside the caller's cancellation/deadline budget.

use super::*;

/// Run instruments under one caller-owned operation control.
pub fn run_instruments_owned(
    media_path: &Path,
    receipts_dir: &Path,
    asset_id: &str,
    asset_hash: &str,
    set: InstrumentSet,
    model: Option<&str>,
    control: &cut_media::ffmpeg::OwnedProcessControl,
) -> Result<PerceptionReport, CutError> {
    run_instruments_owned_progress(
        media_path,
        receipts_dir,
        asset_id,
        asset_hash,
        set,
        model,
        None,
        control,
    )
}

/// Progress-aware owned variant of [`super::run_instruments`].
pub fn run_instruments_owned_progress(
    media_path: &Path,
    receipts_dir: &Path,
    asset_id: &str,
    asset_hash: &str,
    set: InstrumentSet,
    model: Option<&str>,
    progress: Option<Arc<SidecarProgress>>,
    control: &cut_media::ffmpeg::OwnedProcessControl,
) -> Result<PerceptionReport, CutError> {
    run_instruments_with_owner(
        media_path,
        receipts_dir,
        asset_id,
        asset_hash,
        set,
        model,
        progress,
        Some(control),
        true,
    )
}

/// Run a caller-owned instrument pass without reading or writing the normal
/// project perception cache. Historic render verification publishes its own
/// immutable receipt and must not create a predictable temporary cache leaf.
pub fn run_instruments_owned_ephemeral(
    media_path: &Path,
    receipts_dir: &Path,
    asset_id: &str,
    asset_hash: &str,
    set: InstrumentSet,
    model: Option<&str>,
    control: &cut_media::ffmpeg::OwnedProcessControl,
) -> Result<PerceptionReport, CutError> {
    run_instruments_with_owner(
        media_path,
        receipts_dir,
        asset_id,
        asset_hash,
        set,
        model,
        None,
        Some(control),
        false,
    )
}

/// Job-owned subject analysis.
pub fn run_subject_owned(
    media_path: &Path,
    asset_hash: &str,
    preset: &str,
    direction: Option<serde_json::Value>,
    control: &cut_media::ffmpeg::OwnedProcessControl,
) -> Result<crate::types::SubjectTrack, CutError> {
    run_subject_with_owner(
        media_path,
        asset_hash,
        preset,
        direction,
        None,
        Some(control),
    )
}

/// Recorded variant of [`run_subject_owned`] that persists `subject` attempts
/// under the caller-provided artifact id without touching source asset cache.
pub fn run_subject_recorded(
    media_path: &Path,
    receipts_dir: &Path,
    artifact_id: &str,
    asset_hash: &str,
    preset: &str,
    direction: Option<serde_json::Value>,
    control: &cut_media::ffmpeg::OwnedProcessControl,
) -> Result<crate::types::SubjectTrack, CutError> {
    run_subject_with_owner(
        media_path,
        asset_hash,
        preset,
        direction,
        Some((receipts_dir, artifact_id)),
        Some(control),
    )
}

pub(super) fn run_subject_with_owner(
    media_path: &Path,
    asset_hash: &str,
    preset: &str,
    direction: Option<serde_json::Value>,
    record: Option<(&Path, &str)>,
    control: Option<&cut_media::ffmpeg::OwnedProcessControl>,
) -> Result<crate::types::SubjectTrack, CutError> {
    let request = serde_json::json!({
        "media_path": media_path.canonicalize().unwrap_or_else(|_| media_path.to_path_buf()),
        "asset_id": "reframe-subject",
        "asset_hash": asset_hash,
        "instruments": ["subject"],
        "subject_preset": preset,
        "direction": direction,
    });
    tracing::info!(
        preset,
        directed = direction.is_some(),
        "running subject instrument"
    );
    let stdout = match record {
        Some((receipts_dir, artifact_id)) => spawn_recorded_with_optional_owner(
            &request,
            receipts_dir,
            artifact_id,
            asset_hash,
            "subject",
            control,
        )?,
        None => spawn_with_optional_owner(&request, control)?,
    };
    let report: PerceptionReport = serde_json::from_str(stdout.trim())
        .map_err(|e| invalid_json("The analysis result could not be read", &stdout, e))?;
    if report.schema != PERCEPTION_SCHEMA {
        return Err(CutError::new(
            error_codes::SIDECAR,
            "The analysis result is from an unsupported version",
            format!("the result version is '{}', expected '{PERCEPTION_SCHEMA}'", report.schema),
        ).with_outside_cause()
        .with_suggested_action("Run the analysis again; if the problem persists, repair captions with system.setup_perception.") );
    }
    report.subject_track.ok_or_else(|| {
        CutError::new(
            error_codes::SIDECAR,
            "No subject track was produced",
            "the analysis result did not include a subject track",
        )
        .with_suggested_action("Try another clip or run the subject analysis again; if it still fails, repair captions with system.setup_perception.")
    })
}

/// Job-owned contact-sheet generation.
pub fn build_contact_sheet_owned(
    media_path: &Path,
    out_dir: &Path,
    preset: &str,
    control: &cut_media::ffmpeg::OwnedProcessControl,
) -> Result<serde_json::Value, CutError> {
    build_contact_sheet_with_owner(media_path, out_dir, preset, None, Some(control))
}

/// Recorded variant of [`build_contact_sheet_owned`].
pub fn build_contact_sheet_recorded(
    media_path: &Path,
    out_dir: &Path,
    preset: &str,
    receipts_dir: &Path,
    artifact_id: &str,
    asset_hash: &str,
    control: &cut_media::ffmpeg::OwnedProcessControl,
) -> Result<serde_json::Value, CutError> {
    build_contact_sheet_with_owner(
        media_path,
        out_dir,
        preset,
        Some((receipts_dir, artifact_id, asset_hash)),
        Some(control),
    )
}

pub(super) fn build_contact_sheet_with_owner(
    media_path: &Path,
    out_dir: &Path,
    preset: &str,
    record: Option<(&Path, &str, &str)>,
    control: Option<&cut_media::ffmpeg::OwnedProcessControl>,
) -> Result<serde_json::Value, CutError> {
    let asset_hash = record.map(|(_, _, h)| h).unwrap_or("");
    let request = serde_json::json!({
        "media_path": media_path.canonicalize().unwrap_or_else(|_| media_path.to_path_buf()),
        "asset_id": "reframe-contact",
        "asset_hash": asset_hash,
        "contact_sheet": out_dir,
        "subject_preset": preset,
    });
    tracing::info!(preset, "building director contact sheet");
    let stdout = match record {
        Some((receipts_dir, artifact_id, asset_hash)) => spawn_recorded_with_optional_owner(
            &request,
            receipts_dir,
            artifact_id,
            asset_hash,
            "contact_sheet",
            control,
        )?,
        None => spawn_with_optional_owner(&request, control)?,
    };
    serde_json::from_str(stdout.trim())
        .map_err(|e| invalid_json("The contact sheet result could not be read", &stdout, e))
}

/// Job-owned output QC-sheet generation.
pub fn build_qc_sheet_owned(
    media_path: &Path,
    out_dir: &Path,
    preset: &str,
    control: &cut_media::ffmpeg::OwnedProcessControl,
) -> Result<serde_json::Value, CutError> {
    build_qc_sheet_with_owner(media_path, out_dir, preset, None, Some(control))
}

/// Recorded variant of [`build_qc_sheet_owned`].
pub fn build_qc_sheet_recorded(
    media_path: &Path,
    out_dir: &Path,
    preset: &str,
    receipts_dir: &Path,
    artifact_id: &str,
    asset_hash: &str,
    control: &cut_media::ffmpeg::OwnedProcessControl,
) -> Result<serde_json::Value, CutError> {
    build_qc_sheet_with_owner(
        media_path,
        out_dir,
        preset,
        Some((receipts_dir, artifact_id, asset_hash)),
        Some(control),
    )
}

pub(super) fn build_qc_sheet_with_owner(
    media_path: &Path,
    out_dir: &Path,
    preset: &str,
    record: Option<(&Path, &str, &str)>,
    control: Option<&cut_media::ffmpeg::OwnedProcessControl>,
) -> Result<serde_json::Value, CutError> {
    let asset_hash = record.map(|(_, _, h)| h).unwrap_or("");
    let request = serde_json::json!({
        "media_path": media_path.canonicalize().unwrap_or_else(|_| media_path.to_path_buf()),
        "asset_id": "reframe-qc",
        "asset_hash": asset_hash,
        "qc_sheet": out_dir,
        "subject_preset": preset,
    });
    tracing::info!(preset, "building director quality check sheet");
    let stdout = match record {
        Some((receipts_dir, artifact_id, asset_hash)) => spawn_recorded_with_optional_owner(
            &request,
            receipts_dir,
            artifact_id,
            asset_hash,
            "qc_sheet",
            control,
        )?,
        None => spawn_with_optional_owner(&request, control)?,
    };
    serde_json::from_str(stdout.trim())
        .map_err(|e| invalid_json("The quality check result could not be read", &stdout, e))
}

fn spawn_with_optional_owner(
    request: &serde_json::Value,
    control: Option<&cut_media::ffmpeg::OwnedProcessControl>,
) -> Result<String, CutError> {
    match control {
        Some(control) => spawn_sidecar_streaming(request, None, Some(control)),
        None => spawn_sidecar(request),
    }
}

fn spawn_recorded_with_optional_owner(
    request: &serde_json::Value,
    receipts_dir: &Path,
    artifact_id: &str,
    asset_hash: &str,
    instrument: &str,
    control: Option<&cut_media::ffmpeg::OwnedProcessControl>,
) -> Result<String, CutError> {
    let attempts = Arc::new(crate::analysis_attempts::AttemptRecorder::new(
        receipts_dir,
        artifact_id,
        asset_hash,
        &[instrument],
        true,
    ));
    attempts.asked();
    let result = spawn_sidecar_streaming_recorded(request, None, control, Some(attempts.clone()));
    attempts.finish(result.as_ref().err());
    result
}

fn invalid_json(message: &str, stdout: &str, error: serde_json::Error) -> CutError {
    CutError::new(
        error_codes::SIDECAR,
        message,
        format!(
            "{error}; first 200 chars: {}",
            stdout.chars().take(200).collect::<String>()
        ),
    )
    .with_outside_cause()
    .with_suggested_action(
        "Run the analysis again; if the result still cannot be read, report this message.",
    )
}
