//! Checking the staged size before publication and measuring the published export.
//!
//! Every render path publishes its file atomically (staging file renamed into
//! place) and then measures it (ffprobe) for the receipt. Once the file is in
//! place the export is complete. The measurement used to run under the job's
//! cancellation, so a stop that arrived in that short gap failed the render
//! with "render cancelled" while the finished file stayed: a complete export
//! the job then called cancelled, with no receipt. Now the measurement of a
//! published file is not cut short by a stop (it stays bounded in time), so
//! the job records what happened: the export completed.

use std::path::Path;
use std::time::Duration;

use cut_core::CutError;

use crate::probe::MediaProbe;

impl super::RenderOptions {
    // Rate control estimates the average video rate. Validate the complete
    // mux here, while failure still leaves the previous export intact.
    pub(super) fn check_size(&self, path: &Path) -> Result<(), CutError> {
        if let Some(limit) = self.max_output_bytes {
            let actual = std::fs::metadata(path)?.len();
            if actual > limit {
                return Err(CutError::new(
                    cut_core::error_codes::INVALID_ARGS,
                    "The encoded file exceeded the requested size. No new file was saved.",
                    format!("The file needs {actual} bytes and the limit is {limit} bytes."),
                )
                .with_suggested_action(
                    "Increase target_size_mb, shorten the timeline, or lower the audio bitrate.",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn encode_final(
        &self,
        args: &[String],
        out: &Path,
        duration_ms: u64,
        progress: &dyn Fn(f32),
    ) -> Result<(), CutError> {
        crate::ffmpeg::run_ffmpeg_with_progress_validated_atomic_output(
            args,
            out,
            duration_ms,
            progress,
            |path| self.check_size(path),
        )
    }
}

/// ffprobe on one finished file; generous, but never unbounded.
const MEASURE_LIMIT: Duration = Duration::from_secs(10 * 60);

pub(super) fn probe(path: &Path) -> Result<MediaProbe, CutError> {
    let control = crate::ffmpeg::RenderProcessControl::bounded(MEASURE_LIMIT, || false);
    crate::ffmpeg::with_render_process_control(&control, || crate::probe::probe(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_size_checks_final_bytes_before_replacing_an_export() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("export.mp4");
        std::fs::write(&out, b"prior export").unwrap();
        let save = |limit| {
            let opts = crate::render::RenderOptions {
                max_output_bytes: limit,
                ..Default::default()
            };
            crate::atomic_output::run_with_validated_atomic_output(
                &[out.display().to_string()],
                &out,
                |args| Ok(std::fs::write(&args[0], b"new file")?),
                |staged| opts.check_size(staged),
            )
        };
        let err = save(Some(7)).unwrap_err();
        assert!(err.message.contains("exceeded"));
        assert!(err.suggested_action.unwrap().contains("target_size_mb"));
        assert_eq!(std::fs::read(&out).unwrap(), b"prior export");
        save(Some(8)).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"new file");
        save(None).unwrap();
    }

    #[test]
    fn target_size_rejects_an_oversized_encode_without_truncating_it() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("export.mp4");
        let mut args = [
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x90:rate=25:duration=1",
            "-pix_fmt",
            "yuv420p",
        ]
        .map(str::to_string)
        .to_vec();
        args.push(out.display().to_string());
        let encode = |limit| {
            crate::render::RenderOptions {
                max_output_bytes: Some(limit),
                ..Default::default()
            }
            .encode_final(&args, &out, 1000, &|_| {})
        };
        std::fs::write(&out, b"old export").unwrap();
        assert!(encode(100).unwrap_err().message.contains("exceeded"));
        assert_eq!(std::fs::read(&out).unwrap(), b"old export");
        encode(1_048_576).unwrap();
        assert!(std::fs::metadata(&out).unwrap().len() <= 1_048_576);
        assert_eq!(probe(&out).unwrap().duration_ms, Some(1000));
    }

    #[test]
    fn a_stop_requested_before_measuring_does_not_fail_the_measurement() {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("done.mp4");
        let made = std::process::Command::new(crate::ffmpeg::ffmpeg_bin())
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x90:rate=25:duration=1",
            ])
            .args(["-pix_fmt", "yuv420p"])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(made.success());
        // The render's own control: its job has been told to stop.
        let stopped =
            crate::ffmpeg::RenderProcessControl::bounded(Duration::from_secs(60), || true);
        let plain =
            crate::ffmpeg::with_render_process_control(&stopped, || crate::probe::probe(&clip));
        assert!(
            plain.is_err(),
            "under the stopped job's control ffprobe is refused"
        );
        let measured =
            crate::ffmpeg::with_render_process_control(&stopped, || probe(&clip)).unwrap();
        assert!(measured.duration_ms.is_some_and(|ms| ms > 0));
    }
}
