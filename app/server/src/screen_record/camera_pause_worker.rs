//! Drive camera boundaries on the native owner's existing thread.

pub(super) mod end_at_cut;
use end_at_cut::{finish_disabled_camera_at_cut, ready_to_finish_disabled_camera};

use super::camera_capture_outcome::CameraCaptureOutcome;
use super::camera_capture_sidecar::camera_error;
use super::camera_pause::CameraPauseWorker;
use record_capture::private_camera_owner::{PrivateCameraOwner, PrivateCameraUse};
use record_capture::{
    CaptureClock, RecordingStream, ResumeDeviceChange, StreamAcknowledgement, StreamBoundaryKind,
};
#[cfg(not(windows))]
use record_core::CameraArtifact;
use record_core::{CameraTerminalState, RecordError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) fn run(
    owner: &mut PrivateCameraOwner,
    terminal: &Receiver<CameraTerminalState>,
    commands: CameraPauseWorker,
    clock: &CaptureClock,
    signals: (&AtomicBool, &AtomicBool),
    viability: &CameraResumeViability,
    #[cfg(windows)] windows: (
        super::camera_capture_sidecar::windows_watch::WindowsCameraWatch,
        Option<CameraCaptureOutcome>,
    ),
) -> record_core::Result<CameraCaptureOutcome> {
    let (stop, in_boundary) = signals;
    // A retired owner may have no salvageable movie, but its loss still needs
    // an explicit Stop notice after the screen source finishes.
    #[cfg(windows)]
    let (mut watch, mut ended) = windows;
    #[cfg(not(windows))]
    let mut ended: Option<CameraCaptureOutcome> = None;
    let mut failed_end: Option<RecordError> = None;
    let mut pending_end: Option<u64> = None;
    let mut pending_change: Option<u64> = None;
    loop {
        match terminal.try_recv() {
            Ok(state) => {
                viability.retire();
                return match ended {
                    Some(outcome) => Ok(outcome),
                    #[cfg(windows)]
                    None => watch.finish(owner, state),
                    #[cfg(not(windows))]
                    None => owner.stop_runs(state).map(CameraCaptureOutcome::ordinary),
                };
            }
            Err(TryRecvError::Disconnected) => {
                viability.retire();
                if ended.is_none() {
                    owner.stop_runs(CameraTerminalState::Cancelled)?;
                }
                return Err(camera_error(
                    "camera capture lost its terminal authority",
                    "the screen recording owner dropped before sending CameraTerminalState",
                ));
            }
            Err(TryRecvError::Empty) => {}
        }
        #[cfg(windows)]
        if !stop.load(Ordering::Acquire) {
            if ended.is_none() {
                if let Some(failure) = owner.capture_failure(Instant::now()) {
                    viability.retire();
                    in_boundary.store(true, Ordering::SeqCst);
                    if !stop.load(Ordering::SeqCst) {
                        if let Some(generation) = pending_end.take().or(pending_change.take()) {
                            let _ = clock.report_resume_activation_failure(
                                generation,
                                Instant::now(),
                                "The camera could not continue.".into(),
                            );
                        }
                        ended = Some(watch.stream_failed(owner, clock, stop, failure)?);
                    }
                    in_boundary.store(false, Ordering::SeqCst);
                }
            }
            watch.retire_if_ready();
        }
        if let Some(generation) = pending_end {
            let gate = clock.pause_gate().expect("camera pause worker owns a gate");
            match gate.resume_activation_status() {
                Some(activation)
                    if activation.generation == generation && activation.failure.is_some() =>
                {
                    pending_end = None;
                }
                Some(activation)
                    if ready_to_finish_disabled_camera(
                        &activation,
                        generation,
                        gate.is_paused(),
                        gate.has_screen_resume_frame(generation),
                    ) =>
                {
                    // CameraVideo keeps the shared gate closed after the first
                    // new screen frame. Its original writer therefore seals at
                    // the earlier Pause cut without admitting a post-cut frame.
                    in_boundary.store(true, Ordering::SeqCst);
                    if stop.load(Ordering::SeqCst) {
                        in_boundary.store(false, Ordering::SeqCst);
                        continue;
                    }
                    viability.retire();
                    let outcome = match finish_disabled_camera_at_cut(owner) {
                        Ok(outcome) => outcome,
                        Err(error) => {
                            // A failed native seal cannot acknowledge the
                            // recovery Pause. Keep the screen take available
                            // for explicit Stop and retain this camera error.
                            let _ = clock.report_resume_activation_failure(
                                generation,
                                Instant::now(),
                                "The camera could not turn off at the cut.".into(),
                            );
                            failed_end = Some(error.clone());
                            ended = Some(CameraCaptureOutcome::stopped_early_with_diagnostic(
                                Vec::new(),
                                error,
                            ));
                            pending_end = None;
                            in_boundary.store(false, Ordering::SeqCst);
                            continue;
                        }
                    };
                    ended = Some(outcome);
                    pending_end = None;
                    // A concurrent Stop or native failure can revoke this
                    // generation. Keep the sealed camera prefix and let that
                    // existing refusal or Stop win without another action.
                    let _ = clock.report_resume_activation_ready(generation);
                    in_boundary.store(false, Ordering::SeqCst);
                }
                Some(activation) if activation.generation != generation || activation.terminal => {
                    pending_end = None;
                }
                _ => {}
            }
        }
        if let Some(generation) = pending_change {
            let gate = clock.pause_gate().expect("camera pause worker owns a gate");
            match gate.resume_activation_status() {
                Some(activation)
                    if activation.generation == generation && activation.failure.is_some() =>
                {
                    pending_change = None;
                }
                Some(activation)
                    if ready_to_finish_disabled_camera(
                        &activation,
                        generation,
                        gate.is_paused(),
                        gate.has_screen_resume_frame(generation),
                    ) =>
                {
                    pending_change = None;
                    let _ = clock.report_resume_activation_ready(generation);
                }
                Some(activation) if activation.generation != generation || activation.terminal => {
                    pending_change = None;
                }
                _ => {}
            }
        }
        if !stop.load(Ordering::SeqCst) {
            if let Some((boundary, at)) = commands.try_receive() {
                // Pair with finish's Stop store before it decides whether a
                // potentially blocked boundary needs a bounded join. No native
                // operation can begin after that Stop without being observed.
                in_boundary.store(true, Ordering::SeqCst);
                if stop.load(Ordering::SeqCst) {
                    in_boundary.store(false, Ordering::SeqCst);
                    continue;
                }
                let selection = (boundary.kind == StreamBoundaryKind::Resume)
                    .then(|| clock.resume_selection(boundary.generation))
                    .flatten();
                let changed_device = selection.as_ref().is_some_and(|selection| {
                    matches!(&selection.camera, ResumeDeviceChange::Replace(device)
                        if owner.active_device_id() != Ok(device.as_str()))
                });
                let camera_end = selection
                    .as_ref()
                    .is_some_and(|selection| matches!(&selection.camera, ResumeDeviceChange::End));
                let reply = if failed_end.is_some() {
                    if boundary.kind == StreamBoundaryKind::Pause {
                        // The native writer did not prove a sealed Pause.
                        // Stop remains independent of this pending reply.
                        in_boundary.store(false, Ordering::SeqCst);
                        continue;
                    }
                    commands.refuse_resume(
                        boundary.generation,
                        "The camera could not save its paused recording.".into(),
                    )
                } else if ended.is_some() {
                    #[cfg(windows)]
                    let refused = watch.failed() && (changed_device || camera_end);
                    #[cfg(not(windows))]
                    let refused = false;
                    if refused {
                        commands.refuse_resume(
                            boundary.generation,
                            "The camera is unavailable. Resume with screen and sound.".into(),
                        )
                    } else {
                        sealed_reply(boundary.kind, boundary.generation)
                    }
                } else if changed_device {
                    let device = match &selection.as_ref().expect("changed camera selection").camera
                    {
                        ResumeDeviceChange::Replace(device) => device,
                        _ => unreachable!(),
                    };
                    let activation = clock
                        .pause_gate()
                        .and_then(|gate| gate.resume_activation_status());
                    let bound = activation.as_ref().is_some_and(|active| {
                        active.generation == boundary.generation
                            && active.failure.is_none()
                            && active
                                .awaiting_streams
                                .contains(&RecordingStream::CameraVideo)
                    });
                    if !bound {
                        commands.refuse_resume(boundary.generation, "The camera choice could not bind to this Resume. The recording is still paused.".into())
                    } else {
                        match owner.switch_camera_at_cut(device, clock, stop) {
                            Ok(PrivateCameraUse::Started) => match owner.request_pause_boundary(&boundary, Instant::now()) {
                                Ok(reply) if matches!(reply, StreamAcknowledgement::ResumeReady { .. }) => {
                                    viability.admitted();
                                    pending_change = Some(boundary.generation);
                                    reply
                                }
                                Ok(_) => commands.refuse_resume(boundary.generation, "The new camera could not prepare its writer. The recording is still paused.".into()),
                                Err(_) => commands.refuse_resume(boundary.generation, "The new camera could not prepare its writer. The recording is still paused.".into()),
                            },
                            Ok(PrivateCameraUse::Refused(readiness)) => {
                                if owner.active_device_id().is_err() { viability.retire(); }
                                commands.refuse_resume(boundary.generation, camera_readiness_detail(readiness))
                            }
                            Ok(PrivateCameraUse::Unavailable) => {
                                if owner.active_device_id().is_err() { viability.retire(); }
                                commands.refuse_resume(boundary.generation, "The selected camera has no native owner in this build.".into())
                            }
                            Err(_) => {
                                if owner.active_device_id().is_err() { viability.retire(); }
                                commands.refuse_resume(boundary.generation, "The selected camera could not restart.".into())
                            }
                        }
                    }
                } else if camera_end {
                    let activation = clock
                        .pause_gate()
                        .and_then(|gate| gate.resume_activation_status());
                    let ready_to_end = activation.as_ref().is_some_and(|active| {
                        active.generation == boundary.generation
                            && active.failure.is_none()
                            && active
                                .awaiting_streams
                                .contains(&RecordingStream::CameraVideo)
                    });
                    if !ready_to_end {
                        commands.refuse_resume(
                            boundary.generation,
                            "The camera off choice could not bind to this Resume. The recording is still paused.".into(),
                        )
                    } else if owner.prepare_end_at_cut().is_err() {
                        commands.refuse_resume(
                            boundary.generation,
                            "The camera could not prepare to turn off at the cut.".into(),
                        )
                    } else {
                        pending_end = Some(boundary.generation);
                        sealed_reply(StreamBoundaryKind::Resume, boundary.generation)
                    }
                } else {
                    match owner.request_pause_boundary(&boundary, at) {
                        Ok(StreamAcknowledgement::ResumeRefused {
                            stream: RecordingStream::CameraVideo,
                            generation,
                        }) if generation == boundary.generation => {
                            commands.refuse_resume(
                                boundary.generation,
                                "The selected camera's native writer refused to resume. The take is still paused.".into(),
                            )
                        }
                        Ok(reply) => reply,
                        #[cfg(windows)]
                        Err(_) => {
                            let failure = owner.capture_failure(Instant::now()).unwrap_or(
                                record_capture::private_camera_owner::CameraFailure::Stream { hresult: None },
                            );
                            viability.retire();
                            ended = Some(watch.stream_failed(owner, clock, stop, failure)?);
                            sealed_reply(boundary.kind, boundary.generation)
                        }
                        #[cfg(target_os = "linux")]
                        Err(_)
                            if boundary.kind == StreamBoundaryKind::Resume
                                && selection.as_ref().is_some_and(|selection| {
                                    matches!(selection.screen, record_capture::ResumeScreenSelection::End)
                                }) =>
                        {
                            commands.refuse_resume(
                                boundary.generation,
                                "The camera did not have a frame ready. The recording is still paused. Stop to save what was recorded.".into(),
                            )
                        }
                        #[cfg(not(windows))]
                        Err(_) if boundary.kind == StreamBoundaryKind::Resume => {
                            ended =
                                Some(retire_after_resume_error(clock, stop, viability, || {
                                    owner.stop_runs(CameraTerminalState::DeviceLost)
                                })?);
                            sealed_reply(StreamBoundaryKind::Resume, boundary.generation)
                        }
                        #[cfg(not(windows))]
                        Err(_) => {
                            let error = camera_error(
                                "Camera recording could not pause.",
                                "The camera writer could not save its paused segment.",
                            );
                            return Err(close_after_failure(owner, clock, stop, viability, error));
                        }
                    }
                };
                if let Err(detail) = commands.send_reply(reply) {
                    let error = camera_error(
                        "camera pause acknowledgement could not be delivered",
                        &detail,
                    );
                    if ended.is_none() {
                        return Err(close_after_failure(owner, clock, stop, viability, error));
                    }
                    viability.retire();
                    stop_take(clock, stop);
                    return Err(error);
                }
                // Errors/unwinds retain this flag through owner destruction,
                // so even failed native cleanup remains a bounded Stop wait.
                in_boundary.store(false, Ordering::SeqCst);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn camera_readiness_detail(readiness: record_capture::CameraReadiness) -> String {
    use record_capture::CameraReadiness;
    match readiness {
        CameraReadiness::Missing { detail }
        | CameraReadiness::Enumerated { detail, .. }
        | CameraReadiness::PermissionRequired { detail, .. }
        | CameraReadiness::PermissionDenied { detail, .. }
        | CameraReadiness::Busy { detail }
        | CameraReadiness::NoFrame { detail, .. }
        | CameraReadiness::Ready { detail, .. } => detail,
    }
}

fn close_after_failure(
    owner: &mut PrivateCameraOwner,
    clock: &CaptureClock,
    stop: &AtomicBool,
    viability: &CameraResumeViability,
    mut error: RecordError,
) -> RecordError {
    viability.retire();
    stop_take(clock, stop);
    if owner.stop_runs(CameraTerminalState::Cancelled).is_err() {
        error
            .cause
            .push_str(" The camera writer also could not close.");
    }
    error
}

/// A live, admitted native owner can offer camera continuation. The worker
/// owns the only authority to set it; Drop also covers panic and early return.
pub(super) struct CameraResumeViability(Arc<AtomicBool>);

impl CameraResumeViability {
    pub(super) fn new(flag: Arc<AtomicBool>) -> Self {
        Self(flag)
    }

    pub(super) fn admitted(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub(super) fn retire(&self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Drop for CameraResumeViability {
    fn drop(&mut self) {
        self.retire();
    }
}

/// Keep the camera Stop handshake's sequentially consistent observation while
/// sealing the shared gate before exposing a take-wide stop signal.
pub(super) fn stop_take(clock: &CaptureClock, stop: &AtomicBool) {
    clock.stop_capture_at(stop, Instant::now());
    stop.store(true, Ordering::SeqCst);
}

/// Report the camera Resume failure only after the writer is retired.
/// A failed native Stop remains fatal to the whole take and has no ready ack.
#[cfg(not(windows))]
pub(super) fn retire_after_resume_error(
    clock: &CaptureClock,
    stop: &AtomicBool,
    viability: &CameraResumeViability,
    retire: impl FnOnce() -> record_core::Result<Vec<CameraArtifact>>,
) -> record_core::Result<CameraCaptureOutcome> {
    let mut error = camera_error(
        "Camera recording could not resume.",
        "The camera writer could not restart.",
    );
    viability.retire();
    match retire() {
        Ok(runs) => Ok(CameraCaptureOutcome::stopped_early_with_diagnostic(
            runs, error,
        )),
        Err(_) => {
            stop_take(clock, stop);
            error
                .cause
                .push_str(" The camera writer also could not close.");
            Err(error)
        }
    }
}

fn sealed_reply(kind: StreamBoundaryKind, generation: u64) -> StreamAcknowledgement {
    match kind {
        StreamBoundaryKind::Pause => StreamAcknowledgement::PauseSealed {
            stream: RecordingStream::CameraVideo,
            generation,
        },
        StreamBoundaryKind::Resume => StreamAcknowledgement::ResumeReady {
            stream: RecordingStream::CameraVideo,
            generation,
        },
    }
}

/// A blocked pause/resume call cannot add an unbounded wait to physical Stop.
/// On timeout the detached thread retains native ownership and cleanup; no
/// completed project may be published on the strength of this refusal.
pub(super) fn join_boundary_worker<T>(
    worker: std::thread::JoinHandle<record_core::Result<T>>,
    bounded: bool,
) -> record_core::Result<T> {
    if bounded {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !worker.is_finished() {
            if Instant::now() >= deadline {
                return Err(camera_error("the camera is still closing", "a camera pause or resume did not return within the two-second Stop grace; its worker retains the camera files until it closes"));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    worker.join().map_err(|_| {
        camera_error(
            "camera capture worker terminated unexpectedly",
            "the camera owner panicked before terminal hand-off",
        )
    })?
}
