//! Capture Engine record-sink configuration and output ownership.

use std::path::Path;
use std::sync::Arc;

use record_core::Result;
use sha2::{Digest, Sha256};
use windows::core::Interface;
use windows::core::PCWSTR;
use windows::Win32::Media::MediaFoundation::{
    eAVEncH264VProfile_Base, IMFAttributes, IMFByteStream, IMFCaptureEngine,
    IMFCaptureEngineOnSampleCallback, IMFCaptureRecordSink, IMFMediaType, MFCreateAttributes,
    MFCreateMediaType, MFCreateSinkWriterFromURL, MFMediaType_Video,
    MFTranscodeContainerType_MPEG4, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFVideoInterlace_Progressive, MF_CAPTURE_ENGINE_PREFERRED_SOURCE_STREAM_FOR_VIDEO_PREVIEW,
    MF_CAPTURE_ENGINE_PREFERRED_SOURCE_STREAM_FOR_VIDEO_RECORD, MF_CAPTURE_ENGINE_SINK_TYPE_RECORD,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG2_PROFILE, MF_MT_SUBTYPE, MF_TRANSCODE_CONTAINERTYPE,
};
use windows::Win32::System::Com::IStream;

use super::windows_camera_gated::{GatedRecordOwner, RecordSampleCallback};
use super::windows_camera_signals::CaptureSignals;
use super::{camera_error, windows_error};
use crate::camera_finalization::{reserve_windows_no_replace_output, WindowsNoReplaceCameraStage};
use crate::PauseGate;

#[path = "windows_camera_record_obs.rs"]
mod obs;
pub(super) use obs::configure_obs_record;

pub(super) struct PreparedRecord {
    pub(super) output: IMFByteStream,
    pub(super) writer_stream: IStream,
    pub(super) stage: WindowsNoReplaceCameraStage,
    pub(super) gated: Option<GatedRecordOwner>,
    pub(super) record_callback: Option<IMFCaptureEngineOnSampleCallback>,
}

pub(super) fn configure_record(
    capture_directory: &Path,
    capture_id: &str,
    run_offset: u32,
    engine: &IMFCaptureEngine,
    gate: Option<PauseGate>,
    signals: Arc<CaptureSignals>,
) -> Result<PreparedRecord> {
    let artifact_id = camera_artifact_id(capture_id, run_offset);
    let video = format!("camera/{artifact_id}.mp4");
    // SAFETY: all types belong to the initialized Capture Engine; the output
    // stream itself wraps only the reserved CREATE_NEW leaf handle.
    unsafe {
        let record: IMFCaptureRecordSink = engine
            .GetSink(MF_CAPTURE_ENGINE_SINK_TYPE_RECORD)
            .map_err(|error| windows_error("open Windows camera record sink", error))?
            .cast()
            .map_err(|error| windows_error("cast Windows camera record sink", error))?;
        record
            .RemoveAllStreams()
            .map_err(|error| windows_error("reset Windows camera record sink", error))?;
        let source = engine
            .GetSource()
            .map_err(|error| windows_error("open Windows camera record source", error))?;
        let mut source_stream = MF_CAPTURE_ENGINE_PREFERRED_SOURCE_STREAM_FOR_VIDEO_RECORD.0;
        let mut native_type = source
            .GetCurrentDeviceMediaType(source_stream)
            .map_err(|error| windows_error("read Windows camera record media type", error))?;
        let raw_type = if gate.is_some() {
            // Capture Engine can only pass through a native H.264 recording stream.
            // In that case get raw frames from the device's preview stream.
            if native_type
                .GetGUID(&MF_MT_SUBTYPE)
                .map_err(|error| windows_error("read Windows camera record subtype", error))?
                == MFVideoFormat_H264
            {
                source_stream = MF_CAPTURE_ENGINE_PREFERRED_SOURCE_STREAM_FOR_VIDEO_PREVIEW.0;
                native_type = source
                    .GetCurrentDeviceMediaType(source_stream)
                    .map_err(|error| {
                        windows_error("read Windows camera preview media type", error)
                    })?;
            }
            Some(gated_video_type(&native_type, &MFVideoFormat_NV12)?)
        } else {
            None
        };
        let output_type = if let Some(raw_type) = &raw_type {
            gated_video_type(raw_type, &MFVideoFormat_H264)?
        } else {
            let output_type = MFCreateMediaType()
                .map_err(|error| windows_error("create Windows camera output media type", error))?;
            native_type
                .CopyAllItems(&output_type)
                .map_err(|error| windows_error("copy Windows camera output media type", error))?;
            output_type
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                .map_err(|error| windows_error("select Windows camera H.264 output", error))?;
            output_type
        };
        output_type
            .SetUINT32(&MF_MT_AVG_BITRATE, output_bitrate(&native_type)?)
            .map_err(|error| windows_error("set Windows camera output bitrate", error))?;
        let mut sink_index = 0_u32;
        // Baseline forbids B-slices. Keep the existing ungated fallback for
        // cameras that won't connect with an explicit output profile.
        let baseline =
            output_type.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32);
        if let Some(raw_type) = &raw_type {
            baseline.map_err(|error| windows_error("configure Windows camera encoder", error))?;
            // Apply the pause gate before H.264 encoding so every encoded
            // reference picture can reach the same MP4.
            record
                .AddStream(
                    source_stream,
                    raw_type,
                    None::<&IMFAttributes>,
                    Some(&mut sink_index),
                )
                .map_err(|error| {
                    windows_error("connect raw Windows camera record stream", error)
                })?;
        } else if baseline.is_err()
            || record
                .AddStream(
                    source_stream,
                    &output_type,
                    None::<&IMFAttributes>,
                    Some(&mut sink_index),
                )
                .is_err()
        {
            let _ = output_type.DeleteItem(&MF_MT_MPEG2_PROFILE);
            record
                .AddStream(
                    source_stream,
                    &output_type,
                    None::<&IMFAttributes>,
                    Some(&mut sink_index),
                )
                .map_err(|error| windows_error("connect Windows camera record stream", error))?;
        }
        let (output, writer_stream, stage) =
            reserve_windows_no_replace_output(capture_directory, artifact_id.clone(), video)?;
        let (gated, record_callback) = if let (Some(gate), Some(raw_type)) = (gate, raw_type) {
            let prepared = (|| -> Result<(GatedRecordOwner, IMFCaptureEngineOnSampleCallback)> {
                let gated = start_gated_writer(
                    capture_directory,
                    capture_id,
                    &artifact_id,
                    &output,
                    (&raw_type, &output_type),
                    gate,
                    signals,
                )?;
                let callback: IMFCaptureEngineOnSampleCallback = RecordSampleCallback {
                    gated: gated.record.clone(),
                }
                .into();
                record
                    .SetSampleCallback(sink_index, &callback)
                    .map_err(|error| {
                        windows_error("bind gated Windows camera sample callback", error)
                    })?;
                Ok((gated, callback))
            })();
            match prepared {
                Ok((gated, callback)) => (Some(gated), Some(callback)),
                Err(error) => {
                    release_unbound_output(output, writer_stream, stage);
                    return Err(error);
                }
            }
        } else {
            if let Err(error) = record.SetOutputByteStream(&output, &MFTranscodeContainerType_MPEG4)
            {
                release_unbound_output(output, writer_stream, stage);
                return Err(windows_error(
                    "bind handle-anchored Windows camera output",
                    error,
                ));
            }
            (None, None)
        };
        Ok(PreparedRecord {
            output,
            writer_stream,
            stage,
            gated,
            record_callback,
        })
    }
}

/// The common raw NV12 to H.264 path for a device callback and the OBS bridge.
fn start_gated_writer(
    capture_directory: &Path,
    capture_id: &str,
    artifact_id: &str,
    output: &IMFByteStream,
    (raw_type, output_type): (&IMFMediaType, &IMFMediaType),
    gate: PauseGate,
    signals: Arc<CaptureSignals>,
) -> Result<GatedRecordOwner> {
    // SAFETY: media types and the reserved output stream are valid MF objects.
    unsafe {
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)
            .map_err(|error| windows_error("configure Windows camera sink writer", error))?;
        let attributes = attributes.ok_or_else(|| {
            camera_error("configure Windows camera sink writer", "no attribute store")
        })?;
        attributes
            .SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)
            .map_err(|error| windows_error("select Windows camera MP4 container", error))?;
        let writer = MFCreateSinkWriterFromURL(PCWSTR::null(), output, &attributes)
            .map_err(|error| windows_error("create Windows camera sink writer", error))?;
        let stream = writer
            .AddStream(output_type)
            .map_err(|error| windows_error("connect Windows camera sink writer", error))?;
        writer
            .SetInputMediaType(stream, raw_type, None::<&IMFAttributes>)
            .map_err(|error| windows_error("set Windows camera sink writer input", error))?;
        writer
            .BeginWriting()
            .map_err(|error| windows_error("start Windows camera sink writer", error))?;
        GatedRecordOwner::new(
            writer,
            stream,
            gate,
            signals,
            capture_directory,
            capture_id,
            &format!("{artifact_id}.mp4"),
        )
    }
}

fn gated_video_type(source: &IMFMediaType, subtype: &windows::core::GUID) -> Result<IMFMediaType> {
    // SAFETY: the source belongs to the initialized Capture Engine. The
    // requested layout is negotiated independently of the source buffer layout.
    unsafe {
        (|| -> windows::core::Result<IMFMediaType> {
            let media_type = MFCreateMediaType()?;
            media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            media_type.SetGUID(&MF_MT_SUBTYPE, subtype)?;
            media_type.SetUINT64(&MF_MT_FRAME_SIZE, source.GetUINT64(&MF_MT_FRAME_SIZE)?)?;
            media_type.SetUINT64(&MF_MT_FRAME_RATE, source.GetUINT64(&MF_MT_FRAME_RATE)?)?;
            media_type.SetUINT32(
                &MF_MT_INTERLACE_MODE,
                source
                    .GetUINT32(&MF_MT_INTERLACE_MODE)
                    .unwrap_or(MFVideoInterlace_Progressive.0 as u32),
            )?;
            Ok(media_type)
        })()
        .map_err(|error| windows_error("configure gated Windows camera media type", error))
    }
}

fn release_unbound_output(
    output: IMFByteStream,
    writer_stream: IStream,
    stage: WindowsNoReplaceCameraStage,
) {
    let _ = unsafe { output.Close() };
    drop(output);
    drop(writer_stream);
    drop(stage);
}

fn output_bitrate(
    media_type: &windows::Win32::Media::MediaFoundation::IMFMediaType,
) -> Result<u32> {
    // SAFETY: packed media type attributes belong to the initialized source.
    unsafe {
        let size = media_type
            .GetUINT64(&MF_MT_FRAME_SIZE)
            .map_err(|error| windows_error("read Windows camera output dimensions", error))?;
        let rate = media_type
            .GetUINT64(&MF_MT_FRAME_RATE)
            .map_err(|error| windows_error("read Windows camera output FPS", error))?;
        let pixels = (size >> 32).checked_mul(size & u64::from(u32::MAX));
        pixels
            .and_then(|value| value.checked_mul(rate >> 32))
            .and_then(|value| value.checked_div((rate & u64::from(u32::MAX)).max(1)))
            .and_then(|value| value.checked_div(3))
            .filter(|value| *value != 0)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or_else(|| {
                camera_error(
                    "configure Windows camera output bitrate",
                    "camera media type has unsupported dimensions or frame rate",
                )
            })
    }
}

fn camera_artifact_id(capture_id: &str, run_offset: u32) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"shellx-cut/windows-camera-artifact/v1\0");
    hasher.update(capture_id.as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    let stem = format!("camera_{}", &digest[..32]);
    if run_offset == 0 {
        stem
    } else {
        format!("{stem}_run_{run_offset:06}")
    }
}
