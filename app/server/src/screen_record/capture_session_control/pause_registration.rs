//! A native worker may register its pause handle without retaining the take.

use super::{pause::refusal, *};
use cut_core::CutError;
use record_capture::{PauseHandle, RecordingStream};

impl CaptureSessionControl {
    /// Attach an already prepared native sound worker to this exact paused
    /// take. Membership and handle insertion share the timeline lock, so a
    /// Resume cannot observe one without the other. The caller retains and
    /// stops the worker if this returns an error.
    pub(crate) fn register_paused_audio_handle(
        &self,
        handle: Arc<dyn PauseHandle>,
    ) -> Result<(), CutError> {
        let stream = handle.stream();
        if !matches!(
            stream,
            RecordingStream::MicrophoneAudio | RecordingStream::SystemAudio
        ) || handle.requires_resume_activation()
        {
            return Err(refusal(
                "Only a prepared sound worker can join at a paused cut.",
            ));
        }
        let mut timeline = self.timeline();
        if !timeline.pause.enabled
            || self.stop_requested()
            || timeline.pause.handles.contains_key(&stream)
            || !timeline.coordinator.register_paused_audio_stream(stream)
        {
            return Err(refusal(
                "This sound stream cannot join the paused recording.",
            ));
        }
        timeline.pause.handles.insert(stream, handle);
        self.state.pause_ready.store(
            timeline.pause.handles.len() == timeline.coordinator.selected_streams().streams().len(),
            Ordering::Release,
        );
        Ok(())
    }

    pub(crate) fn pause_registration(
        &self,
    ) -> Arc<dyn Fn(Arc<dyn PauseHandle>) -> Result<(), String> + Send + Sync> {
        let state = Arc::downgrade(&self.state);
        Arc::new(move |handle| {
            let state = state.upgrade().ok_or_else(|| {
                "This recording has ended. Pause registration is unavailable.".to_owned()
            })?;
            CaptureSessionControl { state }
                .register_pause_handle(handle)
                .map_err(|error| error.to_string())
        })
    }
    /// Native adapters register their actual nonblocking command channel. A
    /// replacement, unselected stream or registration after an edge is refused.
    #[allow(
        dead_code,
        reason = "native route adapters register through this server seam"
    )]
    pub(crate) fn register_pause_handle(
        &self,
        handle: Arc<dyn PauseHandle>,
    ) -> Result<(), CutError> {
        let stream = handle.stream();
        let requires_activation = handle.requires_resume_activation();
        let mut timeline = self.timeline();
        let status = timeline.coordinator.status();
        if !timeline.pause.enabled || self.stop_requested() || status.phase.is_terminal() {
            return Err(refusal(
                "This recording is ending. Pause and resume are unavailable.",
            ));
        }
        if status.latest_generation.is_some()
            || !status.selected_streams.streams().contains(&stream)
            || timeline.pause.handles.contains_key(&stream)
        {
            return Err(refusal(
                "This recording already has its selected pause controls.",
            ));
        }
        if requires_activation {
            timeline
                .coordinator
                .register_resume_activation(stream)
                .map_err(refusal)?;
            if stream == RecordingStream::ScreenVideo {
                timeline.pause.screen_activation = true;
            }
        }
        timeline.pause.handles.insert(stream, handle);
        self.state.pause_ready.store(
            timeline.pause.handles.len() == status.selected_streams.streams().len(),
            Ordering::Release,
        );
        Ok(())
    }
}
