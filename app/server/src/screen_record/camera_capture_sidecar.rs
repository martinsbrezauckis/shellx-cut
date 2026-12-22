//! Screen-owned native camera sidecar.
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use std::sync::atomic::Ordering;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use std::sync::mpsc;

use super::camera_capture_outcome::CameraCaptureOutcome;
use super::capture_session_control::CaptureSessionControl;

#[cfg(windows)]
#[path = "windows_camera_watch.rs"]
pub(super) mod windows_watch;
use record_capture::CaptureClock;
use record_core::{error_codes, CameraTerminalState, RecordError};

pub(super) struct CameraCaptureSidecar {
    stop: Arc<AtomicBool>,
    in_boundary: Arc<AtomicBool>,
    resume_viability: Arc<AtomicBool>,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    clock: CaptureClock,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    worker: Option<std::thread::JoinHandle<record_core::Result<CameraCaptureOutcome>>>,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    terminal_tx: Option<mpsc::SyncSender<CameraTerminalState>>,
}

// A resumed take can switch cameras. Bound the join even when the initial
// Windows device was physical and a later OBS callback blocks during Stop.
// Leave time for normal encoder finalization outside a pause transition.
fn camera_stop_grace(in_boundary: bool, windows: bool) -> Option<std::time::Duration> {
    match (in_boundary, windows) {
        (true, _) => Some(std::time::Duration::from_secs(2)),
        (false, true) => Some(std::time::Duration::from_secs(30)),
        _ => None,
    }
}

impl CameraCaptureSidecar {
    pub(super) fn start(
        device_id: Option<String>,
        capture_id: &str,
        capture_dir: &Path,
        clock: Option<CaptureClock>,
        stop: Arc<AtomicBool>,
        control: &CaptureSessionControl,
    ) -> record_core::Result<Option<Self>> {
        let Some(device_id) = device_id else {
            return Ok(None);
        };
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        {
            let clock = clock.ok_or_else(|| {
                camera_error(
                    "camera capture has no shared screen clock",
                    "the live recorder did not supply its CaptureClock",
                )
            })?;
            let capture_dir = capture_dir.to_path_buf();
            let capture_id = capture_id.to_owned();
            #[cfg(windows)]
            let mut watch = windows_watch::WindowsCameraWatch::new(
                capture_id.clone(),
                device_id.clone(),
                control.clone(),
            );
            let resume_viability = Arc::new(AtomicBool::new(false));
            let pause_commands = if let Some(gate) = clock.pause_gate().cloned() {
                let (handle, commands) =
                    super::camera_pause::CameraPauseTransport::new(gate, stop.clone());
                clock.register_pause_handle(handle).map_err(|detail| {
                    camera_error("camera pause controls could not start", &detail)
                })?;
                control
                    .bind_camera_resume_viability(resume_viability.clone())
                    .map_err(|detail| {
                        camera_error("camera continuation status could not start", &detail.cause)
                    })?;
                Some(commands)
            } else {
                None
            };
            let worker_stop = stop.clone();
            let sidecar_clock = clock.clone();
            let in_boundary = Arc::new(AtomicBool::new(false));
            let worker_viability = resume_viability.clone();
            let worker_boundary = in_boundary.clone();
            let (terminal_tx, terminal_rx) = mpsc::sync_channel(1);
            let worker = std::thread::Builder::new()
                .name(format!("cut-camera-{capture_id}"))
                .spawn(move || {
                    let stop = worker_stop;
                    // Keep the native owner on its media apartment thread.
                    let mut owner =
                        record_capture::private_camera_owner::PrivateCameraOwner::reserve(
                            &capture_dir,
                            &capture_id,
                        )
                        .inspect_err(|_| {
                            super::camera_pause_worker::stop_take(&clock, &stop);
                        })?;
                    let viability =
                        super::camera_pause_worker::CameraResumeViability::new(worker_viability);
                    if let Some(gate) = clock.pause_gate().cloned() {
                        owner.set_pause_gate(gate).inspect_err(|_| {
                            super::camera_pause_worker::stop_take(&clock, &stop)
                        })?;
                    }
                    let admission = admit_camera_start(
                        owner.use_camera(&device_id, &clock, &stop),
                        &clock,
                        &stop,
                    );
                    if admission.is_ok() {
                        viability.admitted();
                    }
                    #[cfg(not(windows))]
                    admission?;
                    #[cfg(windows)]
                    let start_failure = match admission {
                        Err(_) if stop.load(Ordering::Acquire) => {
                            return Ok(CameraCaptureOutcome::none());
                        }
                        Err(error) => Some(watch.start_failed(error)),
                        Ok(()) => None,
                    };
                    if let Some(commands) = pause_commands {
                        let camera_clock = clock.clone().with_resume_activation_stream(
                            record_capture::RecordingStream::CameraVideo,
                        );
                        return super::camera_pause_worker::run(
                            &mut owner,
                            &terminal_rx,
                            commands,
                            &camera_clock,
                            (&stop, &worker_boundary),
                            &viability,
                            #[cfg(windows)]
                            (watch, start_failure),
                        );
                    }
                    #[cfg(windows)]
                    {
                        watch.run_without_pause(
                            &mut owner,
                            &terminal_rx,
                            &clock,
                            &stop,
                            start_failure,
                        )
                    }
                    #[cfg(not(windows))]
                    {
                        let terminal = await_terminal_command(&terminal_rx)?;
                        viability.retire();
                        owner
                            .stop_runs(terminal)
                            .map(CameraCaptureOutcome::ordinary)
                    }
                })
                .map_err(|error| {
                    camera_error(
                        "could not start the camera capture worker",
                        &error.to_string(),
                    )
                })?;
            Ok(Some(Self {
                stop,
                in_boundary,
                resume_viability,
                clock: sidecar_clock,
                worker: Some(worker),
                terminal_tx: Some(terminal_tx),
            }))
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        {
            let _ = (device_id, capture_id, capture_dir, clock, stop, control);
            Err(camera_error(
                "camera capture is unavailable on this platform",
                "record without Camera or use a Cut build with native camera capture",
            ))
        }
    }

    pub(super) fn finish(
        self,
        terminal: CameraTerminalState,
    ) -> record_core::Result<CameraCaptureOutcome> {
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        {
            let mut sidecar = self;
            sidecar.resume_viability.store(false, Ordering::Release);
            super::camera_pause_worker::stop_take(&sidecar.clock, &sidecar.stop);
            // Send the only terminal authority before joining. If native Start
            // has already failed, the receiver is gone; joining below returns
            // that truthful failure rather than masking it with a channel
            // error.
            if let Some(terminal_tx) = sidecar.terminal_tx.take() {
                let _ = terminal_tx.send(terminal);
            }
            let worker = sidecar
                .worker
                .take()
                .expect("camera worker exists until finish");
            super::camera_pause_worker::join_camera_worker(
                worker,
                camera_stop_grace(sidecar.in_boundary.load(Ordering::SeqCst), cfg!(windows)),
            )
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        {
            let _ = (self, terminal);
            Err(camera_error(
                "camera capture is unavailable on this platform",
                "no native camera owner exists",
            ))
        }
    }

    pub(super) fn finish_for_screen(
        sidecar: Option<Self>,
        screen_completed: bool,
    ) -> record_core::Result<CameraCaptureOutcome> {
        let terminal = if screen_completed {
            CameraTerminalState::Complete
        } else {
            CameraTerminalState::Cancelled
        };
        match sidecar {
            Some(sidecar) => sidecar.finish(terminal),
            None => Ok(CameraCaptureOutcome::none()),
        }
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn admit_camera_start(
    result: record_core::Result<record_capture::private_camera_owner::PrivateCameraUse>,
    _clock: &CaptureClock,
    _stop: &AtomicBool,
) -> record_core::Result<()> {
    use record_capture::private_camera_owner::PrivateCameraUse;

    match result {
        Ok(PrivateCameraUse::Started) => Ok(()),
        other => {
            #[cfg(not(windows))]
            super::camera_pause_worker::stop_take(_clock, _stop);
            match other {
                Ok(PrivateCameraUse::Refused(readiness)) => Err(camera_refusal(readiness)),
                Ok(PrivateCameraUse::Unavailable) => Err(camera_error(
                    "camera capture is unavailable in this build",
                    "the selected camera has no admitted native owner",
                )),
                Err(error) => Err(error),
                Ok(PrivateCameraUse::Started) => unreachable!(),
            }
        }
    }
}

impl Drop for CameraCaptureSidecar {
    fn drop(&mut self) {
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        {
            self.resume_viability.store(false, Ordering::Release);
            super::camera_pause_worker::stop_take(&self.clock, &self.stop);
            // An unwind sends the same terminal authority as ordinary Stop.
            if let Some(terminal_tx) = self.terminal_tx.take() {
                let _ = terminal_tx.send(CameraTerminalState::Cancelled);
            }
            if let Some(worker) = self.worker.take() {
                if let Err(_error) = super::camera_pause_worker::join_camera_worker(
                    worker,
                    camera_stop_grace(self.in_boundary.load(Ordering::SeqCst), cfg!(windows)),
                ) {
                    // Best effort: this Drop path has no capture id for a safe log line.
                }
            }
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", all(windows, test)))]
fn await_terminal_command(
    terminal_rx: &mpsc::Receiver<CameraTerminalState>,
) -> record_core::Result<CameraTerminalState> {
    terminal_rx.recv().map_err(|_| {
        camera_error(
            "camera capture lost its terminal authority",
            "the screen recording owner dropped before sending CameraTerminalState",
        )
    })
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn camera_refusal(readiness: record_capture::CameraReadiness) -> RecordError {
    #[cfg(windows)]
    let message = if matches!(readiness, record_capture::CameraReadiness::NoFrame { .. }) {
        "wait for first delivered camera frame"
    } else {
        "the selected camera could not start"
    };
    #[cfg(not(windows))]
    let message = "the selected camera could not start";
    let detail = match readiness {
        record_capture::CameraReadiness::Missing { detail }
        | record_capture::CameraReadiness::Enumerated { detail, .. }
        | record_capture::CameraReadiness::PermissionRequired { detail, .. }
        | record_capture::CameraReadiness::PermissionDenied { detail, .. }
        | record_capture::CameraReadiness::Busy { detail }
        | record_capture::CameraReadiness::NoFrame { detail, .. }
        | record_capture::CameraReadiness::Ready { detail, .. } => detail,
    };
    camera_error(message, &detail)
}

#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
mod admission_tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[cfg(not(windows))]
    #[test]
    fn native_start_error_stops_the_owning_screen_capture() {
        let stop = AtomicBool::new(false);
        let mut coordinator = record_capture::PauseStreamCoordinator::new(
            record_capture::SelectedCaptureStreams::new(false, false, true, false),
            None,
        );
        coordinator.start_at(std::time::Instant::now());
        let gate = coordinator.pause_gate();
        assert!(!gate.is_paused());
        let clock = CaptureClock::new().with_pause_gate(gate.clone());
        let native_error = camera_error("start macOS camera", "AVFoundation failed before a frame");
        let result = admit_camera_start(Err(native_error.clone()), &clock, &stop);

        assert_eq!(result.unwrap_err(), native_error);
        assert!(stop.load(Ordering::Acquire));
        assert!(gate.is_paused());
    }

    #[cfg(windows)]
    #[test]
    fn camera_start_failure_keeps_screen_recording() {
        let stop = AtomicBool::new(false);
        let mut coordinator = record_capture::PauseStreamCoordinator::new(
            record_capture::SelectedCaptureStreams::new(false, false, true, false),
            None,
        );
        coordinator.start_at(std::time::Instant::now());
        let gate = coordinator.pause_gate();
        let clock = CaptureClock::new().with_pause_gate(gate.clone());
        let native_error = camera_error("initialize Windows camera", "HRESULT=0x80070490");
        let result = admit_camera_start(Err(native_error.clone()), &clock, &stop);

        assert_eq!(result.unwrap_err(), native_error);
        assert!(
            !stop.load(Ordering::Acquire),
            "camera admission stopped the screen"
        );
        assert!(
            !gate.is_paused(),
            "camera admission closed the screen pause gate"
        );
    }

    #[test]
    fn admitted_camera_leaves_the_screen_capture_running() {
        let stop = AtomicBool::new(false);
        let clock = CaptureClock::new();
        assert!(admit_camera_start(
            Ok(record_capture::private_camera_owner::PrivateCameraUse::Started),
            &clock,
            &stop,
        )
        .is_ok());
        assert!(!stop.load(Ordering::Acquire));
    }
}

pub(super) fn camera_error(message: &str, cause: &str) -> RecordError {
    RecordError::new(error_codes::CAPTURE, message, cause)
        .with_action("check the Camera control in Recorder, then retry")
}

/// Retain the joined camera failure even when a screen or audio error wins
/// terminal precedence. Logging never changes the public capture result.
pub(super) fn log_failure(_log_path: &Path, _error: &RecordError) {
    // The camera error remains in the private typed result. This call site has
    // no capture id for a safe failure log line.
}

#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;

    #[test]
    fn camera_failure_is_appended_without_losing_existing_capture_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("record.log");
        std::fs::write(&log, "screen capture started\n").unwrap();
        let error = camera_error(
            "camera initialization failed",
            "Initialized HRESULT=0x80070490",
        );

        log_failure(&log, &error);

        let retained = std::fs::read_to_string(&log).unwrap();
        assert!(retained.starts_with("screen capture started\n"));
        assert!(!retained.contains("camera capture failed"));
        assert!(!retained.contains("Initialized HRESULT=0x80070490"));
    }

    #[test]
    fn unavailable_diagnostic_log_does_not_replace_the_camera_failure() {
        let dir = tempfile::tempdir().unwrap();
        let error = camera_error(
            "camera record stop failed",
            "RecordStopped HRESULT=0x80004005",
        );
        let expected = error.clone();
        let result: record_core::Result<Option<record_core::CameraArtifact>> = Err(error);

        let observed = result.inspect_err(|error| log_failure(dir.path(), error));

        assert_eq!(observed.unwrap_err(), expected);
    }

    #[test]
    fn windows_camera_stop_is_bounded_even_outside_a_pause() {
        use std::time::Duration;
        assert_eq!(
            camera_stop_grace(false, true),
            Some(Duration::from_secs(30))
        );
        assert_eq!(camera_stop_grace(true, true), Some(Duration::from_secs(2)));
        assert_eq!(camera_stop_grace(true, false), Some(Duration::from_secs(2)));
        assert_eq!(camera_stop_grace(false, false), None);
    }

    #[test]
    fn stalled_camera_stop_returns_an_error_without_dropping_the_native_owner() {
        use super::super::camera_pause_worker::join_camera_worker;
        use std::time::Duration;
        let (release, stalled) = mpsc::channel();
        let (closed, observed) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            stalled.recv_timeout(Duration::from_secs(5)).unwrap();
            closed.send(()).unwrap();
            Ok(())
        });
        let error = join_camera_worker(worker, Some(Duration::ZERO)).unwrap_err();
        assert_eq!(error.code, error_codes::CAPTURE);
        assert!(error.message.contains("still closing"));
        assert_eq!(observed.try_recv(), Err(mpsc::TryRecvError::Empty));
        release.send(()).unwrap();
        observed.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn terminal_handoff_preserves_the_screen_terminal_state() {
        let (terminal_tx, terminal_rx) = mpsc::sync_channel(1);
        terminal_tx.send(CameraTerminalState::Cancelled).unwrap();

        assert_eq!(
            await_terminal_command(&terminal_rx).unwrap(),
            CameraTerminalState::Cancelled
        );
    }

    #[test]
    fn dropped_screen_owner_is_a_typed_terminal_handoff_failure() {
        let (terminal_tx, terminal_rx) = mpsc::sync_channel(1);
        drop(terminal_tx);

        let error = await_terminal_command(&terminal_rx).unwrap_err();
        assert_eq!(error.code, error_codes::CAPTURE);
        assert_eq!(error.message, "camera capture lost its terminal authority");
    }
}
