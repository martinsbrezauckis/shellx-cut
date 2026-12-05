//! Recover numbered camera runs as one clip while keeping legacy loose files.

use super::*;
use serde_json::json;

fn refused(message: &str) -> CutError {
    let cause = match message {
        "Camera recovery has too many files to check." => {
            "the camera folders have more than 256 entries"
        }
        "Camera recovery has too many run files to join." => {
            "the camera folders have more than 16 MP4 files"
        }
        "Camera recovery found a run file with an invalid name." => {
            "a camera run file does not use a supported six-digit camera run index"
        }
        "Camera recovery found runs from different cameras." => {
            "the camera runs belong to different cameras"
        }
        "Camera recovery found another file beside the numbered camera runs." => {
            "another camera file cannot be placed alongside the numbered camera clip"
        }
        "Camera recovery cannot join runs with a missing file." => {
            "a camera run index is missing or duplicated"
        }
        "Camera recovery cannot join runs after an unreadable file." => {
            "a camera run could not be read before later camera runs"
        }
        "Camera recovery found a run file that is too large." => {
            "a camera run is larger than the camera run size limit"
        }
        "Camera recovery found too much run video to join." => {
            "the camera files exceed the total run size limit"
        }
        _ => "The camera recording could not be recovered.",
    };
    CutError::new(error_codes::INVALID_ARGS, message, cause).with_suggested_action(
        "Keep the original recording folder and its camera files; correct the named run files or ask support for recovery.",
    )
}

fn entries_checked(capture_dir: &Path) -> Result<Vec<UnsealedCameraFile>, CutError> {
    let mut total = 0usize;
    let mut movies = 0usize;
    for folder in ["camera", ".camera-staging"] {
        let dir = capture_dir.join(folder);
        if !record_recovery::is_plain_dir(&dir)
            .map_err(|_| refused("Camera recovery cannot read its folder."))?
        {
            if fs::symlink_metadata(&dir).is_ok() {
                return Err(refused(
                    "Camera recovery cannot use a linked or unusual camera folder.",
                ));
            }
            continue;
        }
        let entries =
            fs::read_dir(&dir).map_err(|_| refused("Camera recovery cannot list its files."))?;
        for entry in entries {
            let entry = entry.map_err(|_| refused("Camera recovery cannot list its files."))?;
            total += 1;
            if total > 256 {
                return Err(refused("Camera recovery has too many files to check."));
            }
            let name = entry.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| refused("Camera recovery found a file with an unreadable name."))?;
            if name.to_ascii_lowercase().ends_with(".mp4") {
                movies += 1;
                if movies > record_recovery::MAX_CAMERA_RUNS {
                    return Err(refused("Camera recovery has too many run files to join."));
                }
            }
        }
    }
    Ok(list_unsealed_camera_files(capture_dir))
}

fn looks_like_indexed_run(name: &str) -> bool {
    name.starts_with("camera_") && name.contains("_run_")
}

fn split_runs(
    entries: Vec<UnsealedCameraFile>,
) -> Result<(Vec<UnsealedCameraFile>, Vec<UnsealedCameraFile>), CutError> {
    let mut stem: Option<String> = None;
    for entry in &entries {
        if entry.name.starts_with(".camera-staging/") || looks_like_indexed_run(&entry.name) {
            let Some((parsed, _)) = record_recovery::camera_run_leaf(&entry.name)
                .and_then(record_recovery::camera_run_index)
            else {
                return Err(refused(
                    "Camera recovery found a run file with an invalid name.",
                ));
            };
            if stem.as_deref().is_some_and(|selected| selected != parsed) {
                return Err(refused(
                    "Camera recovery found runs from different cameras.",
                ));
            }
            stem = Some(parsed.to_owned());
        }
    }
    let Some(stem) = stem else {
        return Ok((Vec::new(), entries));
    };
    let mut runs = Vec::new();
    let mut legacy = Vec::new();
    for entry in entries {
        match record_recovery::camera_run_leaf(&entry.name)
            .and_then(record_recovery::camera_run_index)
        {
            Some((candidate, index)) if candidate == stem.as_str() => runs.push((index, entry)),
            _ => legacy.push(entry),
        }
    }
    if !legacy.is_empty() {
        return Err(refused(
            "Camera recovery found another file beside the numbered camera runs.",
        ));
    }
    runs.sort_by_key(|(index, _)| *index);
    for (expected, (index, _entry)) in runs.iter().enumerate() {
        if *index != expected {
            return Err(refused(
                "Camera recovery cannot join runs with a missing file.",
            ));
        }
    }
    Ok((runs.into_iter().map(|(_, entry)| entry).collect(), legacy))
}

fn unreadable(report: &mut CameraRecoveryReport, capture_dir: &Path, entry: UnsealedCameraFile) {
    let original = camera_path(capture_dir, &entry.name);
    report.files.push(json!({
        "name": entry.name,
        "kind": "unreadable",
        "recovered": false,
        "path": original.display().to_string(),
    }));
    report.unreadable.push((entry.name, original));
}

fn tool_unavailable() -> CutError {
    CutError::new(
        error_codes::FFMPEG,
        "video tools are unavailable to verify the camera recording",
        "The video tools could not verify the camera recording.",
    )
    .with_suggested_action(
        "Install or configure FFmpeg and ffprobe, then call screen_record.recover again.",
    )
}

fn recover_runs(
    capture_dir: &Path,
    entries: Vec<UnsealedCameraFile>,
    report: &mut CameraRecoveryReport,
) -> Result<(), CutError> {
    if entries.is_empty() {
        return Ok(());
    }
    let mut total_bytes = 0u64;
    for entry in &entries {
        let path = camera_path(capture_dir, &entry.name);
        let bytes = fs::symlink_metadata(&path)
            .map_err(|_| refused("Camera recovery cannot check a run file."))?
            .len();
        if bytes > record_recovery::MAX_CAMERA_RUN_BYTES {
            return Err(refused(
                "Camera recovery found a run file that is too large.",
            ));
        }
        total_bytes = total_bytes.saturating_add(bytes);
        if total_bytes > record_recovery::MAX_CAMERA_TOTAL_BYTES {
            return Err(refused("Camera recovery found too much run video to join."));
        }
    }
    let run = RunDir::create(capture_dir)
        .map_err(|_| refused("Camera recovery cannot stage its run files."))?;
    let mut staged = Vec::new();
    let mut recovered_names = Vec::new();
    let mut unreadable_tail = None;
    for (index, entry) in entries.iter().enumerate() {
        let dest = run.file(&format!("run-{index:02}.mp4"));
        match verify_and_extract(capture_dir, entry, Some(&dest), true)? {
            VerifyOutcome::Playable => {
                staged.push(dest);
                recovered_names.push(entry.name.clone());
            }
            VerifyOutcome::Unreadable if index + 1 == entries.len() => {
                unreadable_tail = Some(entry.clone());
            }
            VerifyOutcome::Unreadable => {
                return Err(refused(
                    "Camera recovery cannot join runs after an unreadable file.",
                ));
            }
            VerifyOutcome::ToolUnavailable => return Err(tool_unavailable()),
        }
    }
    let dest = capture_dir.join(CAMERA_RECOVERED_FILE);
    if staged.len() > 1 {
        super::super::camera_join::join_recovered(capture_dir, &staged, &dest)?;
    } else if let Some(path) = staged.first() {
        publish(path, &dest)
            .map_err(|_| refused("Camera recovery could not save the camera clip."))?;
    }
    if !staged.is_empty() {
        for name in &recovered_names {
            report.files.push(json!({
                "name": name,
                "kind": "camera (not finalized)",
                "recovered": true,
                "path": dest.display().to_string(),
            }));
        }
        report
            .recovered_takes
            .push((recovered_names.join(", "), dest));
    }
    if let Some(entry) = unreadable_tail {
        unreadable(report, capture_dir, entry);
    }
    Ok(())
}

fn recover_legacy(
    capture_dir: &Path,
    entries: Vec<UnsealedCameraFile>,
    report: &mut CameraRecoveryReport,
) -> Result<(), CutError> {
    for entry in entries {
        if !entry.readable {
            unreadable(report, capture_dir, entry);
            continue;
        }
        let recovered_index = report.recovered_takes.len() + 1;
        let dest_name = if recovered_index == 1 {
            CAMERA_RECOVERED_FILE.to_string()
        } else {
            format!("camera.recovered-{recovered_index}.mp4")
        };
        let dest_path = capture_dir.join(dest_name);
        match verify_and_extract(capture_dir, &entry, Some(&dest_path), false)? {
            VerifyOutcome::Playable => {
                report.files.push(json!({
                    "name": entry.name,
                    "kind": "camera (not finalized)",
                    "recovered": true,
                    "path": dest_path.display().to_string(),
                }));
                report.recovered_takes.push((entry.name, dest_path));
            }
            VerifyOutcome::Unreadable => unreadable(report, capture_dir, entry),
            VerifyOutcome::ToolUnavailable => return Err(tool_unavailable()),
        }
    }
    Ok(())
}

pub(crate) fn prepare_for_recover(capture_dir: &Path) -> Result<CameraRecoveryReport, CutError> {
    // The verified settings-cut recovery route admits a paused recording only
    // after its native checkpoint journal is validated. Legacy paused folders
    // still fail closed unless the pause recovery guard admits the take.
    super::super::paused_take_guard::recoverable_pause_manifest(capture_dir)?;
    let entries = entries_checked(capture_dir)?;
    let (runs, legacy) = split_runs(entries)?;
    let mut report = CameraRecoveryReport::default();
    recover_runs(capture_dir, runs, &mut report)?;
    recover_legacy(capture_dir, legacy, &mut report)?;
    Ok(report)
}
