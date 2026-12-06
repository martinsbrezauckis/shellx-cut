//! Safe verification and recovery of unsealed camera files beside a take.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use cut_core::{error_codes, CutError};
use record_recovery::{
    list_unsealed_camera_files, verify_media, CameraRecoveryCache, CameraRecoveryCacheEntry,
    ManifestError, UnsealedCameraFile, CAMERA_RECOVERY_CACHE_FILE, CAMERA_RECOVERY_CACHE_SCHEMA,
};
use serde_json::Value;

use super::recovery::private_output::{publish, RunDir};

#[path = "camera_join_recovery.rs"]
mod camera_join_recovery;
pub(crate) use camera_join_recovery::prepare_for_recover;

pub(crate) const RECOVERED_CAMERA_TRACK: &str = "v_camera_recovered";
pub(crate) const CAMERA_RECOVERED_FILE: &str = "camera.recovered.mp4";
const CAMERA_VERIFY_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Default)]
pub(crate) struct CameraRecoveryReport {
    pub(crate) recovered_takes: Vec<(String, PathBuf)>,
    pub(crate) unreadable: Vec<(String, PathBuf)>,
    pub(crate) files: Vec<Value>,
}

enum VerifyOutcome {
    Playable,
    Unreadable,
    ToolUnavailable,
}

fn camera_path(capture_dir: &Path, name: &str) -> PathBuf {
    if name == "camera" {
        capture_dir.join("camera")
    } else if name == ".camera-staging" {
        capture_dir.join(".camera-staging")
    } else if let Some(leaf) = name.strip_prefix(".camera-staging/") {
        capture_dir.join(".camera-staging").join(leaf)
    } else {
        capture_dir.join("camera").join(name)
    }
}

fn run_ffmpeg_remux(source: &Path, dest: &Path) -> Result<bool, VerifyOutcome> {
    super::align_ffmpeg_env();
    let ffmpeg = cut_media::toolpath::ffmpeg();
    let mut cmd = Command::new(&ffmpeg);
    cmd.args(["-v", "error", "-y"]);
    cut_media::ffmpeg::push_ffmpeg_literal_input(&mut cmd, source)
        .map_err(|_| VerifyOutcome::Unreadable)?;
    cmd.args(["-map", "0:v:0", "-c:v", "copy", "-an"])
        .arg(dest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let control = record_render::ffmpeg::ProcessControl::bounded(CAMERA_VERIFY_TIMEOUT, || false);
    let output = record_render::ffmpeg::command_output_with_control(
        &mut cmd,
        &control,
        "recover unsealed camera ffmpeg",
    )
    .map_err(|_| VerifyOutcome::ToolUnavailable)?;
    Ok(output.status.success())
}

fn verify_and_extract(
    capture_dir: &Path,
    entry: &UnsealedCameraFile,
    publish_dest: Option<&Path>,
    preserve_valid_prefix: bool,
) -> Result<VerifyOutcome, CutError> {
    if !entry.readable || entry.usable_bytes == 0 {
        return Ok(VerifyOutcome::Unreadable);
    }
    let src_path = camera_path(capture_dir, &entry.name);
    let parent = src_path.parent().unwrap_or(capture_dir);
    if !record_recovery::is_plain_dir(parent).unwrap_or(false) {
        return Ok(VerifyOutcome::Unreadable);
    }
    let Ok(mut src) = cut_core::store::open_plain_file(&src_path) else {
        return Ok(VerifyOutcome::Unreadable);
    };
    let bytes = src.metadata().map(|meta| meta.len()).unwrap_or(0);
    if entry.usable_bytes > bytes
        || (preserve_valid_prefix && bytes > record_recovery::MAX_CAMERA_RUN_BYTES)
    {
        return Ok(VerifyOutcome::Unreadable);
    }
    let run = RunDir::create(capture_dir).map_err(|_| {
        CutError::new(
            error_codes::IO,
            "the recording folder cannot be written",
            "The recording folder could not be written.",
        )
        .with_suggested_action("check that the project folder is writable, then recover again")
    })?;
    let prefix_path = run.file("camera-prefix.mp4");
    {
        let mut out = File::create(&prefix_path).map_err(|_| {
            CutError::new(
                error_codes::IO,
                "could not stage the camera recording for verification",
                "The camera recording could not be staged for verification.",
            )
            .with_suggested_action(
                "check that the project folder is writable and has free space, then recover again",
            )
        })?;
        let copied =
            std::io::copy(&mut (&mut src).take(entry.usable_bytes), &mut out).map_err(|_| {
                CutError::new(
                    error_codes::IO,
                    "could not read the unsealed camera recording",
                    "The unsealed camera recording could not be read.",
                )
                .with_suggested_action(
                    "keep the recording folder, check that its camera file is readable, then recover again",
                )
            })?;
        if copied == 0 {
            return Ok(VerifyOutcome::Unreadable);
        }
        let _ = out.flush();
    }
    super::align_ffmpeg_env();
    let ffmpeg = cut_media::toolpath::ffmpeg();
    let ffprobe = cut_media::toolpath::ffprobe();
    // Numbered runs may carry native edit lists that trim presentation without
    // removing encoded tail packets. A remux can change that contract before
    // the joiner applies its explicit duration, so keep a playable prefix as-is.
    let prefix_playable = preserve_valid_prefix
        && matches!(
            verify_media(
                &ffmpeg.to_string_lossy(),
                &ffprobe.to_string_lossy(),
                &prefix_path,
            ),
            Ok(facts) if facts.duration_ms > 0 && facts.decoded_video_frames > 0
        );
    let verified_path = if prefix_playable {
        prefix_path
    } else {
        let remuxed_path = run.file("camera-verified.mp4");
        match run_ffmpeg_remux(&prefix_path, &remuxed_path) {
            Ok(true) => {}
            Ok(false) => return Ok(VerifyOutcome::Unreadable),
            Err(outcome) => return Ok(outcome),
        }
        match verify_media(
            &ffmpeg.to_string_lossy(),
            &ffprobe.to_string_lossy(),
            &remuxed_path,
        ) {
            Ok(facts) if facts.duration_ms > 0 && facts.decoded_video_frames > 0 => {}
            Ok(_) => return Ok(VerifyOutcome::Unreadable),
            Err(ManifestError::Invalid(msg)) if msg.contains("playable video contract") => {
                return Ok(VerifyOutcome::Unreadable);
            }
            Err(_) => return Ok(VerifyOutcome::ToolUnavailable),
        }
        remuxed_path
    };
    if let Some(dest) = publish_dest {
        publish(&verified_path, dest).map_err(|refused| {
            CutError::new(
                error_codes::CONFLICT,
                "recovery refused: the recovered camera file could not be saved by its name",
                refused.0,
            )
            .with_suggested_action(
                "delete camera.recovered.mp4 from the recording folder, then recover again",
            )
        })?;
    }
    Ok(VerifyOutcome::Playable)
}

/// Probe unsealed camera files after a failed Stop and cache verified decode
/// readability so process-free `recovery_status` and `pending` reflect it.
pub(crate) fn cache_unsealed_camera_probe(capture_dir: &Path) {
    if super::paused_take_guard::check(capture_dir).is_err() {
        return;
    }
    let entries = list_unsealed_camera_files(capture_dir);
    if entries.is_empty() {
        return;
    }
    let numbered_runs = entries.iter().any(|entry| {
        record_recovery::camera_run_leaf(&entry.name)
            .and_then(record_recovery::camera_run_index)
            .is_some_and(|(_, index)| index > 0)
    });
    // Cache probing must obey the same limits before copying any run bytes.
    let bounded = entries.iter().try_fold(0u64, |total, entry| {
        if record_recovery::camera_run_leaf(&entry.name).is_none() {
            return Some(total);
        }
        let bytes = fs::symlink_metadata(camera_path(capture_dir, &entry.name))
            .ok()?
            .len();
        if bytes > record_recovery::MAX_CAMERA_RUN_BYTES {
            return None;
        }
        total
            .checked_add(bytes)
            .filter(|sum| *sum <= record_recovery::MAX_CAMERA_TOTAL_BYTES)
    });
    if bounded.is_none() {
        return;
    }
    let mut cached = Vec::new();
    for entry in entries {
        let path = camera_path(capture_dir, &entry.name);
        let bytes = fs::symlink_metadata(&path).map(|m| m.len()).unwrap_or(0);
        let readable = if !entry.readable {
            false
        } else {
            let preserve_prefix = record_recovery::camera_run_leaf(&entry.name).is_some()
                && (numbered_runs || entry.name.starts_with(".camera-staging/"));
            match verify_and_extract(capture_dir, &entry, None, preserve_prefix) {
                Ok(VerifyOutcome::Playable) => true,
                Ok(VerifyOutcome::Unreadable) => false,
                Ok(VerifyOutcome::ToolUnavailable) | Err(_) => continue,
            }
        };
        cached.push(CameraRecoveryCacheEntry {
            name: entry.name,
            bytes,
            readable,
            usable_bytes: if readable { entry.usable_bytes } else { 0 },
        });
    }
    if cached.is_empty() {
        return;
    }
    let payload = CameraRecoveryCache {
        schema: CAMERA_RECOVERY_CACHE_SCHEMA.into(),
        files: cached,
    };
    if let Ok(bytes) = serde_json::to_vec_pretty(&payload) {
        let _ =
            record_recovery::replace_synced(&capture_dir.join(CAMERA_RECOVERY_CACHE_FILE), &bytes);
    }
}

pub(crate) const UNREADABLE_CAMERA: &str =
    "An unreadable camera file was kept in the recording folder.";

/// Older recovery removed the pending note after placing the take. An
/// ordinary camera original can still be found beside that completed edit.
pub(super) fn kept_after_legacy_recovery(
    capture_dir: &Path,
    camera_files: Option<&[UnsealedCameraFile]>,
) -> bool {
    use cut_core::store::{plain_file_state, read_bounded_cache, BoundedCacheRead, PlainFileState};

    let BoundedCacheRead::Bytes(bytes) =
        read_bounded_cache(&capture_dir.join(super::recover_take::ADDED_MARKER), 1024)
    else {
        return false;
    };
    let Ok(marker) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    if !marker["added_unix_ms"].is_u64()
        || marker.get("camera_checked").is_some()
        || plain_file_state(&capture_dir.join(super::pending_recordings::NOTHING_RECORDED_MARKER))
            != PlainFileState::Missing
        || plain_file_state(&capture_dir.join(CAMERA_RECOVERED_FILE)) != PlainFileState::Missing
    {
        return false;
    }
    let camera_dir = capture_dir.join("camera");
    if !record_recovery::is_plain_dir(&camera_dir).unwrap_or(false) {
        return false;
    }
    let has_original = |files: &[UnsealedCameraFile]| {
        files.iter().any(|file| {
            file.name != "camera"
                && !file.name.contains(['/', '\\'])
                && plain_file_state(&camera_dir.join(&file.name)) == PlainFileState::Plain
        })
    };
    camera_files.map_or_else(
        || has_original(&list_unsealed_camera_files(capture_dir)),
        has_original,
    )
}

/// `recovery_offered` is the row's own `can_recover` decision: a camera file is
/// "kept for recovery" only where recover would be offered.
pub(crate) fn pending_camera_notice(
    files: &[UnsealedCameraFile],
    recovery_offered: bool,
) -> String {
    let mut parts = Vec::new();
    if recovery_offered && files.iter().any(|file| file.readable) {
        parts.push(
            "Kept for recovery, camera (not finalized). Recover verifies it before adding it.",
        );
    }
    if files.iter().any(|file| !file.readable) {
        parts.push(UNREADABLE_CAMERA);
    }
    parts.join(" ")
}

pub(crate) fn recover_camera_notice(report: &CameraRecoveryReport) -> String {
    let mut parts = Vec::new();
    if !report.recovered_takes.is_empty() {
        parts.push("Includes camera (not finalized).");
    }
    if !report.unreadable.is_empty() {
        parts.push(UNREADABLE_CAMERA);
    }
    if report
        .recovered_takes
        .iter()
        .any(|(name, _)| name.contains(".camera-staging/"))
    {
        parts.push("The recovered camera clip starts at the beginning; its timing against the screen is not verified.");
    }
    parts.join(" ")
}

pub(crate) fn unreadable_camera_detail(unreadable: &[(String, PathBuf)]) -> &'static str {
    if unreadable.is_empty() {
        ""
    } else {
        UNREADABLE_CAMERA
    }
}
