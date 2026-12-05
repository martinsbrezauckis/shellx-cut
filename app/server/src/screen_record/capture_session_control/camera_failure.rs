//! A Windows camera can leave a take whose screen and sound are still owned.

use record_capture::RecordingStream;

use super::*;

impl CaptureSessionControl {
    pub(in crate::screen_record) fn report_camera_failure(&self, notice: &'static str) {
        let _ = self.state.camera_notice.set(notice);
    }

    pub(in crate::screen_record) fn screen_continues_after_camera_loss(&self) -> bool {
        let timeline = self.timeline();
        timeline
            .coordinator
            .selected_streams()
            .streams()
            .contains(&RecordingStream::ScreenVideo)
            && !timeline
                .paused_settings
                .as_ref()
                .is_some_and(|settings| settings.camera_only_in_progress())
    }

    pub(in crate::screen_record) fn retire_failed_camera(&self) -> bool {
        let Ok(_request) = self.state.pause_request.try_lock() else {
            return false;
        };
        if self.resume_selection_pending() {
            return false;
        }
        let mut timeline = self.timeline();
        if !timeline.coordinator.retire_failed_camera() {
            return false;
        }
        timeline.pause.handles.remove(&RecordingStream::CameraVideo);
        timeline.recording_scenes_camera_admitted = false;
        if let Some(settings) = timeline.paused_settings.as_mut() {
            settings.retire_failed_camera();
        }
        let ready =
            timeline.pause.handles.len() == timeline.coordinator.selected_streams().streams().len();
        self.state.pause_ready.store(ready, Ordering::Release);
        true
    }
}
