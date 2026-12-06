//! The finished-file Sound check always measures the exported bytes.

use crate::jobs::JobCancellation;
use cut_core::{CheckResult, Edl, Project};
use serde_json::json;
use std::path::Path;

pub(super) fn record(
    checks: &mut Vec<CheckResult>,
    path: &Path,
    project: &Project,
    edl: &Edl,
    cancellation: JobCancellation,
    profile: Option<cut_perception::FootageProfile>,
    render_id: &str,
) -> Option<cut_core::CutError> {
    let control = crate::dispatch::owned_job_process_control(cancellation);
    let measured =
        cut_perception::measure_sound_in_export_owned(path, project, edl, &control, render_id);
    let measurement_error = measured.as_ref().err().cloned();
    let check = measured.unwrap_or_else(|error| CheckResult {
        name: "silent_output".into(),
        pass: false,
        details: json!({
            "status": "unmeasured",
            "measured": false,
            "reason": error.message,
            "suggested_action": error.suggested_action,
            "runtime_error": error,
        }),
        evidence: json!({"measured_file": false}),
    });
    let check = cut_perception::apply_sound_profile(check, profile);
    if let Some(row) = checks.iter_mut().find(|row| row.name == check.name) {
        *row = check;
    } else {
        checks.push(check);
    }
    measurement_error
}

#[cfg(test)]
mod tests {
    use super::*;
    use cut_core::{error_codes, Edl, Project, ProjectSettings};
    use std::process::Command;

    #[test]
    fn failed_sound_measurement_keeps_markers_out_of_runtime_and_verification_error() {
        const CHILD: &str = "CUT_EXPORT_SOUND_RECORD_TEST_MODE";
        const MARKER_PATH: &str = "fx204-export-sound-marker";
        const MARKER_STDERR: &str = "FX204_EXPORT_SOUND_STDERR";

        if let Ok(mode) = std::env::var(CHILD) {
            let input = std::env::var_os("CUT_EXPORT_SOUND_RECORD_INPUT").unwrap();
            let project = Project::new("Export sound", ProjectSettings::default());
            let mut checks = Vec::new();
            let verification = record(
                &mut checks,
                Path::new(&input),
                &project,
                &Edl::default(),
                JobCancellation::test_active(),
                None,
                "render-test-1",
            )
            .expect("sound measurement failure must return verification error");
            let runtime_json = serde_json::to_string(&checks[0].details["runtime_error"]).unwrap();
            let verify_json = serde_json::to_string(&verification).unwrap();
            let expected_code = if mode == "missing" {
                error_codes::TOOL_MISSING
            } else {
                error_codes::FFMPEG
            };
            assert_eq!(checks[0].details["runtime_error"]["code"], expected_code);
            assert_eq!(verification.code, expected_code);
            for serialized in [&runtime_json, &verify_json] {
                assert!(
                    !serialized.contains(MARKER_PATH)
                        && !serialized.contains(MARKER_STDERR)
                        && !serialized.contains("os error"),
                    "leaked raw detail in mode={mode}: {serialized}"
                );
            }
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let marker_dir = dir.path().join(MARKER_PATH);
        std::fs::create_dir_all(&marker_dir).unwrap();
        let input = marker_dir.join("export.mp4");
        std::fs::write(&input, b"stand-in").unwrap();

        let missing_probe = marker_dir.join(if cfg!(windows) {
            "missing-ffprobe.exe"
        } else {
            "missing-ffprobe"
        });
        let bad_probe = marker_dir.join(if cfg!(windows) {
            "bad-ffprobe.exe"
        } else {
            "bad-ffprobe"
        });
        std::fs::write(&bad_probe, b"not an executable").unwrap();

        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut modes: Vec<(&str, &Path)> =
            vec![("missing", &missing_probe), ("spawn", &bad_probe)];

        #[cfg(unix)]
        let fail_probe = {
            use std::os::unix::fs::PermissionsExt;
            let p = marker_dir.join("fail-ffprobe");
            std::fs::write(
                &p,
                format!(
                    "#!/bin/sh\nprintf '%s\\n' '{MARKER_STDERR} {}' >&2\nexit 19\n",
                    input.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
            p
        };
        #[cfg(unix)]
        modes.push(("exit", &fail_probe));

        for (mode, probe_bin) in modes {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "dispatch::rendering::export_sound::tests::failed_sound_measurement_keeps_markers_out_of_runtime_and_verification_error",
                    "--nocapture",
                ])
                .env(CHILD, mode)
                .env("CUT_EXPORT_SOUND_RECORD_INPUT", &input)
                .env("SHELLX_CUT_FFPROBE", probe_bin)
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "mode={mode} failed:\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
