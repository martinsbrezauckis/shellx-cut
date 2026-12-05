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

pub(super) fn measure(
    path: &Path,
    project: &Project,
    edl: &Edl,
    control: &OwnedProcessControl,
) -> Result<CheckResult, CutError> {
    cut_media::ffmpeg::with_render_process_control(control, || {
        let raw = cut_media::ffmpeg::ffprobe_json(path)?;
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
        cut_media::ffmpeg::push_ffmpeg_literal_input(&mut command, path)?;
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
        )?;
        if !output.status.success() {
            return Err(CutError::new(
                cut_core::error_codes::FFMPEG,
                "The exported sound could not be measured",
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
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
