//! Admission and verified camera retirement for an explicit off choice.

use super::*;
use record_capture::ResumeActivationStatus;

pub(in crate::screen_record) fn ready_to_finish_disabled_camera(
    activation: &ResumeActivationStatus,
    generation: u64,
    paused: bool,
    first_screen_frame: bool,
) -> bool {
    activation.generation == generation
        && !activation.terminal
        && activation.failure.is_none()
        && paused
        && first_screen_frame
        && activation
            .awaiting_streams
            .contains(&RecordingStream::CameraVideo)
}

pub(super) fn finish_disabled_camera_at_cut(
    owner: &mut PrivateCameraOwner,
) -> record_core::Result<CameraCaptureOutcome> {
    owner
        .stop_runs(CameraTerminalState::Complete)
        .map(CameraCaptureOutcome::disabled_at_cut)
}
