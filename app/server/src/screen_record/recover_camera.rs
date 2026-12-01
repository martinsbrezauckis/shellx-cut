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
use serde_json::{json, Value};

use super::recovery::private_output::{publish, RunDir};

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
) -> Result<VerifyOutcome, CutError> {
    if !entry.readable || entry.usable_bytes == 0 {
        return Ok(VerifyOutcome::Unreadable);
    }
    let src_path = camera_path(capture_dir, &entry.name);
    let Ok(mut src) = cut_core::store::open_plain_file(&src_path) else {
        return Ok(VerifyOutcome::Unreadable);
    };
    let run = RunDir::create(capture_dir).map_err(|error| {
        CutError::new(
            error_codes::IO,
            "the recording folder cannot be written",
            error.to_string(),
        )
        .with_suggested_action("check that the project folder is writable, then recover again")
    })?;
    let prefix_path = run.file("camera-prefix.mp4");
    {
        let mut out = File::create(&prefix_path).map_err(|error| {
            CutError::new(
                error_codes::IO,
                "could not stage the camera recording for verification",
                error.to_string(),
            )
        })?;
        let copied =
            std::io::copy(&mut (&mut src).take(entry.usable_bytes), &mut out).map_err(|error| {
                CutError::new(
                    error_codes::IO,
                    "could not read the unsealed camera recording",
                    error.to_string(),
                )
            })?;
        if copied == 0 {
            return Ok(VerifyOutcome::Unreadable);
        }
        let _ = out.flush();
    }
    let remuxed_path = run.file("camera-verified.mp4");
    match run_ffmpeg_remux(&prefix_path, &remuxed_path) {
        Ok(true) => {}
        Ok(false) => return Ok(VerifyOutcome::Unreadable),
        Err(outcome) => return Ok(outcome),
    }
    let ffmpeg = cut_media::toolpath::ffmpeg();
    let ffprobe = cut_media::toolpath::ffprobe();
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
    if let Some(dest) = publish_dest {
        publish(&remuxed_path, dest).map_err(|refused| {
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
    let entries = list_unsealed_camera_files(capture_dir);
    if entries.is_empty() {
        return;
    }
    let mut cached = Vec::new();
    for entry in entries {
        let path = camera_path(capture_dir, &entry.name);
        let bytes = fs::symlink_metadata(&path).map(|m| m.len()).unwrap_or(0);
        let readable = if !entry.readable {
            false
        } else {
            match verify_and_extract(capture_dir, &entry, None) {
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

pub(crate) fn prepare_for_recover(capture_dir: &Path) -> Result<CameraRecoveryReport, CutError> {
    let entries = list_unsealed_camera_files(capture_dir);
    let mut report = CameraRecoveryReport::default();
    let mut recovered_index = 0usize;
    for entry in entries {
        let original = camera_path(capture_dir, &entry.name);
        if !entry.readable {
            report.files.push(json!({
                "name": entry.name,
                "kind": "unreadable",
                "recovered": false,
                "path": original.display().to_string(),
            }));
            report.unreadable.push((entry.name, original));
            continue;
        }
        recovered_index += 1;
        let dest_name = if recovered_index == 1 {
            CAMERA_RECOVERED_FILE.to_string()
        } else {
            format!("camera.recovered-{recovered_index}.mp4")
        };
        let dest_path = capture_dir.join(&dest_name);
        match verify_and_extract(capture_dir, &entry, Some(&dest_path))? {
            VerifyOutcome::Playable => {
                report.files.push(json!({
                    "name": entry.name,
                    "kind": "camera (not finalized)",
                    "recovered": true,
                    "path": dest_path.display().to_string(),
                }));
                report.recovered_takes.push((entry.name, dest_path));
            }
            VerifyOutcome::Unreadable => {
                report.files.push(json!({
                    "name": entry.name,
                    "kind": "unreadable",
                    "recovered": false,
                    "path": original.display().to_string(),
                }));
                report.unreadable.push((entry.name, original));
            }
            VerifyOutcome::ToolUnavailable => {
                return Err(CutError::new(
                    error_codes::FFMPEG,
                    "video tools are unavailable to verify the camera recording",
                    format!(
                        "ffmpeg or ffprobe could not verify {} before recovery",
                        original.display()
                    ),
                )
                .with_suggested_action(
                    "Install or configure FFmpeg and ffprobe, then call screen_record.recover again.",
                ));
            }
        }
    }
    Ok(report)
}

pub(crate) fn pending_camera_notice(capture_dir: &Path, files: &[UnsealedCameraFile]) -> String {
    let mut parts = Vec::new();
    let readable: Vec<&str> = files
        .iter()
        .filter(|file| file.readable)
        .map(|file| file.name.as_str())
        .collect();
    if !readable.is_empty() {
        parts.push(format!(
            "Kept for recovery, camera (not finalized): {}. Recover verifies it before adding it.",
            readable.join(", ")
        ));
    }
    for file in files.iter().filter(|file| !file.readable) {
        let place = camera_path(capture_dir, &file.name);
        parts.push(format!(
            "Unreadable camera file {} was kept at {} and cannot be added to the timeline.",
            file.name,
            super::strip_verbatim_prefix(&place).display()
        ));
    }
    parts.join(" ")
}

pub(crate) fn recover_camera_notice(report: &CameraRecoveryReport) -> String {
    let mut parts = Vec::new();
    if !report.recovered_takes.is_empty() {
        let names: Vec<&str> = report
            .recovered_takes
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        parts.push(format!(
            "Includes camera (not finalized): {}.",
            names.join(", ")
        ));
    }
    for (name, place) in &report.unreadable {
        parts.push(format!(
            "Camera file {} could not be read and was kept at {} (not added to the timeline).",
            name,
            super::strip_verbatim_prefix(place).display()
        ));
    }
    parts.join(" ")
}

pub(crate) fn unreadable_camera_detail(unreadable: &[(String, PathBuf)]) -> String {
    unreadable
        .iter()
        .map(|(name, place)| {
            format!(
                "unreadable camera file {} was kept at {}",
                name,
                super::strip_verbatim_prefix(place).display()
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}
