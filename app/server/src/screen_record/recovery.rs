//! cutd-side lifecycle for durable recording checkpoint manifests.

use std::path::Path;

use crate::dispatch::{parse_args, snapshot};
use crate::state::AppState;
use cut_core::{error_codes, CutError, VerbResult};
use record_recovery::{
    is_plain_dir, is_plain_regular_file, owner_state, read_manifest, recover_interrupted,
    seal_torn_receipt, CaptureStart, ManifestOwner, RecoveryReceipt, RecoveryState, MANIFEST_FILE,
};

pub(crate) mod audio_parts;
pub(crate) mod background;
mod identity;
pub(crate) mod owner;
mod ownership;
pub(crate) mod private_output;
mod seal;
pub(crate) use identity::validate_capture_id;
use ownership::{has_sealed_normal_project, pause_session_ownership, PauseSessionOwnership};
pub(crate) use seal::seal_after_failure;

pub(crate) const CHECKPOINT_INTERVAL_MS: u64 = 15_000;
const MAX_RECOVERY_CAPTURE_ENTRIES: usize = 512;

/// A generated capture may be missing its journal after an interrupted write;
/// older capture names are admitted only when a manifest entry exists. Inspect
/// the entry itself so a dangling or external symlink is still examined and
/// rejected by the ordinary manifest checks.
fn is_capture_candidate(root: &Path, id: &str) -> bool {
    id.starts_with("cap_") || std::fs::symlink_metadata(root.join(MANIFEST_FILE)).is_ok()
}

pub(crate) fn scan_recovery_for_project(project_dir: &Path) -> Result<RecoveryScan, CutError> {
    let Some(cache) = crate::screen_record::containment::existing_cache_dir(project_dir)? else {
        return Ok(RecoveryScan::default());
    };
    let ffmpeg = cut_media::toolpath::ffmpeg();
    let ffprobe = cut_media::toolpath::ffprobe();
    Ok(scan(
        &cache,
        &ffmpeg.to_string_lossy(),
        &ffprobe.to_string_lossy(),
    ))
}

pub(crate) fn startup(project_dir: &Path) -> Result<(), CutError> {
    let scan = scan_recovery_for_project(project_dir)?;
    if !scan.recovered.is_empty() || !scan.failed_closed.is_empty() {
        tracing::info!(recovered = ?scan.recovered, failed_closed = ?scan.failed_closed, "screen-record checkpoint startup scan completed");
    }
    Ok(())
}

#[derive(Debug, Default)]
pub(crate) struct RecoveryScan {
    pub recovered: Vec<String>,
    pub deferred: Vec<String>,
    /// Private classification retained so a v1 checkpoint scan cannot promote
    /// a pause-session capture as an ordinary interrupted capture.
    pub pause_session_deferred: Vec<String>,
    pub failed_closed: Vec<String>,
    /// Captures whose journal failed a check, with what was kept: the typed
    /// fact behind a `manifest_invalid` or a recovery that dropped parts.
    pub journal_problems: Vec<(String, record_recovery::JournalProblem)>,
}

pub(crate) fn begin(
    capture_dir: &Path,
    capture_id: &str,
    cadence: &record_core::CaptureCadence,
) -> Result<(), CutError> {
    let mut start = CaptureStart::new(capture_id, CHECKPOINT_INTERVAL_MS);
    start.output_cadence = Some(cadence.backend_requested);
    ManifestOwner::begin(capture_dir, start)
        .map(|_| ())
        .map_err(|error| checkpoint_error("begin checkpoint manifest", error))
}

pub(crate) fn complete(capture_dir: &Path, source: &Path) -> Result<(), CutError> {
    // A live paused take may publish Complete only after P0's joiner has
    // verified the pause-free source against the durable checkpoint journal.
    // Interrupted recovery still follows the separate fail-closed guard.
    super::paused_take_guard::verified_live_pauses(capture_dir, source, false)?;
    let manifest = read_manifest(capture_dir)
        .map_err(|error| checkpoint_error("read checkpoint manifest", error))?;
    let receipt = RecoveryReceipt {
        state: RecoveryState::Complete,
        recovered_segments: manifest.checkpoints.len() as u64,
        lost_tail_ms: Some(0),
        lost_tail_lower_bound_ms: 0,
        lost_tail_upper_bound_ms: Some(0),
        audio_first_packet_offset_ms: crate::screen_record::system_audio::read_timing(capture_dir)
            .ok()
            .flatten()
            .and_then(|timing| timing.first_packet_offset_ms),
        source: source
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_string),
        note: if let Some(held_ms) = manifest
            .checkpoints
            .last()
            .and_then(|checkpoint| checkpoint.held_last_frame_ms)
        {
            format!(
                "recording finalized with the last verified frame held for {held_ms} ms because the final screen segment received no new frames"
            )
        } else {
            "recording source and project finalized normally".into()
        },
    };
    if manifest.has_torn_tail() {
        return seal_torn_receipt(capture_dir, &receipt)
            .map_err(|error| checkpoint_error("repair torn normal completion receipt", error));
    }
    let mut owner = ManifestOwner::open(capture_dir)
        .map_err(|error| checkpoint_error("open checkpoint manifest", error))?;
    owner
        .publish_receipt(receipt)
        .map_err(|error| checkpoint_error("publish normal recording receipt", error))
}
pub(crate) fn scan(cache: &Path, ffmpeg: &str, ffprobe: &str) -> RecoveryScan {
    let mut scan = RecoveryScan::default();
    let Ok(entries) = std::fs::read_dir(cache) else {
        return scan;
    };
    // Bound directory enumeration itself, including unrelated cache folders.
    for (index, entry) in entries.enumerate() {
        if index >= MAX_RECOVERY_CAPTURE_ENTRIES {
            scan.failed_closed
                .push("capture-scan-limit: exceeded".into());
            break;
        }
        let Ok(entry) = entry else {
            scan.failed_closed
                .push("capture-entry-unavailable: io_error".into());
            continue;
        };
        let root = entry.path();
        if !is_plain_dir(&root).unwrap_or(false) {
            continue;
        }
        let Ok(id) = entry.file_name().into_string() else {
            if std::fs::symlink_metadata(root.join(MANIFEST_FILE)).is_ok() {
                scan.failed_closed
                    .push("capture-id-unavailable: invalid_capture_id".into());
            }
            continue;
        };
        if !is_capture_candidate(&root, &id) {
            continue;
        }
        if validate_capture_id(&id).is_err() {
            scan.failed_closed
                .push("capture-id-unavailable: invalid_capture_id".into());
            continue;
        }
        if super::paused_take_guard::check(&root).is_err() {
            scan.deferred.push(id);
            continue;
        }
        match pause_session_ownership(&root) {
            Ok(PauseSessionOwnership::Present) => {
                scan.pause_session_deferred.push(id.clone());
                scan.deferred.push(id);
                continue;
            }
            Ok(PauseSessionOwnership::Absent) => {}
            Err(error) => {
                failed_closed(&mut scan, &id, "pause_session_ownership_unsafe", &error);
                continue;
            }
        }
        if !is_plain_regular_file(&root.join(MANIFEST_FILE)).unwrap_or(false) {
            scan.failed_closed.push(format!("{id}: manifest_invalid"));
            continue;
        }
        let manifest = match read_manifest(&root) {
            Ok(manifest) => manifest,
            Err(_) => {
                // Read before the unreadable journal is set aside.
                if let Some(problem) = record_recovery::journal_problem(&root) {
                    scan.journal_problems.push((id.clone(), problem));
                }
                let _ = quarantine_invalid_manifest(&root);
                tracing::warn!(
                    capture_id = %id,
                    code = "manifest_invalid"
                );
                scan.failed_closed.push(format!("{id}: manifest_invalid"));
                continue;
            }
        };
        // `project.json` is atomically written only after the backend has
        // verified/published normal source.mp4, immediately before Complete is
        // appended to the manifest. Repair that one crash window first: it is a
        // normal completed recording, not an interrupted capture that should be
        // remuxed to a second recovered.mp4.
        if manifest.receipt.is_none()
            && !manifest.has_open_segment()
            && has_sealed_normal_project(&root)
        {
            if let Err(error) = complete(&root, &root.join("source.mp4")) {
                failed_closed(&mut scan, &id, "normal_completion_seal_failed", &error);
            }
            continue;
        }
        match recover_interrupted(&root, ffmpeg, ffprobe, owner_state(&manifest.start)) {
            Ok(Some(result)) => {
                if let Some(problem) = result.journal_problem {
                    scan.journal_problems.push((id.clone(), problem));
                }
                scan.recovered.push(id)
            }
            Ok(None) if manifest.receipt.is_none() => scan.deferred.push(id),
            Ok(None) => {}
            Err(error) => recovery_failed(&mut scan, &id, &error),
        }
    }
    scan
}
/// `screen_record.recovery_status{after?, limit?}` — expose only the safe,
/// project-scoped recovery receipt projection.  This is deliberately separate
/// from `scan`: asking for status cannot invoke ffmpeg, repair a journal, or
/// change a capture's owner state.
pub(crate) async fn recovery_status_handler(
    state: &AppState,
    args: serde_json::Value,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        after: Option<String>,
        limit: Option<usize>,
    }
    let args: Args = parse_args(args)?;
    if let Some(after) = args.after.as_deref() {
        validate_capture_id(after)?;
    }
    let (_project, _edl, project_dir, _at) = snapshot(state).await?;
    let page = status::for_project(
        &project_dir,
        args.after.as_deref(),
        args.limit.unwrap_or(50),
    )?;
    let result = serde_json::to_value(page).map_err(|_| {
        CutError::new(
            error_codes::IO,
            "could not show recording recovery status",
            "Recording recovery status could not be shown.",
        )
        .with_suggested_action(
            "Report this message to support, then call screen_record.recovery_status again.",
        )
    })?;
    Ok(VerbResult::ok(result))
}

fn quarantine_invalid_manifest(root: &Path) -> Result<std::path::PathBuf, std::io::Error> {
    let source = root.join(MANIFEST_FILE);
    let quarantine = root.join("quarantine");
    if !is_plain_dir(root).unwrap_or(false) || !is_plain_regular_file(&source).unwrap_or(false) {
        return Err(std::io::Error::other(
            "manifest root or source is not a local regular path",
        ));
    }
    std::fs::create_dir_all(&quarantine)?;
    if !is_plain_dir(&quarantine).unwrap_or(false) {
        return Err(std::io::Error::other("quarantine directory is not local"));
    }
    let target = quarantine.join("capture.manifest.invalid.jsonl");
    match std::fs::symlink_metadata(&target) {
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "quarantine target already exists",
            ))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    std::fs::rename(source, &target)?;
    Ok(target)
}

fn checkpoint_error(_stage: &str, _error: impl std::fmt::Display) -> CutError {
    CutError::new(
        error_codes::IO,
        "Recording checkpoints could not be safely published.",
        "recording checkpoints were not safely published",
    )
    .with_suggested_action("check that the project cache is writable, then retry recording")
}

fn failed_closed(scan: &mut RecoveryScan, id: &str, code: &str, _error: &impl std::fmt::Display) {
    tracing::warn!(capture_id = %id, failure_code = code);
    scan.failed_closed.push(format!("{id}: {code}"));
}

fn recovery_failed(scan: &mut RecoveryScan, id: &str, error: &record_recovery::ManifestError) {
    if let record_recovery::ManifestError::StitchLimit(reason) = error {
        tracing::warn!(capture_id = %id, failure_code = "stitch_limit");
        scan.failed_closed.push(format!("{id}: {reason}"));
    } else {
        failed_closed(scan, id, "recovery_failed", error);
    }
}

mod status;
#[cfg(test)]
pub(crate) use status::status_page;
#[cfg(test)]
mod camera_tests;
#[cfg(test)]
mod manifest_safety_tests;
#[cfg(test)]
mod render_status_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod admission_tests;
