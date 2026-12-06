//! Bounded-memory level measurement of the first exported audio stream.

use super::sound_result;
use cut_core::{CheckResult, CutError, Edl, Project};
use cut_media::ffmpeg::{OwnedProcessControl, ProcessStderrLineObserver};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

#[derive(Debug, Default)]
struct SilenceAccumulator {
    duration_ms: u64,
    open_start: Option<u64>,
    union: Option<(u64, u64)>,
    covered_ms: u64,
}

impl SilenceAccumulator {
    fn seconds(line: &str, marker: &str) -> Option<u64> {
        let raw = line.split_once(marker)?.1.split_whitespace().next()?;
        let value = raw.parse::<f64>().ok()?;
        (value.is_finite() && value >= 0.0 && value <= u64::MAX as f64 / 1000.0)
            .then(|| (value * 1_000.0).round() as u64)
    }

    fn observe(&mut self, line: &str) {
        if let Some(start_ms) = Self::seconds(line, "silence_start:") {
            self.open_start = Some(start_ms);
        }
        if let Some(end_ms) = Self::seconds(line, "silence_end:") {
            if let Some(start_ms) = self.open_start.take() {
                self.add(start_ms, end_ms);
            }
        }
    }

    fn add(&mut self, start_ms: u64, end_ms: u64) {
        let start_ms = start_ms.min(self.duration_ms);
        let end_ms = end_ms.min(self.duration_ms);
        if end_ms <= start_ms {
            return;
        }
        match self.union {
            Some((lo, hi)) if start_ms <= hi => self.union = Some((lo, hi.max(end_ms))),
            Some((lo, hi)) => {
                self.covered_ms = self.covered_ms.saturating_add(hi - lo);
                self.union = Some((start_ms, end_ms));
            }
            None => self.union = Some((start_ms, end_ms)),
        }
    }

    fn finish(mut self) -> u64 {
        if let Some(start_ms) = self.open_start.take() {
            self.add(start_ms, self.duration_ms);
        }
        let span_ms = self
            .union
            .map(|(start, end)| end.saturating_sub(start))
            .unwrap_or(0);
        self.covered_ms
            .saturating_add(span_ms)
            .min(self.duration_ms)
    }
}

fn log_measurement_failure(render_id: Option<&str>, kind: &'static str) {
    if let Some(render_id) = render_id {
        tracing::warn!(render_id, kind, "Export sound measurement failed");
    }
}

fn map_measurement_error(error: CutError, kind: &'static str, render_id: Option<&str>) -> CutError {
    log_measurement_failure(render_id, kind);
    if error.code == cut_core::error_codes::TOOL_MISSING {
        let stem = match error.requirement.as_ref().map(|r| r.id.as_str()) {
            Some("ffprobe") => "ffprobe",
            Some("ffmpeg") => "ffmpeg",
            _ if kind == "ffprobe" => "ffprobe",
            _ => "ffmpeg",
        };
        return cut_media::tool_setup::missing_tool_error(stem);
    }
    if error.code == cut_core::error_codes::RENDER_CANCELLED {
        return CutError::new(
            &error.code,
            "The exported sound measurement was canceled",
            "The export job was canceled before sound measurement finished.",
        )
        .with_suggested_action("Start the export again when you are ready.");
    }
    let cause = match kind {
        "ffprobe" => "The media inspector could not read the exported file to measure its sound.",
        _ => "The video tool could not finish measuring the exported sound.",
    };
    CutError::new(
        &error.code,
        "The exported sound could not be measured",
        cause,
    )
    .with_suggested_action(
        "Play the exported file and check its sound stream, then repeat the export.",
    )
}

pub(super) fn measure(
    path: &Path,
    project: &Project,
    edl: &Edl,
    control: &OwnedProcessControl,
    render_id: Option<&str>,
) -> Result<CheckResult, CutError> {
    cut_media::ffmpeg::with_render_process_control(control, || {
        let raw = cut_media::ffmpeg::ffprobe_json(path)
            .map_err(|err| map_measurement_error(err, "ffprobe", render_id))?;
        let streams = cut_media::probe::stream_extents_from_raw(&raw);
        let count = streams.iter().filter(|s| s.kind == "audio").count();
        let stream_duration_ms = streams
            .iter()
            .filter_map(|s| s.duration_ms)
            .max()
            .unwrap_or(edl.duration_ms);
        let container_duration_ms = raw["format"]["duration"]
            .as_str()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(|seconds| (seconds * 1000.0).round() as u64)
            .unwrap_or(0);
        let duration_ms = stream_duration_ms.max(container_duration_ms);
        if count == 0 {
            return Ok(sound_result(
                project,
                edl,
                duration_ms,
                0,
                None,
                None,
                !streams.is_empty(),
            ));
        }
        let accumulator = Arc::new(Mutex::new(SilenceAccumulator {
            duration_ms,
            ..SilenceAccumulator::default()
        }));
        let seen = accumulator.clone();
        let observer: ProcessStderrLineObserver = Arc::new(move |line| {
            seen.lock().unwrap_or_else(|e| e.into_inner()).observe(line);
        });
        let mut command = Command::new(cut_media::ffmpeg::ffmpeg_bin());
        command.args(["-hide_banner", "-nostats", "-nostdin", "-loglevel", "info"]);
        cut_media::ffmpeg::push_ffmpeg_literal_input(&mut command, path)
            .map_err(|err| map_measurement_error(err, "ffmpeg_input", render_id))?;
        let filter = format!(
            "aresample=async=1:first_pts=0,apad,atrim=duration={:.3},silencedetect=noise=-35dB:d=0.25",
            duration_ms as f64 / 1000.0
        );
        command.args(["-map", "0:a:0", "-vn", "-af", &filter, "-f", "null", "-"]);
        let output = cut_media::ffmpeg::run_owned_command_with_input(
            &mut command,
            &[],
            control,
            "measure export sound",
            Some(observer),
        )
        .map_err(|err| map_measurement_error(err, "ffmpeg_run", render_id))?;
        if !output.status.success() {
            if let Some(render_id) = render_id {
                tracing::warn!(
                    render_id,
                    kind = "ffmpeg_exit",
                    "Export sound measurement failed"
                );
            }
            return Err(CutError::new(
                cut_core::error_codes::FFMPEG,
                "The exported sound could not be measured",
                "The video tool stopped before it could finish measuring the exported sound.",
            )
            .with_suggested_action(
                "Play the exported file and check its sound stream, then repeat the export.",
            ));
        }
        let silence_ms = Arc::try_unwrap(accumulator)
            .unwrap_or_else(|_| unreachable!("observer has completed"))
            .into_inner()
            .unwrap_or_else(|e| e.into_inner())
            .finish();
        Ok(sound_result(
            project,
            edl,
            duration_ms,
            count,
            Some(silence_ms),
            None,
            true,
        ))
    })
}

#[cfg(test)]
#[path = "sound_level_tests.rs"]
mod extra_tests;

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn failed_measurement_keeps_ffmpeg_stderr_out_of_the_reply() {
        const CHILD: &str = "CUT_SOUND_LEVEL_TEST_INPUT";
        const MARKER: &str = "FX203_SOUND_LEVEL_NATIVE";
        const NATIVE_PATH: &str = "/private/sound-level/export.mp4";
        if let Some(path) = std::env::var_os(CHILD) {
            let project = Project::new("Sound measurement", cut_core::ProjectSettings::default());
            let error =
                super::super::measure_sound_in_export(Path::new(&path), &project, &Edl::default())
                    .unwrap_err();
            assert_eq!(error.code, cut_core::error_codes::FFMPEG);
            assert_eq!(error.message, "The exported sound could not be measured");
            assert_eq!(
                error.suggested_action.as_deref(),
                Some("Play the exported file and check its sound stream, then repeat the export.")
            );
            let reply = serde_json::to_string(&error).unwrap();
            assert!(
                !reply.contains(MARKER) && !reply.contains(NATIVE_PATH),
                "{reply}"
            );
            return;
        }

        // Configure the stand-ins only in the child so parallel tests keep their tools.
        let dir = tempfile::tempdir().unwrap();
        let ffmpeg = dir.path().join("ffmpeg");
        let ffprobe = dir.path().join("ffprobe");
        fs::write(
            &ffmpeg,
            format!("#!/bin/sh\nprintf '%s\\n' '{MARKER} {NATIVE_PATH}' >&2\nexit 23\n"),
        )
        .unwrap();
        fs::write(
            &ffprobe,
            "#!/bin/sh\nprintf '%s\\n' '{\"streams\":[{\"codec_type\":\"audio\",\"duration\":\"1.0\"}],\"format\":{\"duration\":\"1.0\"}}'\n",
        )
        .unwrap();
        for program in [&ffmpeg, &ffprobe] {
            fs::set_permissions(program, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let input = dir.path().join("export.mp4");
        fs::write(&input, b"stand-in export").unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "sound_export::sound_level::tests::failed_measurement_keeps_ffmpeg_stderr_out_of_the_reply",
                "--nocapture",
            ])
            .env(CHILD, &input)
            .env("SHELLX_CUT_FFMPEG", &ffmpeg)
            .env("SHELLX_CUT_FFPROBE", &ffprobe)
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
