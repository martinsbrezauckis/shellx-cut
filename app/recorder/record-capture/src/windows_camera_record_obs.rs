//! OBS raw NV12 media type and gated recorder setup.

use std::path::Path;
use std::sync::Arc;

use record_core::Result;
use windows::Win32::Media::MediaFoundation::{
    eAVEncH264VProfile_Base, MFCreateMediaType, MFMediaType_Video, MFVideoFormat_H264,
    MFVideoFormat_NV12, MFVideoInterlace_Progressive, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_SUBTYPE,
};

use super::{
    camera_artifact_id, camera_error, gated_video_type, output_bitrate, release_unbound_output,
    reserve_windows_no_replace_output, start_gated_writer, windows_error, CaptureSignals,
    PauseGate, PreparedRecord,
};

/// Start the same gated H.264 writer for raw NV12 frames supplied by OBS.
/// The bridge calls `gated.record.on_sample` with its validated samples.
pub(in super::super) fn configure_obs_record(
    capture_directory: &Path,
    capture_id: &str,
    run_offset: u32,
    (width, height): (u32, u32),
    frame_duration_hns: i64,
    gate: PauseGate,
    signals: Arc<CaptureSignals>,
) -> Result<PreparedRecord> {
    let (frame_size, frame_rate) = obs_nv12_layout(width, height, frame_duration_hns)?;
    // SAFETY: Media Foundation is initialized by the camera owner before record setup.
    unsafe {
        let raw_type = MFCreateMediaType()
            .map_err(|error| windows_error("create OBS NV12 media type", error))?;
        raw_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|error| windows_error("set OBS video major type", error))?;
        raw_type
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
            .map_err(|error| windows_error("set OBS NV12 subtype", error))?;
        raw_type
            .SetUINT64(&MF_MT_FRAME_SIZE, frame_size)
            .map_err(|error| windows_error("set OBS frame size", error))?;
        raw_type
            .SetUINT64(&MF_MT_FRAME_RATE, frame_rate)
            .map_err(|error| windows_error("set OBS frame rate", error))?;
        raw_type
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(|error| windows_error("set OBS progressive video", error))?;
        let output_type = gated_video_type(&raw_type, &MFVideoFormat_H264)?;
        output_type
            .SetUINT32(&MF_MT_AVG_BITRATE, output_bitrate(&raw_type)?)
            .map_err(|error| windows_error("set OBS H.264 bitrate", error))?;
        output_type
            .SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32)
            .map_err(|error| windows_error("set OBS H.264 baseline profile", error))?;
        let artifact_id = camera_artifact_id(capture_id, run_offset);
        let video = format!("camera/{artifact_id}.mp4");
        let (output, writer_stream, stage) =
            reserve_windows_no_replace_output(capture_directory, artifact_id.clone(), video)?;
        match start_gated_writer(
            capture_directory,
            capture_id,
            &artifact_id,
            &output,
            (&raw_type, &output_type),
            gate,
            signals,
        ) {
            Ok(gated) => Ok(PreparedRecord {
                output,
                writer_stream,
                stage,
                gated: Some(gated),
                record_callback: None,
            }),
            Err(error) => {
                release_unbound_output(output, writer_stream, stage);
                Err(error)
            }
        }
    }
}

fn obs_nv12_layout(width: u32, height: u32, frame_duration_hns: i64) -> Result<(u64, u64)> {
    let frame_bytes = width
        .checked_mul(height)
        .and_then(|area| area.checked_div(2))
        .and_then(|half| half.checked_mul(3));
    let duration = u32::try_from(frame_duration_hns)
        .ok()
        .filter(|value| *value > 0);
    if width == 0
        || height == 0
        || !width.is_multiple_of(2)
        || !height.is_multiple_of(2)
        || frame_bytes.is_none()
    {
        return Err(camera_error(
            "configure OBS camera media type",
            "invalid NV12 dimensions",
        ));
    }
    let Some(duration) = duration else {
        return Err(camera_error(
            "configure OBS camera media type",
            "invalid frame duration",
        ));
    };
    Ok((
        (u64::from(width) << 32) | u64::from(height),
        (10_000_000_u64 << 32) | u64::from(duration),
    ))
}

#[cfg(test)]
mod obs_layout_tests {
    use super::obs_nv12_layout;

    #[test]
    fn packs_nv12_dimensions_and_hundred_nanosecond_frame_duration() {
        let (size, rate) = obs_nv12_layout(1920, 1080, 333_333).unwrap();
        assert_eq!(size, (1920_u64 << 32) | 1080);
        assert_eq!(rate, (10_000_000_u64 << 32) | 333_333);
    }

    #[test]
    fn rejects_invalid_nv12_layout_and_frame_duration() {
        for (width, height, duration) in [
            (0, 1080, 333_333),
            (1920, 0, 333_333),
            (1919, 1080, 333_333),
            (1920, 1079, 333_333),
            (u32::MAX - 1, u32::MAX - 1, 333_333),
            (1920, 1080, 0),
            (1920, 1080, -1),
            (1920, 1080, i64::from(u32::MAX) + 1),
        ] {
            assert!(obs_nv12_layout(width, height, duration).is_err());
        }
    }
}
