//! Correct empty or extrapolated WGC tails before checkpoint publication.

use super::{error, literal_checkpoint_error};
use crate::windows_wgc_timing::WgcTimingRecorder;
use record_core::Result;
use record_recovery::{CheckpointFacts, MediaFacts, PrivateStaging};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

pub(super) fn materialize_empty_wgc_tail(
    root: &Path,
    manifest: &record_recovery::CaptureManifest,
    sequence: u64,
    staging: &Path,
    facts: &CheckpointFacts,
    ffmpeg: &str,
    ffprobe: &str,
) -> Result<()> {
    let prior = manifest
        .checkpoints
        .last()
        .filter(|checkpoint| checkpoint.sequence.checked_add(1) == Some(sequence))
        .ok_or_else(|| error("a frame-free WGC tail has no verified prior checkpoint"))?;
    let prior_media = prior
        .media
        .as_ref()
        .filter(|media| media.decoded_video_frames > 0)
        .ok_or_else(|| error("the prior checkpoint has no verified video frame"))?;
    let prior_path = root.join(format!("checkpoints/segment-{:06}.mp4", prior.sequence));
    if prior.file != format!("checkpoints/segment-{:06}.mp4", prior.sequence)
        || !record_recovery::is_plain_regular_file(&prior_path)
            .map_err(|cause| error(&cause.to_string()))?
    {
        return Err(error("the prior checkpoint is not a local regular file"));
    }
    let span_ms = facts.end_ms.saturating_sub(facts.start_ms);
    if span_ms == 0 {
        return Err(error("a frame-free WGC tail has no elapsed capture span"));
    }
    let held = PrivateStaging::create(root, "held-wgc-tail", "segment.mp4")
        .map_err(|cause| error(&format!("reserve held WGC tail: {cause}")))?;
    let last_frame = prior_media.decoded_video_frames - 1;
    // The held picture is cloned at the recording's own cadence. Without the
    // fps step it inherits the prior segment's average rate, which a still
    // screen makes sparse (three frames in 15 s is 0.2 fps): its one frame then
    // lasts about 5 s, `-t` cannot shorten it, and the duration check below
    // refuses the tail, failing Stop.
    let cadence = manifest
        .start
        .output_cadence
        .filter(|rate| rate.den != 0 && rate.num != 0)
        .map_or_else(
            || "30/1".to_string(),
            |rate| format!("{}/{}", rate.num, rate.den),
        );
    let filter = format!(
        "select=eq(n\\,{last_frame}),setpts=PTS-STARTPTS,fps={cadence},tpad=stop_mode=clone:stop_duration={:.3}",
        span_ms as f64 / 1000.0
    );
    let duration = format!("{:.3}", span_ms as f64 / 1000.0);
    let control =
        cut_media::ffmpeg::OwnedProcessControl::bounded(Duration::from_secs(120), || false);
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-v", "error", "-n"]);
    cut_media::ffmpeg::with_render_process_control(&control, || {
        cut_media::ffmpeg::push_ffmpeg_literal_input(&mut cmd, &prior_path)
    })
    .map_err(literal_checkpoint_error)?;
    cmd.args([
        "-map", "0:v:0", "-vf", &filter, "-an", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-t",
        &duration,
    ])
    .arg(held.path());
    let output = cut_media::ffmpeg::run_owned_command(
        &mut cmd,
        &control,
        "hold last verified frame for WGC tail without native frames",
    )
    .map_err(|cause| error(&cause.to_string()))?;
    if !output.status.success() {
        return Err(error("ffmpeg could not hold the last verified WGC frame"));
    }
    let media = record_recovery::verify_media(ffmpeg, ffprobe, held.path())
        .map_err(|cause| error(&cause.to_string()))?;
    if media.has_audio
        || media.width != prior_media.width
        || media.height != prior_media.height
        || media.duration_ms.abs_diff(span_ms) > 100
    {
        return Err(error(
            "held WGC tail does not preserve resolution and elapsed duration",
        ));
    }
    let install = match std::fs::symlink_metadata(staging) {
        Ok(_)
            if record_recovery::is_plain_regular_file(staging)
                .map_err(|cause| error(&cause.to_string()))? =>
        {
            record_recovery::replace_file_synced(held.path(), staging)
        }
        Err(cause) if cause.kind() == std::io::ErrorKind::NotFound => {
            record_recovery::publish_new_synced(held.path(), staging)
        }
        Ok(_) => return Err(error("WGC tail stage is not a local regular file")),
        Err(cause) => return Err(error(&format!("inspect WGC tail stage: {cause}"))),
    };
    install.map_err(|cause| error(&format!("install held WGC tail: {cause}")))
}

pub(super) fn trim_extrapolated_wgc_tail(
    staging: &Path,
    facts: &CheckpointFacts,
    media: MediaFacts,
    timing: &WgcTimingRecorder,
    ffmpeg: &str,
    ffprobe: &str,
) -> Result<MediaFacts> {
    let span_ms = facts.end_ms.saturating_sub(facts.start_ms);
    if !timing.explains_extrapolated_tail(
        facts.start_ms,
        facts.end_ms,
        media.duration_ms,
        media.decoded_video_frames,
    ) {
        return Ok(media);
    }
    let parent = staging
        .parent()
        .ok_or_else(|| error("WGC checkpoint staging path has no parent"))?;
    let clipped = PrivateStaging::create_windows_wgc(parent)
        .map_err(|cause| error(&format!("reserve WGC tail correction: {cause}")))?;
    let duration = format!("{:.3}", span_ms as f64 / 1000.0);
    let control =
        cut_media::ffmpeg::OwnedProcessControl::bounded(Duration::from_secs(60), || false);
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-v", "error", "-n"]);
    cut_media::ffmpeg::with_render_process_control(&control, || {
        cut_media::ffmpeg::push_ffmpeg_literal_input(&mut cmd, staging)
    })
    .map_err(literal_checkpoint_error)?;
    cmd.args(["-map", "0:v:0", "-an", "-t", &duration, "-c:v", "copy"])
        .arg(clipped.path());
    let output = cut_media::ffmpeg::run_owned_command(
        &mut cmd,
        &control,
        "clip WGC encoder tail to observed Stop",
    )
    .map_err(|cause| error(&cause.to_string()))?;
    if !output.status.success() {
        return Err(error("ffmpeg could not clip the WGC encoder tail"));
    }
    let corrected = record_recovery::verify_media(ffmpeg, ffprobe, clipped.path())
        .map_err(|cause| error(&cause.to_string()))?;
    if corrected.has_audio
        || corrected.decoded_video_frames < timing.accepted_frames()
        || corrected.decoded_video_frames >= media.decoded_video_frames
        || corrected.duration_ms > span_ms.saturating_add(100)
        || corrected.duration_ms.saturating_add(100) < span_ms
        || corrected.width != media.width
        || corrected.height != media.height
        || corrected.codec_name != media.codec_name
    {
        return Err(error(
            "WGC tail correction did not preserve native frames and capture duration",
        ));
    }
    record_recovery::replace_file_synced(clipped.path(), staging)
        .map_err(|cause| error(&format!("install corrected WGC checkpoint: {cause}")))?;
    Ok(corrected)
}
