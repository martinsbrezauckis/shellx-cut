//! Keep Windows camera diagnostics and failure handling inside the take owner.

use std::{
    sync::{atomic::AtomicBool, mpsc},
    time::{Duration, Instant},
};

use record_capture::{
    private_camera_owner::{CameraFailure, PrivateCameraOwner},
    CaptureClock, CAMERA_LIVE_NOTICE, CAMERA_START_NOTICE,
};
use record_core::{CameraTerminalState, RecordError, Result};

use super::{camera_error, CameraCaptureOutcome, CaptureSessionControl};

pub(in crate::screen_record) struct WindowsCameraWatch {
    capture_id: String,
    device_id: String,
    control: CaptureSessionControl,
    needs_retirement: bool,
}

impl WindowsCameraWatch {
    pub(super) fn new(
        capture_id: String,
        device_id: String,
        control: CaptureSessionControl,
    ) -> Self {
        Self {
            capture_id,
            device_id,
            control,
            needs_retirement: false,
        }
    }

    pub(super) fn start_failed(&mut self, error: RecordError) -> CameraCaptureOutcome {
        let kind = match error.message.as_str() {
            "wait for first delivered camera frame" => "no_picture_at_start",
            "wait for Windows Camera Capture Engine event" => "capture_engine_start",
            "share Windows gated camera writer" => "sink_writer_marshalling",
            _ => "start",
        };
        self.report(
            &self.device_id,
            kind,
            native_code(&error),
            CAMERA_START_NOTICE,
        );
        self.needs_retirement = true;
        CameraCaptureOutcome::windows_failure(Vec::new(), CAMERA_START_NOTICE)
    }

    pub(in crate::screen_record) fn stream_failed(
        &mut self,
        owner: &mut PrivateCameraOwner,
        clock: &CaptureClock,
        stop: &AtomicBool,
        failure: CameraFailure,
    ) -> Result<CameraCaptureOutcome> {
        let device = owner
            .active_device_id()
            .unwrap_or(&self.device_id)
            .to_owned();
        let (kind, code) = match failure {
            CameraFailure::Stream { hresult } => ("stream_failed", hresult),
            CameraFailure::NoPicture => ("no_picture", None),
        };
        if !self.control.screen_continues_after_camera_loss() {
            self.log(&device, kind, code);
            super::super::camera_pause_worker::stop_take(clock, stop);
            owner.stop_runs(CameraTerminalState::DeviceLost)?;
            return Err(camera_error(
                "The camera could not continue the recording.",
                "Choose a working camera before starting another recording.",
            ));
        }
        // Publish the warning before potentially slow native writer teardown.
        self.report(&device, kind, code, CAMERA_LIVE_NOTICE);
        let runs = owner
            .stop_runs(CameraTerminalState::DeviceLost)
            .unwrap_or_else(|error| {
                self.log(&device, "stop", native_code(&error));
                Vec::new()
            });
        self.needs_retirement = true;
        Ok(CameraCaptureOutcome::windows_failure(
            runs,
            CAMERA_LIVE_NOTICE,
        ))
    }

    pub(in crate::screen_record) fn failed(&self) -> bool {
        self.control.camera_notice().is_some()
    }

    pub(in crate::screen_record) fn retire_if_ready(&mut self) {
        if self.needs_retirement && self.control.retire_failed_camera() {
            self.needs_retirement = false;
        }
    }

    pub(in crate::screen_record) fn finish(
        &self,
        owner: &mut PrivateCameraOwner,
        terminal: CameraTerminalState,
    ) -> Result<CameraCaptureOutcome> {
        let device = owner
            .active_device_id()
            .unwrap_or(&self.device_id)
            .to_owned();
        match owner.stop_runs(terminal) {
            Ok(runs) if !runs.is_empty() || terminal != CameraTerminalState::Complete => {
                Ok(CameraCaptureOutcome::ordinary(runs))
            }
            Ok(_) if self.control.screen_continues_after_camera_loss() => {
                self.report(&device, "no_picture", None, CAMERA_LIVE_NOTICE);
                Ok(CameraCaptureOutcome::windows_failure(
                    Vec::new(),
                    CAMERA_LIVE_NOTICE,
                ))
            }
            Ok(runs) => Ok(CameraCaptureOutcome::ordinary(runs)),
            Err(error) => {
                self.log(&device, "stop", native_code(&error));
                if !self.control.screen_continues_after_camera_loss() {
                    return Err(error);
                }
                self.control.report_camera_failure(CAMERA_LIVE_NOTICE);
                Ok(CameraCaptureOutcome::windows_failure(
                    Vec::new(),
                    CAMERA_LIVE_NOTICE,
                ))
            }
        }
    }

    pub(super) fn run_without_pause(
        &mut self,
        owner: &mut PrivateCameraOwner,
        terminal: &mpsc::Receiver<CameraTerminalState>,
        clock: &CaptureClock,
        stop: &AtomicBool,
        mut ended: Option<CameraCaptureOutcome>,
    ) -> Result<CameraCaptureOutcome> {
        loop {
            match terminal.recv_timeout(Duration::from_millis(100)) {
                Ok(state) => return ended.map_or_else(|| self.finish(owner, state), Ok),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(camera_error(
                        "camera capture lost its terminal authority",
                        "the screen recording owner dropped before sending CameraTerminalState",
                    ));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if ended.is_none() && !stop.load(std::sync::atomic::Ordering::Acquire) {
                        if let Some(failure) = owner.capture_failure(Instant::now()) {
                            ended = Some(self.stream_failed(owner, clock, stop, failure)?);
                        }
                    }
                }
            }
        }
    }

    fn report(&self, device: &str, kind: &'static str, hresult: Option<u32>, notice: &'static str) {
        self.log(device, kind, hresult);
        self.control.report_camera_failure(notice);
    }

    fn log(&self, device: &str, kind: &'static str, hresult: Option<u32>) {
        // Only the enumerator's opaque SHA-256 token may enter the log. Start
        // args can also supply a missing or arbitrarily spelled device token.
        let device = device
            .strip_prefix("win_camera_")
            .filter(|id| id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .map_or("unavailable", |_| device);
        tracing::warn!(
            capture_id = %self.capture_id,
            camera_device_id = device,
            failure_kind = kind,
            hresult = hresult.map(|code| format!("0x{code:08x}")),
            "Windows recording camera failed"
        );
    }
}

fn native_code(error: &RecordError) -> Option<u32> {
    // Capture Engine errors embed HRESULTs in their private diagnostics.
    // Copy only the numeric token, never the surrounding native text.
    error.cause.split("0x").skip(1).find_map(|tail| {
        let token = tail.get(..8)?;
        if tail.as_bytes().get(8).is_some_and(u8::is_ascii_hexdigit) {
            return None;
        }
        u32::from_str_radix(token, 16).ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn camera_loss_is_visible_while_screen_and_system_sound_remain_active() {
        let control = CaptureSessionControl::new(None, false, true, false);
        control.enable_pause(true).unwrap();
        let clock = CaptureClock::new().with_pause_gate(control.pause_gate());
        control.backend_started_at(Instant::now());
        let stop = control.stop_signal();
        let dir = tempfile::tempdir().unwrap();
        let mut owner = PrivateCameraOwner::reserve(dir.path(), "cap_camera_loss").unwrap();
        let mut watch =
            WindowsCameraWatch::new("cap_camera_loss".into(), "fixture".into(), control.clone());

        watch
            .stream_failed(&mut owner, &clock, &stop, CameraFailure::NoPicture)
            .unwrap();
        watch.retire_if_ready();

        assert_eq!(control.camera_notice(), Some(CAMERA_LIVE_NOTICE));
        assert!(!stop.load(Ordering::Acquire));
        assert!(!control.pause_gate().is_paused());
        assert_eq!(
            control.status().selected_streams.streams(),
            &[
                record_capture::RecordingStream::ScreenVideo,
                record_capture::RecordingStream::SystemAudio
            ],
        );
    }
}
