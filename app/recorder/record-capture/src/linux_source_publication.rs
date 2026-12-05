//! Private FFmpeg staging and no-replace publication of Linux `source.mp4`.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use cut_media::ffmpeg::{run_owned_command, OwnedProcessControl};
use record_core::{CaptureQualityProfile, CaptureQualityRequest, CaptureQualityResolution};

pub(crate) struct NormalizedSource {
    pub(crate) media: record_recovery::MediaFacts,
    pub(crate) quality: Option<CaptureQualityResolution>,
}

fn normalized_filter(fps: u32, quality: Option<&CaptureQualityRequest>) -> String {
    let scale = quality
        .and_then(|quality| quality.output_size.max_height())
        // The target is a maximum output height. `min` retains a smaller source
        // rather than enlarging it; -2 keeps the paired width encoder-safe/even.
        .map(|height| format!("scale=-2:min({height}\\,ih)"));
    [
        scale,
        Some(format!("fps={fps}")),
        Some("tpad=stop_mode=clone:stop_duration=3600".into()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(",")
}

fn profile_crf(quality: Option<&CaptureQualityRequest>) -> &'static str {
    match quality.map(|quality| quality.profile) {
        Some(CaptureQualityProfile::Standard) => "23",
        // Existing callers that omit the new request retain the historical
        // CRF-20 normalizer behavior.
        Some(CaptureQualityProfile::High) | None => "20",
    }
}

fn resolve_quality(
    request: CaptureQualityRequest,
    media: &record_recovery::MediaFacts,
) -> Result<CaptureQualityResolution, String> {
    let width = media
        .width
        .ok_or_else(|| "final source verification omitted output width".to_string())?;
    let height = media
        .height
        .ok_or_else(|| "final source verification omitted output height".to_string())?;
    if media.codec_name.as_deref() != Some("h264") {
        return Err(format!(
            "final source verification did not confirm libx264's H.264 output: {:?}",
            media.codec_name
        ));
    }
    if let Some(max_height) = request.output_size.max_height() {
        if height > max_height {
            return Err(format!(
                "final source verification resolved {width}x{height}, above the requested {max_height}p maximum"
            ));
        }
    }
    CaptureQualityResolution::new(request, width, height, "libx264")
        .ok_or_else(|| "final source verification returned an incomplete quality resolution".into())
}

/// CFR-normalize a sparse raw capture into a random private stage, verify it,
/// then create the user-facing `source.mp4` only if that final name is absent.
pub(crate) fn normalize_and_publish(
    raw: &Path,
    final_path: &Path,
    duration_ms: u64,
    fps: u32,
    ffmpeg: &str,
    ffprobe: &str,
    quality: Option<&CaptureQualityRequest>,
) -> Result<NormalizedSource, String> {
    // Allow startup time and a slower-than-real-time CPU encode on long takes.
    let budget = Duration::from_secs(120) + Duration::from_millis(duration_ms) * 4;
    normalize_with_budget(
        raw,
        final_path,
        duration_ms,
        fps,
        (ffmpeg, ffprobe),
        quality,
        budget,
    )
}

fn normalize_with_budget(
    raw: &Path,
    final_path: &Path,
    duration_ms: u64,
    fps: u32,
    (ffmpeg, ffprobe): (&str, &str),
    quality: Option<&CaptureQualityRequest>,
    budget: Duration,
) -> Result<NormalizedSource, String> {
    let parent = final_path
        .parent()
        .ok_or_else(|| "normalized source path has no parent".to_string())?;
    let origin = crate::linux_source_origin::prepare(parent, raw)?;
    let stage = record_recovery::PrivateStaging::create(parent, "source-normalize", "source.mp4")
        .map_err(|error| format!("reserve normalized source staging: {error}"))?;
    let staged = stage.path().to_path_buf();
    let staged_s = staged.display().to_string();
    let duration_s = format!("{:.3}", duration_ms as f64 / 1000.0);
    let filter = normalized_filter(fps, quality);
    let crf = profile_crf(quality);
    let mut command = Command::new(ffmpeg);
    command.args(["-v", "error", "-n"]);
    cut_media::ffmpeg::push_ffmpeg_literal_input(&mut command, raw).map_err(|cause| {
        format!("cannot safely read raw capture: {cause}; use a readable capture source and retry")
    })?;
    command.args([
        "-vf",
        &filter,
        "-t",
        &duration_s,
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-crf",
        crf,
        "-preset",
        "medium",
        &staged_s,
    ]);
    let control = OwnedProcessControl::bounded(budget, || false);
    let result = run_owned_command(&mut command, &control, "normalize recorded video");
    if !result.is_ok_and(|output| output.status.success()) {
        return Err("Cut could not finish processing the recording.".into());
    }
    if !record_recovery::is_plain_regular_file(&staged)
        .map_err(|error| format!("validate normalized source staging: {error}"))?
    {
        return Err("ffmpeg did not create a local regular source file".into());
    }
    let normalized = record_recovery::verify_media(ffmpeg, ffprobe, &staged)
        .map_err(|error| format!("verify normalized source: {error}"))?;
    if normalized.has_audio || normalized.duration_ms.abs_diff(duration_ms) > 1_120 {
        return Err(format!(
            "normalized source clock mismatch: expected {duration_ms}ms video-only source, decoded {normalized:?}"
        ));
    }
    let quality = quality
        .cloned()
        .map(|request| resolve_quality(request, &normalized))
        .transpose()?;
    crate::linux_source_origin::publish(&staged, final_path, raw, origin.as_ref())?;
    let _ = stage.cleanup();
    Ok(NormalizedSource {
        media: normalized,
        quality,
    })
}

#[cfg(all(test, unix))]
#[path = "linux_source_publication_tests.rs"]
mod tests;
