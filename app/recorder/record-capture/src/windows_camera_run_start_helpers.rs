use super::*;

pub(super) fn release_start_failure(
    engine: IMFCaptureEngine,
    events: IMFCaptureEngineOnEventCallback,
    samples: IMFCaptureEngineOnSampleCallback,
    signals: Arc<CaptureSignals>,
    prepared: Option<PreparedRecord>,
    record_start_accepted: bool,
) {
    signals.stop_accepting_samples();
    let _ = unsafe { engine.StopRecord(true, true) };
    if record_start_accepted {
        let _ = signals.wait_for(EventKind::RecordStopped, CAPTURE_EVENT_TIMEOUT);
    }
    if let Some(gated) = prepared.as_ref().and_then(|record| record.gated.as_ref()) {
        let _ = gated.record.finalize();
    }
    let close_error = prepared
        .as_ref()
        .and_then(|record| unsafe { record.output.Close().err() });
    let _ = unsafe { engine.StopPreview() };
    drop(engine);
    drop(events);
    drop(samples);
    if let Some(record) = prepared {
        drop(record.record_callback);
        drop(record.gated);
        drop(record.output);
        drop(record.writer_stream);
        drop(record.stage);
    }
    drop(close_error);
}

pub(super) fn configure_preview(
    engine: &IMFCaptureEngine,
    samples: &IMFCaptureEngineOnSampleCallback,
) -> Result<()> {
    // SAFETY: every interface belongs to this initialized Capture Engine.
    unsafe {
        let preview: IMFCapturePreviewSink = engine
            .GetSink(MF_CAPTURE_ENGINE_SINK_TYPE_PREVIEW)
            .map_err(|error| windows_error("open Windows camera preview sink", error))?
            .cast()
            .map_err(|error| windows_error("cast Windows camera preview sink", error))?;
        preview
            .RemoveAllStreams()
            .map_err(|error| windows_error("reset Windows camera preview sink", error))?;
        let source = engine
            .GetSource()
            .map_err(|error| windows_error("open Windows camera source", error))?;
        let media_type = source
            .GetCurrentDeviceMediaType(
                MF_CAPTURE_ENGINE_PREFERRED_SOURCE_STREAM_FOR_VIDEO_PREVIEW.0,
            )
            .map_err(|error| windows_error("read Windows camera preview media type", error))?;
        let mut sink_index = 0_u32;
        preview
            .AddStream(
                MF_CAPTURE_ENGINE_PREFERRED_SOURCE_STREAM_FOR_VIDEO_PREVIEW.0,
                &media_type,
                None::<&IMFAttributes>,
                Some(&mut sink_index),
            )
            .map_err(|error| windows_error("connect Windows camera preview stream", error))?;
        preview
            .SetSampleCallback(sink_index, samples)
            .map_err(|error| windows_error("receive Windows camera preview samples", error))
    }
}
