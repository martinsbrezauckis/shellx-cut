//! Correct the one nominal sparse GStreamer packet that can extend past Stop.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use record_core::{FrameRate, Result};
use record_recovery::{CheckpointFacts, MediaFacts, PrivateStaging};

use super::{error, literal_checkpoint_error};

#[cfg(test)]
#[path = "gst_tail_tests.rs"]
mod tests;

fn frames_through_stop(span_ms: u64, cadence: FrameRate) -> Result<u128> {
    if cadence.num == 0 || cadence.den == 0 {
        return Err(error("GStreamer output cadence must be positive"));
    }
    Ok((u128::from(span_ms) * u128::from(cadence.num))
        .div_ceil(u128::from(cadence.den) * 1_000)
        .max(1))
}

pub(super) fn trim_gst_final_tail(
    staging: &Path,
    facts: &CheckpointFacts,
    media: MediaFacts,
    ffmpeg: &str,
    ffprobe: &str,
    cadence: FrameRate,
) -> Result<MediaFacts> {
    let span_ms = facts.end_ms.saturating_sub(facts.start_ms);
    if span_ms == 0 {
        return Err(error("final GStreamer fragment has no measured Stop span"));
    }
    if media.duration_ms <= span_ms.saturating_add(200) {
        return Ok(media);
    }
    // The nominal packet period, not the average rate of sparse delivery,
    // bounds a correctable encoder tail. Three seconds is the slowest source
    // exercised by the sparse native rig; longer or missing rates are not
    // evidence that media beyond Stop is a single packet.
    let frame_ms = media
        .r_frame_rate
        .map(|rate| 1_000u64.saturating_mul(rate.den).div_ceil(rate.num))
        .filter(|period| *period > 0 && *period <= 3_000)
        .ok_or_else(|| error("GStreamer final packet has no bounded nominal frame rate"))?;
    if media.duration_ms > span_ms.saturating_add(frame_ms).saturating_add(100) {
        return Err(error(
            "GStreamer final packet exceeds its measured Stop by more than one frame",
        ));
    }
    let parent = staging
        .parent()
        .ok_or_else(|| error("GStreamer fragment has no parent"))?;
    let clipped = PrivateStaging::create(parent, "gst-stop-tail", "segment.mp4")
        .map_err(|cause| error(&format!("reserve GStreamer Stop correction: {cause}")))?;
    // FFmpeg can treat a sub-frame trim=duration as zero and leave the full
    // sparse packet intact. Bound the exact number of output-cadence frames,
    // retaining one picture even when Stop follows the first frame at once.
    let frame_count = frames_through_stop(span_ms, cadence)?;
    let filter = format!(
        "fps={}/{},trim=end_frame={frame_count},setpts=PTS-STARTPTS",
        cadence.num, cadence.den
    );
    let control =
        cut_media::ffmpeg::OwnedProcessControl::bounded(Duration::from_secs(60), || false);
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-v", "error", "-n"]);
    cut_media::ffmpeg::with_render_process_control(&control, || {
        cut_media::ffmpeg::push_ffmpeg_literal_input(&mut cmd, staging)
    })
    .map_err(literal_checkpoint_error)?;
    cmd.args([
        "-map",
        "0:v:0",
        "-vf",
        &filter,
        "-an",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
    ])
    .arg(clipped.path());
    let output = cut_media::ffmpeg::run_owned_command(
        &mut cmd,
        &control,
        "clip sparse GStreamer final packet to Stop",
    )
    .map_err(|cause| error(&cause.to_string()))?;
    if !output.status.success() {
        return Err(error("ffmpeg could not clip the GStreamer final packet"));
    }
    let corrected = record_recovery::verify_media(ffmpeg, ffprobe, clipped.path())
        .map_err(|cause| error(&cause.to_string()))?;
    if corrected.has_audio
        || corrected.decoded_video_frames == 0
        || corrected.duration_ms.abs_diff(span_ms) > 100
        || corrected.width != media.width
        || corrected.height != media.height
        || corrected.codec_name != media.codec_name
    {
        return Err(error(
            "GStreamer Stop correction did not preserve the picture and duration",
        ));
    }
    record_recovery::replace_file_synced(clipped.path(), staging)
        .map_err(|cause| error(&format!("install corrected GStreamer fragment: {cause}")))?;
    Ok(corrected)
}
