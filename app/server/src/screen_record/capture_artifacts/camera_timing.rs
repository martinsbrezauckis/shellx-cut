//! Validate a camera timing claim against the video stream.

use std::path::Path;

use cut_core::CutError;
use record_core::CameraArtifact;

/// Admit the complete claimed clock or refuse it before projection or placement.
pub(crate) fn verified_camera_end(
    video_path: &Path,
    artifact: &CameraArtifact,
) -> Result<u64, CutError> {
    let measured = cut_media::probe(video_path)?;
    // Container duration can come from an audio track. Use the camera video's
    // own measured stream duration before admitting a look past the screen.
    let video_duration_ms = measured.raw["streams"]
        .as_array()
        .and_then(|streams| {
            streams.iter().find(|stream| {
                stream["codec_type"] == "video"
                    && stream["disposition"]["attached_pic"]
                        .as_i64()
                        .or_else(|| stream["attached_pic"].as_i64())
                        .unwrap_or(0)
                        == 0
            })
        })
        .and_then(|stream| stream["duration"].as_str())
        .and_then(|duration| duration.parse::<f64>().ok())
        // The camera joiner admits at most seven days of video.
        .filter(|duration| {
            duration.is_finite()
                && *duration > 0.0
                && *duration <= super::camera_join::MAX_CAMERA_TAKE_MS as f64 / 1000.0
        })
        .map(|duration| (duration * 1000.0).round() as u64);
    if measured.kind != cut_media::probe::kinds::VIDEO
        || !video_duration_ms.is_some_and(|duration| duration >= artifact.media.duration_ms)
    {
        return Err(CutError::new(
            cut_core::error_codes::CONFLICT,
            "The recorded camera timing exceeds the available video.",
            "The saved camera duration is longer than the camera file's measured duration.",
        )
        .with_suggested_action(
            "Keep the recording folder and restore its matching camera information, or make a new recording.",
        ));
    }
    Ok(artifact.clock.end_frame_offset_ms)
}
