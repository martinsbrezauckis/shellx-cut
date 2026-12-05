use super::*;

impl CaptureSignals {
    pub(in super::super) fn stop_snapshot(&self) -> StopSignalSnapshot {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        StopSignalSnapshot {
            record_stopped: state.record_stopped,
            record_stopped_hresult: state.record_stopped_hresult,
            preview_shutdown_after_record_stop: state.preview_shutdown_after_record_stop,
            fatal_error: state.fatal_error,
            first_failure: state.first_failure.clone(),
        }
    }

    pub(in super::super) fn take_observations(&self) -> Vec<CameraFrameObservation> {
        std::mem::take(
            &mut self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .observations,
        )
    }
}

pub(super) fn event_result(flags: &EventFlags, kind: EventKind) -> Option<bool> {
    match kind {
        EventKind::Initialized => flags.initialized,
        EventKind::PreviewStarted => flags.preview_started,
        EventKind::RecordStarted => flags.record_started,
        EventKind::RecordStopped => flags.record_stopped,
    }
}

pub(super) fn event_error(
    cause: &str,
    requested: EventKind,
    first_failure: Option<&str>,
) -> record_core::RecordError {
    camera_error(
        "wait for Windows Camera Capture Engine event",
        format!(
            "{cause}; requested={requested:?}; first_failure={}",
            first_failure.unwrap_or("none")
        ),
    )
}

pub(super) fn device_lost_error() -> record_core::RecordError {
    camera_error(
        "wait for Windows Camera Capture Engine event",
        "Media Foundation reported Windows camera device loss",
    )
}

#[implement(IMFCaptureEngineOnEventCallback, IAgileObject)]
pub(in super::super) struct EventCallback {
    pub(in super::super) signals: Arc<CaptureSignals>,
}

impl IMFCaptureEngineOnEventCallback_Impl for EventCallback_Impl {
    fn OnEvent(&self, event: windows::core::Ref<IMFMediaEvent>) -> windows::core::Result<()> {
        let event = event.ok()?;
        unsafe {
            self.signals
                .on_event(event.GetExtendedType()?, event.GetStatus()?);
        }
        Ok(())
    }
}

impl IAgileObject_Impl for EventCallback_Impl {}

#[implement(IMFCaptureEngineOnSampleCallback, IAgileObject)]
pub(in super::super) struct SampleCallback {
    pub(in super::super) signals: Arc<CaptureSignals>,
}

impl IMFCaptureEngineOnSampleCallback_Impl for SampleCallback_Impl {
    fn OnSample(&self, sample: windows::core::Ref<IMFSample>) -> windows::core::Result<()> {
        let sample = sample.ok()?;
        unsafe {
            let sample_time = sample.GetSampleTime().inspect_err(|error| {
                self.signals.note_sample_getter_error("time", error);
            })?;
            let duration = sample.GetSampleDuration().inspect_err(|error| {
                self.signals.note_sample_getter_error("duration", error);
            })?;
            self.signals.on_sample(sample_time, duration);
        }
        Ok(())
    }
}

impl IAgileObject_Impl for SampleCallback_Impl {}

#[cfg(test)]
mod gated_tests {
    use super::*;

    #[test]
    fn preview_proves_device_ready_without_publishing_a_paused_camera_frame() {
        let signals = CaptureSignals::new(Instant::now());
        signals.on_sample(1_000_000, 333_333);
        assert!(signals.wait_for_first_preview_frame(Duration::ZERO).is_ok());
        assert!(signals.take_observations().is_empty());
    }
}
