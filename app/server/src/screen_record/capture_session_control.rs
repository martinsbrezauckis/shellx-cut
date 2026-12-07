//! Private lifecycle ownership for one in-process screen capture.
//!
//! The coordinator owns preparation, backend start, pause boundaries and
//! terminal Stop. Selected native streams acknowledge through its registry;
//! scene and timer facts use this same take lifecycle.

mod marker;
pub(crate) use marker::{append_studio_marker, drain_studio_changes};

use super::audio_meters::{AudioMetersStatus, CaptureAudioMeters};
use record_capture::{
    CaptureClock, CaptureControllerPlacement, CaptureReadiness, CaptureReadinessStatus,
    CaptureSourceLifecycle, CaptureSourceLifecycleStatus, PauseStreamCoordinator,
    PrivateSceneCoordinator, PrivateSceneCoordinatorError, PrivateSceneProjection,
    RecordingSceneEngine, RecordingSceneProjection, RecordingSceneTimerAction,
    SelectedCaptureStreams, SessionPhase,
};
use record_core::scene_projection::SceneFixtureDescriptor;
use record_core::{AcceptedStartSnapshot, PresetRevision, SceneEventKind, SceneId};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[cfg(windows)]
mod camera_failure;
mod late_sound;
mod pause;
mod pause_registration;
mod pause_status;
pub(super) use pause_status::PauseCommand;
mod paused_settings_integration;
pub(super) use paused_settings_integration::{ResumeAdmission, ResumeCandidate};
mod resume_activation;

/// Read-only internal lifecycle facts for server tests and future wiring.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // The status seam is deliberately private until server wiring consumes it.
pub(crate) struct CaptureSessionStatus {
    pub(crate) phase: SessionPhase,
    pub(crate) selected_streams: SelectedCaptureStreams,
    pub(crate) stop_requested: bool,
}

#[derive(Debug)]
struct CaptureSessionState {
    stop: Arc<AtomicBool>,
    pause_gate: OnceLock<record_capture::PauseGate>,
    pause_closer: OnceLock<record_capture::PauseGateCloser>,
    pause_ready: AtomicBool,
    #[cfg(target_os = "linux")]
    paused_portal_picker: AtomicBool,
    pause_request: Mutex<()>,
    pause_command: Mutex<Option<record_capture::StreamBoundaryKind>>,
    resume_candidate: Mutex<Option<(u64, Arc<record_capture::NativeResumeSelection>, bool)>>,
    active_preview: record_capture::active_capture_preview::ActiveCapturePreview,
    readiness: CaptureReadiness,
    controller_placement: CaptureControllerPlacement,
    source_lifecycle: CaptureSourceLifecycle,
    audio_meters: CaptureAudioMeters,
    camera_notice: OnceLock<&'static str>,
    late_sound: Mutex<late_sound::LateSoundState>,
    late_sound_terminal_at: OnceLock<Instant>,
    capture_finished: AtomicBool,
    native_launch: Mutex<NativeLaunch>,
    timeline: Mutex<CaptureSceneTimeline>,
    terminal_scene_error: Mutex<Option<PrivateSceneCoordinatorError>>,
    #[cfg(test)]
    scene_append_hook: Mutex<Option<SceneAppendTestHook>>,
    #[cfg(test)]
    terminal_stop_hook: Mutex<Option<TerminalStopTestHook>>,
    #[cfg(test)]
    resume_wait_for_test: std::sync::OnceLock<Duration>,
}

/// One owner lock for logical timestamp issuance and its corresponding private
/// scene receipt append. A later caller can never reserve a timestamp, release
/// the logical clock, and then overtake an earlier receipt write.
#[derive(Debug)]
struct CaptureSceneTimeline {
    coordinator: PauseStreamCoordinator,
    pause: pause::PauseControlRegistry,
    paused_settings: Option<super::paused_settings::PausedSettings>,
    #[cfg(target_os = "linux")]
    paused_portal: Option<paused_settings_integration::PausedPortal>,
    scenes: Option<PrivateSceneCoordinator>,
    recording_scenes: Option<RecordingSceneEngine>,
    recording_scenes_camera_admitted: bool,
    backend_clock: Option<CaptureClock>,
    started_at: Option<Instant>,
    terminal_stop_at: Option<Instant>,
    scene_started: bool,
    completed_scene: Option<PrivateSceneProjection>,
    completed_recording_scene: Option<RecordingSceneProjection>,
}

#[cfg(test)]
#[derive(Clone, Debug)]
struct SceneAppendTestHook {
    pending: Arc<AtomicBool>,
    entered: Arc<std::sync::Barrier>,
    release: Arc<std::sync::Barrier>,
}

#[cfg(test)]
#[derive(Clone, Debug)]
struct TerminalStopTestHook {
    pending: Arc<AtomicBool>,
    entered: Arc<std::sync::Barrier>,
    release: Arc<std::sync::Barrier>,
}

/// The one-way handoff from the ordinary server worker to a native backend.
///
/// `screen_record.stop` and the worker can race while a queued capture is still
/// preparing.  The lock makes that ordering explicit: a Stop that gets this
/// boundary first prevents the worker from opening a portal/WGC/SCK session or
/// starting its input/audio sidecars.  Once the worker has claimed the handoff,
/// Stop still owns the shared atomic signal used by every existing backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NativeLaunch {
    Pending,
    Claimed,
    Stopped,
}

/// One accepted screen-record request and its private physical stop signal.
///
/// The state begins in `Preparing`. Only the shared backend clock may advance it
/// to `Recording`; every terminal path transitions it to `Stopped` before waking
/// native workers through `stop`.
#[derive(Debug, Clone)]
pub(crate) struct CaptureSessionControl {
    state: Arc<CaptureSessionState>,
}

/// Keeps a worker-owned control terminal if its capture path unwinds early.
pub(crate) struct CaptureSessionTerminalGuard(CaptureSessionControl);

impl Drop for CaptureSessionTerminalGuard {
    fn drop(&mut self) {
        let _ = self.0.terminalize();
    }
}

impl CaptureSessionControl {
    pub(super) fn camera_notice(&self) -> Option<&'static str> {
        self.state.camera_notice.get().copied()
    }

    pub(crate) fn new(
        duration_ms: Option<u64>,
        audio: bool,
        system_audio: bool,
        passive_input_capture_active: bool,
    ) -> Self {
        // Cursor, click, and scroll observation make `InputEvents` a selected
        // stream independently of the key-content permission carried only by
        // `CaptureConfig::capture_keys`. This control must never use key
        // permission to erase passive input from its immutable registration.
        let streams =
            SelectedCaptureStreams::new(audio, system_audio, false, passive_input_capture_active);
        let coordinator =
            PauseStreamCoordinator::new(streams, duration_ms.map(Duration::from_millis));
        let readiness = CaptureReadiness::default();
        let active_preview =
            record_capture::active_capture_preview::ActiveCapturePreview::default();
        #[cfg(not(any(windows, target_os = "macos")))]
        active_preview.refuse_backend_unavailable();
        Self {
            state: Arc::new(CaptureSessionState {
                stop: Arc::new(AtomicBool::new(false)),
                pause_gate: OnceLock::new(),
                pause_closer: OnceLock::new(),
                pause_ready: AtomicBool::new(false),
                #[cfg(target_os = "linux")]
                paused_portal_picker: AtomicBool::new(false),
                pause_request: Mutex::new(()),
                pause_command: Mutex::new(None),
                resume_candidate: Mutex::new(None),
                active_preview,
                source_lifecycle: CaptureSourceLifecycle::with_readiness(readiness.clone()),
                readiness,
                controller_placement: CaptureControllerPlacement::new(),
                audio_meters: CaptureAudioMeters::new(audio, system_audio),
                camera_notice: OnceLock::new(),
                late_sound: Mutex::new(late_sound::LateSoundState::default()),
                late_sound_terminal_at: OnceLock::new(),
                capture_finished: AtomicBool::new(false),
                native_launch: Mutex::new(NativeLaunch::Pending),
                timeline: Mutex::new(CaptureSceneTimeline {
                    coordinator,
                    pause: pause::PauseControlRegistry::default(),
                    paused_settings: None,
                    #[cfg(target_os = "linux")]
                    paused_portal: None,
                    scenes: None,
                    recording_scenes: None,
                    recording_scenes_camera_admitted: false,
                    backend_clock: None,
                    started_at: None,
                    terminal_stop_at: None,
                    scene_started: false,
                    completed_scene: None,
                    completed_recording_scene: None,
                }),
                terminal_scene_error: Mutex::new(None),
                #[cfg(test)]
                scene_append_hook: Mutex::new(None),
                #[cfg(test)]
                terminal_stop_hook: Mutex::new(None),
                #[cfg(test)]
                resume_wait_for_test: std::sync::OnceLock::new(),
            }),
        }
    }

    /// Private sidecars may prove that a registry lookup still names the same
    /// physical screen reservation before borrowing its Stop signal.
    #[allow(
        dead_code,
        reason = "the only consumer is the Windows-private camera owner"
    )]
    pub(crate) fn same_reservation(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.state, &other.state)
    }

    /// Bind the normal live-capture path to a durable Screen-only scene receipt.
    ///
    /// This accepts no camera layout, no pause command, and no public selection
    /// input. The exact capture directory already exists when this runs.
    #[allow(clippy::too_many_arguments)]
    #[cfg(unix)]
    pub(crate) fn new_live(
        duration_ms: Option<u64>,
        audio: bool,
        system_audio: bool,
        passive_input_capture_active: bool,
        project_dir: &Path,
        capture_id: &str,
    ) -> Result<Self, PrivateSceneCoordinatorError> {
        let root = record_recovery::CaptureRoot::for_project(project_dir).map_err(|error| {
            PrivateSceneCoordinatorError::from_detail(format!(
                "could not admit private scene capture root: {error}"
            ))
        })?;
        let scenes = PrivateSceneCoordinator::create_default_screen_only(&root, capture_id)?;
        Ok(Self::with_scenes(
            duration_ms,
            audio,
            system_audio,
            passive_input_capture_active,
            scenes,
        ))
    }

    /// Bind the normal live-capture owner to a public named scene snapshot.
    /// The engine itself owns the durable header and only accepts timestamps
    /// derived from the shared backend CaptureClock below.
    pub(crate) fn new_recording_scenes_live(
        duration_ms: Option<u64>,
        audio: bool,
        system_audio: bool,
        passive_input_capture_active: bool,
        project_dir: &Path,
        capture_id: &str,
        snapshot: AcceptedStartSnapshot,
        camera_admitted: bool,
    ) -> Result<Self, PrivateSceneCoordinatorError> {
        let root = record_recovery::CaptureRoot::for_project(project_dir).map_err(|error| {
            PrivateSceneCoordinatorError::from_detail(format!(
                "could not admit recording-scenes capture root: {error}"
            ))
        })?;
        let scenes = RecordingSceneEngine::create(&root, capture_id, snapshot)
            .map_err(recording_scene_error)?;
        Ok(Self::with_recording_scenes(
            duration_ms,
            audio,
            system_audio,
            passive_input_capture_active,
            scenes,
            camera_admitted,
        ))
    }

    /// Start one observer for the capture clock that native backend setup owns.
    ///
    /// The observer only reacts to an actual clock origin. A stop while setup is
    /// pending wakes it through the same signal and leaves the control terminal.
    pub(crate) fn observe_backend_start(&self, clock: CaptureClock) -> std::io::Result<()> {
        self.bind_backend_clock(clock.clone())?;
        let control = self.clone();
        std::thread::Builder::new()
            .name("cut-capture-clock-observer".into())
            .spawn(move || {
                let stop = control.stop_signal();
                if let Some(started_at) = clock.wait_started(stop.as_ref()) {
                    control.backend_started_at(started_at);
                }
            })
            .map(|_| ())
    }

    /// Terminalize the lifecycle at a fixed Stop boundary before durable scene
    /// finalization delays physical backend shutdown.
    ///
    /// `PauseStreamCoordinator::stop_at` is idempotent and terminal. Recovering
    /// a poisoned lock preserves its actual coordinator value so neither a failed
    /// observer nor a prior panic can prevent a later stop from taking effect.
    pub(crate) fn terminalize(&self) -> Result<(), PrivateSceneCoordinatorError> {
        // Stop and all server-owned terminal paths are expected closure. A
        // backend callback that arrives after this boundary cannot be mistaken
        // for selected-source disappearance.
        self.state.source_lifecycle.expect_terminal_close();
        self.terminalize_at(Instant::now(), None)
    }

    /// Close the physical capture and seal any public Recording Scenes replay
    /// against the backend's authoritative EventTrack duration. A prior user
    /// Stop may already have closed the lifecycle; that Stop deliberately
    /// defers the public terminal event until this exact media duration exists.
    pub(crate) fn terminalize_after_capture(
        &self,
        media_duration_ms: u64,
    ) -> Result<(), PrivateSceneCoordinatorError> {
        self.state.source_lifecycle.expect_terminal_close();
        self.terminalize_after_capture_at(Instant::now(), media_duration_ms)
    }

    fn terminalize_after_capture_at(
        &self,
        at: Instant,
        media_duration_ms: u64,
    ) -> Result<(), PrivateSceneCoordinatorError> {
        // Prevent a concurrent user Stop from latching a late wall-clock sound
        // cutoff while this caller closes capture and waits for the timeline.
        self.state.capture_finished.store(true, Ordering::Release);
        // Snapshot any earlier pause/stop close edge before closing the gate
        // below, because `close_terminal_and_stop_at(..., at)` records `at` as
        // `closed_at` when the gate was still open.
        let prior_gate_closed_at = self
            .state
            .pause_gate
            .get()
            .and_then(|gate| gate.closed_at());
        // Close physical capture and stop late-sound devices immediately so
        // stalled journal storage never delays native device release.
        self.close_physical_capture(at, false);
        #[cfg(test)]
        self.pause_terminal_after_stop();
        let terminal_scene = {
            let mut timeline = self.timeline();
            let gate_closed_at = prior_gate_closed_at.or_else(|| {
                self.state
                    .pause_closer
                    .get()
                    .is_none()
                    .then(|| timeline.coordinator.pause_gate().closed_at())
                    .flatten()
            });
            let logical_elapsed_ms = timeline.coordinator.status_at(at).logical_elapsed_ms;
            let active_run_start = timeline
                .coordinator
                .pause_gate()
                .last_recording_started_at();
            // A user Stop has already fixed this instant (first writer wins). A
            // take that ended by itself is observed only after the backend wrote
            // its files; the late microphone and system sound must end where the
            // media did, or the microphone file is padded with silence for the
            // whole finalization time.
            self.stop_late_sound(not_before_active_run(
                natural_end_instant(at, gate_closed_at, logical_elapsed_ms, media_duration_ms),
                active_run_start,
            ));
            self.finalize_timeline_at(&mut timeline, at, Some(media_duration_ms))
        };
        if let Err(error) = terminal_scene {
            self.remember_terminal_scene_error(error);
        }
        self.terminal_scene_result()
    }

    fn close_physical_capture(&self, at: Instant, stop_late_sound_at_boundary: bool) {
        // Readiness is an admission fact, not a historical artifact claim. Close
        // it before exposing the physical Stop signal so a callback racing Stop
        // cannot make a terminal capture ready again.
        self.state.active_preview.terminate();
        self.state.readiness.mark_terminal();
        self.state.audio_meters.mark_terminal();
        if stop_late_sound_at_boundary {
            self.stop_late_sound(at);
        } else {
            self.stop_late_sound_devices();
        }
        // Linearize the native handoff first. A worker that has
        // not yet handed off to its native backend must observe `Stopped` and
        // publish the ordinary terminal failure instead of starting devices
        // after the user asked to stop.
        *self.native_launch() = NativeLaunch::Stopped;
        // This is the physical stop boundary. Do not retain an active capture
        // while private journal fsync runs below. A clock already open before
        // `at` is copied under the lifecycle lock and remains eligible for its
        // terminal projection; a later origin is rejected instead.
        if let Some(closer) = self.state.pause_closer.get() {
            closer.close_terminal_and_stop_at(&self.state.stop, at);
        } else {
            // No gate was attached (for example a rehearsal). Stop also makes
            // enable_pause refuse any later attachment to this reservation.
            self.state.stop.store(true, Ordering::Release);
        }
    }

    fn terminalize_at(
        &self,
        at: Instant,
        recording_scene_media_duration_ms: Option<u64>,
    ) -> Result<(), PrivateSceneCoordinatorError> {
        let stop_sound_at_boundary = recording_scene_media_duration_ms.is_none()
            && !self.state.capture_finished.load(Ordering::Acquire);
        self.close_physical_capture(at, stop_sound_at_boundary);
        #[cfg(test)]
        self.pause_terminal_after_stop();
        let terminal_scene = {
            let mut timeline = self.timeline();
            self.finalize_timeline_at(&mut timeline, at, recording_scene_media_duration_ms)
        };
        if let Err(error) = terminal_scene {
            self.remember_terminal_scene_error(error);
        }
        self.terminal_scene_result()
    }

    fn finalize_timeline_at(
        &self,
        timeline: &mut CaptureSceneTimeline,
        at: Instant,
        recording_scene_media_duration_ms: Option<u64>,
    ) -> Result<(), PrivateSceneCoordinatorError> {
        // A backend can validly open its clock and return before the
        // detached observer is scheduled. Consume that already-open owner
        // clock while this lifecycle lock is held, before Stop wakes the
        // observer, so TimerStart/TimerEnd and the one projection remain a
        // single terminal transaction.
        let observed_clock_start = timeline
            .backend_clock
            .as_ref()
            .and_then(CaptureClock::started_at);
        if timeline
            .started_at
            .is_some_and(|started_at| started_at > at)
            || observed_clock_start.is_some_and(|started_at| started_at > at)
        {
            // Keep the ordinary lifecycle terminal even though this origin
            // is ineligible for private-scene admission. In particular, do
            // not derive a clamped zero-length TimerEnd from a source that
            // opened after the caller's Stop boundary.
            let _ = timeline.coordinator.stop_at(at);
            return Err(PrivateSceneCoordinatorError::from_detail(
                "backend capture clock opened after the terminal Stop boundary".into(),
            ));
        }
        if let Some(started_at) = observed_clock_start {
            self.admit_backend_start(timeline, started_at)?;
        }
        let private_logical_media_time_ms = timeline.coordinator.status_at(at).logical_elapsed_ms;
        // Retain the first physical Stop fact across later artifact
        // finalization. A fast Pause close can precede its generation.
        let first_stop_at = *timeline.terminal_stop_at.get_or_insert(at);
        let stopped_now = timeline.coordinator.stop_at(at).changed();
        if !timeline.scene_started {
            Ok(())
        } else if let Some(scenes) = timeline.scenes.as_mut() {
            if !stopped_now {
                Ok(())
            } else {
                let projection = scenes
                    .finish_at(private_logical_media_time_ms)
                    .and_then(|_| scenes.completed_projection_at(private_logical_media_time_ms));
                if let Ok(projection) = projection.as_ref() {
                    timeline.completed_scene = Some(projection.clone());
                }
                projection.map(|_| ())
            }
        } else if timeline.recording_scenes.is_some() {
            if timeline.completed_recording_scene.is_some() {
                return Ok(());
            }
            let Some(logical_media_time_ms) = recording_scene_media_duration_ms else {
                // `screen_record.stop` owns the physical stop boundary,
                // but only the backend can report the final EventTrack
                // duration. Do not journal a later wall-clock TimerEnd
                // that cannot be embedded in the resulting EditPlan.
                return Ok(());
            };
            let observed_duration_ms = if timeline
                .coordinator
                .status_at(at)
                .latest_generation
                .is_some()
                || timeline
                    .coordinator
                    .pause_gate()
                    .closed_at()
                    .is_some_and(|closed_at| closed_at < first_stop_at)
            {
                private_logical_media_time_ms
            } else {
                // Preserve ordinary no-pause encoder shutdown tolerance.
                capture_clock_ms(timeline, at)?
            };
            if logical_media_time_ms > observed_duration_ms {
                Err(PrivateSceneCoordinatorError::from_detail(format!(
                    "the backend media duration exceeds the shared recorded-time stop boundary ({logical_media_time_ms} ms versus {observed_duration_ms} ms)",
                )))
            } else if let Some(scenes) = timeline.recording_scenes.as_mut() {
                let projection = scenes
                    .finish_at(logical_media_time_ms)
                    .and_then(|_| scenes.completed_projection_at(logical_media_time_ms))
                    .map_err(recording_scene_error);
                if let Ok(projection) = projection.as_ref() {
                    timeline.completed_recording_scene = Some(projection.clone());
                }
                projection.map(|_| ())
            } else {
                Ok(())
            }
        } else {
            Ok(())
        }
    }

    #[cfg(test)]
    pub(crate) fn terminalize_at_for_test(
        &self,
        at: Instant,
    ) -> Result<(), PrivateSceneCoordinatorError> {
        self.terminalize_at(at, None)
    }

    #[cfg(test)]
    pub(crate) fn terminalize_after_capture_at_for_test(
        &self,
        at: Instant,
        media_duration_ms: u64,
    ) -> Result<(), PrivateSceneCoordinatorError> {
        self.terminalize_after_capture_at(at, media_duration_ms)
    }

    /// Claim the one native launch handoff for the normal capture worker.
    ///
    /// This is intentionally private: it is not Pause/Resume control.  It
    /// only ensures an already-terminal ordinary session cannot begin native
    /// screen, input, microphone, or system-audio work after Stop won the
    /// queueing race.
    pub(crate) fn claim_native_launch(&self) -> bool {
        let mut launch = self.native_launch();
        if *launch != NativeLaunch::Pending || self.state.stop.load(Ordering::Acquire) {
            return false;
        }
        *launch = NativeLaunch::Claimed;
        true
    }

    /// Ensure unexpected worker unwinding cannot release a nonterminal session.
    pub(crate) fn terminal_guard(&self) -> CaptureSessionTerminalGuard {
        CaptureSessionTerminalGuard(self.clone())
    }

    pub(crate) fn stop_signal(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.state.stop)
    }

    pub(crate) fn active_preview(
        &self,
    ) -> record_capture::active_capture_preview::ActiveCapturePreview {
        self.state.active_preview.clone()
    }

    /// Clone the private proof passed to the active native backend. It has no
    /// independent public writer: only a delivered screen frame may transition
    /// it to ready, and this owner terminalizes it with the Stop boundary.
    pub(crate) fn readiness(&self) -> CaptureReadiness {
        self.state.readiness.clone()
    }

    /// A capture backend receives only this observed-placement handle. It
    /// carries no native controller window or selected-source identity.
    pub(crate) fn controller_placement(&self) -> CaptureControllerPlacement {
        self.state.controller_placement.clone()
    }

    /// A native backend receives only this bounded source-lifecycle handle.
    /// It contains no selected identifier, window handle, or process identity.
    pub(crate) fn source_lifecycle(&self) -> CaptureSourceLifecycle {
        self.state.source_lifecycle.clone()
    }

    pub(crate) fn input_hook_startup(&self) -> record_capture::InputHookStartup {
        self.state.readiness.input_hook_startup()
    }

    pub(crate) fn readiness_status(&self) -> CaptureReadinessStatus {
        self.state.readiness.status()
    }

    pub(crate) fn source_lifecycle_status(&self) -> CaptureSourceLifecycleStatus {
        self.state.source_lifecycle.status()
    }

    pub(crate) fn microphone_meter(&self) -> Option<Arc<record_capture::RollingAudioLevel>> {
        self.state.audio_meters.microphone_meter()
    }

    pub(crate) fn system_audio_meter(&self) -> Option<Arc<record_capture::RollingAudioLevel>> {
        self.state.audio_meters.system_audio_meter()
    }

    pub(crate) fn audio_meters_status(&self, pause_in_progress: bool) -> AudioMetersStatus {
        let mut status = self.state.audio_meters.status();
        // Check the native gate after sampling. Pause can close it before the
        // coordinator publishes the new phase in the status reply.
        if pause_in_progress
            || self
                .state
                .pause_gate
                .get()
                .is_some_and(|gate| gate.closed_at().is_some() && !gate.is_terminal())
        {
            status.mask_paused();
        }
        status
    }

    /// Whether Stop has already become terminal after native launch was
    /// claimed. The ordinary worker checks this again before entering the
    /// backend, narrowing the handoff to the existing atomic-stop contract.
    pub(crate) fn stop_requested(&self) -> bool {
        self.state.stop.load(Ordering::Acquire)
    }

    #[allow(dead_code)] // Read-only internal status for tests and later server wiring.
    pub(crate) fn status(&self) -> CaptureSessionStatus {
        let timeline = self.timeline();
        CaptureSessionStatus {
            phase: timeline.coordinator.phase(),
            selected_streams: timeline.coordinator.selected_streams().clone(),
            stop_requested: self.state.stop.load(Ordering::Acquire),
        }
    }

    pub(crate) fn backend_started_at(&self, started_at: Instant) {
        let scene_start = {
            let mut timeline = self.timeline();
            if self.state.stop.load(Ordering::Acquire) || timeline.coordinator.phase().is_terminal()
            {
                return;
            }
            self.admit_backend_start(&mut timeline, started_at)
        };
        if let Err(error) = scene_start {
            // The live Screen-only receipt is part of this owner. If it cannot
            // durably record its initial logical event, no native backend may
            // continue under a misleading scene state.
            self.remember_terminal_scene_error(error);
            let _ = self.terminalize();
        }
    }

    /// Private future native-owner transaction: issue a logical timestamp and
    /// append its scene event while holding the same coordinator lock. This makes
    /// wall-time pause gaps and reverse concurrent receipt order unrepresentable.
    #[allow(dead_code)]
    pub(crate) fn append_scene_event_at(
        &self,
        kind: SceneEventKind,
        at: Instant,
    ) -> Result<Option<SceneFixtureDescriptor>, PrivateSceneCoordinatorError> {
        let mut timeline = self.timeline();
        if self.state.stop.load(Ordering::Acquire) || timeline.coordinator.phase().is_terminal() {
            return Ok(None);
        }
        if timeline.coordinator.phase() == SessionPhase::Preparing {
            return Ok(None);
        }
        let logical_media_time_ms = scene_timestamp_ms(&timeline, at, "scene")?;
        let Some(scenes) = timeline.scenes.as_mut() else {
            return Ok(None);
        };
        #[cfg(test)]
        self.pause_scene_append_after_timestamp();
        scenes.append_at(logical_media_time_ms, kind).map(Some)
    }

    /// Activate a public named layout at the coordinator's recorded time.
    /// No caller-provided timestamp is accepted, so a late server request
    /// cannot invent wall-time or reorder a durable media timeline.
    pub(crate) fn activate_recording_scene(
        &self,
        scene_id: SceneId,
        preset_revision: PresetRevision,
    ) -> Result<(u64, SceneFixtureDescriptor), PrivateSceneCoordinatorError> {
        let mut timeline = self.timeline();
        if self.state.stop.load(Ordering::Acquire) || timeline.coordinator.phase().is_terminal() {
            return Err(PrivateSceneCoordinatorError::from_detail(
                "recording scene capture is no longer active".into(),
            ));
        }
        if !timeline.scene_started {
            return Err(PrivateSceneCoordinatorError::from_detail(
                "recording scene capture has not reached its CaptureClock start boundary".into(),
            ));
        }
        let logical_media_time_ms = scene_timestamp_ms(&timeline, Instant::now(), "scene")?;
        let camera_admitted = timeline.recording_scenes_camera_admitted;
        let scenes = timeline.recording_scenes.as_mut().ok_or_else(|| {
            PrivateSceneCoordinatorError::from_detail(
                "this capture has no admitted public Recording Scenes engine".into(),
            )
        })?;
        if scenes
            .activation_requires_camera(&scene_id, preset_revision)
            .map_err(recording_scene_error)?
            && !camera_admitted
        {
            return Err(PrivateSceneCoordinatorError::from_detail(
                "Presenter PiP requires a currently admitted live camera before its scene event can be saved"
                    .into(),
            ));
        }
        let projection = scenes
            .activate_at(logical_media_time_ms, scene_id, preset_revision)
            .map_err(recording_scene_error)?;
        Ok((logical_media_time_ms, projection))
    }

    /// Apply a public timer action at the recorded-time boundary while holding
    /// the same capture-owner lock as scene activation.
    pub(crate) fn recording_scene_timer_action(
        &self,
        action: RecordingSceneTimerAction,
    ) -> Result<(u64, SceneFixtureDescriptor), PrivateSceneCoordinatorError> {
        let mut timeline = self.timeline();
        if self.state.stop.load(Ordering::Acquire) || timeline.coordinator.phase().is_terminal() {
            return Err(PrivateSceneCoordinatorError::from_detail(
                "recording scene capture is no longer active".into(),
            ));
        }
        if !timeline.scene_started {
            return Err(PrivateSceneCoordinatorError::from_detail(
                "recording scene capture has not reached its CaptureClock start boundary".into(),
            ));
        }
        let logical_media_time_ms = scene_timestamp_ms(&timeline, Instant::now(), "timer")?;
        let scenes = timeline.recording_scenes.as_mut().ok_or_else(|| {
            PrivateSceneCoordinatorError::from_detail(
                "this capture has no admitted public Recording Scenes engine".into(),
            )
        })?;
        let projection = scenes
            .timer_action_at(logical_media_time_ms, action)
            .map_err(recording_scene_error)?;
        Ok((logical_media_time_ms, projection))
    }

    /// Return the one terminal private scene projection after the ordinary
    /// capture owner has stopped. A missing value means this platform did not
    /// admit this private receipt or no backend start reached a scene timer.
    pub(crate) fn completed_scene_projection(
        &self,
    ) -> Result<Option<PrivateSceneProjection>, PrivateSceneCoordinatorError> {
        self.terminal_scene_result()?;
        let timeline = self.timeline();
        if timeline.scenes.is_some()
            && timeline.coordinator.phase().is_terminal()
            && timeline.completed_scene.is_none()
        {
            return Err(PrivateSceneCoordinatorError::from_detail(
                "a supported Screen-only capture reached terminalization without a durable scene projection"
                    .into(),
            ));
        }
        Ok(timeline.completed_scene.clone())
    }

    /// Return the terminal public scene replay for the projection owner.  It
    /// is a complete immutable snapshot/events value, never a journal path.
    pub(crate) fn completed_recording_scene_projection(
        &self,
    ) -> Result<Option<RecordingSceneProjection>, PrivateSceneCoordinatorError> {
        self.terminal_scene_result()?;
        let timeline = self.timeline();
        if timeline.recording_scenes.is_some()
            && timeline.coordinator.phase().is_terminal()
            && timeline.completed_recording_scene.is_none()
        {
            return Err(PrivateSceneCoordinatorError::from_detail(
                "a public Recording Scenes capture reached terminalization without a durable projection"
                    .into(),
            ));
        }
        Ok(timeline.completed_recording_scene.clone())
    }

    fn terminal_scene_result(&self) -> Result<(), PrivateSceneCoordinatorError> {
        self.state
            .terminal_scene_error
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .map_or(Ok(()), Err)
    }

    fn remember_terminal_scene_error(&self, error: PrivateSceneCoordinatorError) {
        let mut stored = self
            .state
            .terminal_scene_error
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if stored.is_none() {
            *stored = Some(error);
        }
    }

    /// Bind exactly one backend-owned clock before the capture worker can run.
    /// The same clock remains available to terminalization even if its observer
    /// has not received a scheduling slice yet.
    fn bind_backend_clock(&self, clock: CaptureClock) -> std::io::Result<()> {
        let mut timeline = self.timeline();
        if timeline.backend_clock.is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "screen capture clock observer is already bound",
            ));
        }
        timeline.backend_clock = Some(clock);
        Ok(())
    }

    /// Start the reducer and its journal while the lifecycle owner lock is
    /// held. This must be used by both the observer and terminalization so a
    /// short capture cannot leave an admitted Screen-only owner without its
    /// initial durable timer event.
    fn admit_backend_start(
        &self,
        timeline: &mut CaptureSceneTimeline,
        started_at: Instant,
    ) -> Result<(), PrivateSceneCoordinatorError> {
        if !timeline.coordinator.start_at(started_at).changed() {
            return Ok(());
        }
        timeline.started_at = Some(started_at);
        let Some(scenes) = timeline.scenes.as_mut() else {
            if timeline.recording_scenes.is_none() {
                return Ok(());
            }
            // The observed backend origin is media zero even when Stop sealed
            // the gate before this delayed observer could start the journal.
            let logical_media_time_ms = 0;
            let scenes = timeline
                .recording_scenes
                .as_mut()
                .expect("checked public scene engine is present");
            scenes
                .start_at(logical_media_time_ms)
                .map_err(recording_scene_error)?;
            timeline.scene_started = true;
            return Ok(());
        };
        #[cfg(test)]
        self.pause_scene_append_after_timestamp();
        scenes.append_at(0, SceneEventKind::TimerStart)?;
        timeline.scene_started = true;
        Ok(())
    }

    fn timeline(&self) -> std::sync::MutexGuard<'_, CaptureSceneTimeline> {
        self.state
            .timeline
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(test)]
    fn bind_backend_clock_for_test(&self, clock: CaptureClock) {
        self.bind_backend_clock(clock).unwrap();
    }

    #[cfg(unix)]
    fn with_scenes(
        duration_ms: Option<u64>,
        audio: bool,
        system_audio: bool,
        passive_input_capture_active: bool,
        scenes: PrivateSceneCoordinator,
    ) -> Self {
        let control = Self::new(
            duration_ms,
            audio,
            system_audio,
            passive_input_capture_active,
        );
        control.timeline().scenes = Some(scenes);
        control
    }

    fn with_recording_scenes(
        duration_ms: Option<u64>,
        audio: bool,
        system_audio: bool,
        passive_input_capture_active: bool,
        scenes: RecordingSceneEngine,
        camera_admitted: bool,
    ) -> Self {
        let control = Self::new(
            duration_ms,
            audio,
            system_audio,
            passive_input_capture_active,
        );
        {
            let mut timeline = control.timeline();
            timeline.recording_scenes = Some(scenes);
            timeline.recording_scenes_camera_admitted = camera_admitted;
        }
        control
    }

    #[cfg(all(test, unix))]
    fn install_scene_append_hook(
        &self,
        entered: Arc<std::sync::Barrier>,
        release: Arc<std::sync::Barrier>,
    ) {
        *self
            .state
            .scene_append_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(SceneAppendTestHook {
            pending: Arc::new(AtomicBool::new(true)),
            entered,
            release,
        });
    }

    #[cfg(test)]
    fn pause_scene_append_after_timestamp(&self) {
        let hook = self
            .state
            .scene_append_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(hook) = hook {
            if hook.pending.swap(false, Ordering::AcqRel) {
                hook.entered.wait();
                hook.release.wait();
            }
        }
    }

    #[cfg(all(test, unix))]
    fn install_terminal_stop_hook(
        &self,
        entered: Arc<std::sync::Barrier>,
        release: Arc<std::sync::Barrier>,
    ) {
        *self
            .state
            .terminal_stop_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(TerminalStopTestHook {
            pending: Arc::new(AtomicBool::new(true)),
            entered,
            release,
        });
    }

    #[cfg(test)]
    fn pause_terminal_after_stop(&self) {
        let hook = self
            .state
            .terminal_stop_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(hook) = hook {
            if hook.pending.swap(false, Ordering::AcqRel) {
                hook.entered.wait();
                hook.release.wait();
            }
        }
    }

    fn native_launch(&self) -> std::sync::MutexGuard<'_, NativeLaunch> {
        self.state
            .native_launch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Issue a timestamp and refuse paused changes while the owner lock is held.
/// Reading status would produce a frozen number even when no event may be saved.
fn scene_timestamp_ms(
    timeline: &CaptureSceneTimeline,
    at: Instant,
    control: &str,
) -> Result<u64, PrivateSceneCoordinatorError> {
    // P2 can close the shared gate at the press before acquiring this timeline
    // lock. Honor that edge even while coordinator transition work is queued.
    if timeline.coordinator.pause_gate().is_paused() {
        return Err(PrivateSceneCoordinatorError::from_detail(format!(
            "Resume to change the {control}."
        )));
    }
    let elapsed = timeline.coordinator.timestamp_at(at).ok_or_else(|| {
        let detail = match timeline.coordinator.phase() {
            SessionPhase::Pausing | SessionPhase::Paused | SessionPhase::Resuming => {
                format!("Resume to change the {control}.")
            }
            _ => "the recording clock is not running".into(),
        };
        PrivateSceneCoordinatorError::from_detail(detail)
    })?;
    u64::try_from(elapsed.as_millis()).map_err(|_| {
        PrivateSceneCoordinatorError::from_detail(
            "the shared recording timestamp exceeds recording scene limits".into(),
        )
    })
}

fn capture_clock_ms(
    timeline: &CaptureSceneTimeline,
    at: Instant,
) -> Result<u64, PrivateSceneCoordinatorError> {
    let elapsed = timeline
        .backend_clock
        .as_ref()
        .and_then(|clock| clock.elapsed_at(at))
        .ok_or_else(|| {
            PrivateSceneCoordinatorError::from_detail(
                "the shared CaptureClock has not started at this scene boundary".into(),
            )
        })?;
    u64::try_from(elapsed.as_millis()).map_err(|_| {
        PrivateSceneCoordinatorError::from_detail(
            "the shared CaptureClock timestamp exceeds recording scene limits".into(),
        )
    })
}

fn recording_scene_error(
    error: record_capture::RecordingSceneEngineError,
) -> PrivateSceneCoordinatorError {
    PrivateSceneCoordinatorError::from_recording_scene_error(error)
}

/// The wall-clock instant a take's media ended when the take ended by itself.
///
/// A natural deadline is only observed after the backend has finished writing
/// its files, which can take several seconds. `at` is that late observation.
/// The native backend also closes the pause gate only when its capture
/// function returns, which on Linux is 0.2-0.3 s after the picture was cut at
/// the set length. So the close edge (`gate_closed_at`), when there is one,
/// replaces `at` as the observation, and what is left over is measured by the
/// pause-aware logical clock: it counted active time up to that observation,
/// so its surplus over the backend's own media duration is how late the
/// observation is. Time spent paused is in neither figure.
/// A media duration at or beyond the logical clock (encoder tolerance, or a
/// clock that never started) leaves the observation alone.
fn natural_end_instant(
    at: Instant,
    gate_closed_at: Option<Instant>,
    logical_elapsed_ms: u64,
    media_duration_ms: u64,
) -> Instant {
    let observed = gate_closed_at
        .filter(|closed_at| *closed_at <= at)
        .unwrap_or(at);
    let late = Duration::from_millis(logical_elapsed_ms.saturating_sub(media_duration_ms));
    observed.checked_sub(late).unwrap_or(observed)
}

/// A take resumed within `late` of its end must not lose picture-time sound:
/// the end never moves before the start of the active run it ended in.
fn not_before_active_run(end: Instant, active_run_start: Option<Instant>) -> Instant {
    active_run_start.map_or(end, |start| end.max(start))
}

#[cfg(test)]
mod tests {
    use super::CaptureSessionControl;
    #[cfg(unix)]
    use record_capture::PrivateSceneCoordinator;
    use record_capture::{CaptureClock, RecordingStream, SessionPhase};
    #[cfg(unix)]
    use record_core::scene_projection::{
        EditableSceneTimeline, SceneFixtureDescriptor, SceneTimerFixture,
    };
    #[cfg(unix)]
    use record_core::{EditPlan, SceneComposition, SceneEventKind, SceneId, TimerPhase};
    #[cfg(unix)]
    use std::fs;
    #[cfg(unix)]
    use std::sync::{mpsc, Arc, Barrier};
    use std::time::{Duration, Instant};

    fn wait_for_phase(control: &CaptureSessionControl, expected: SessionPhase) {
        let deadline = Instant::now() + Duration::from_secs(1);
        while control.status().phase != expected {
            assert!(
                Instant::now() < deadline,
                "lifecycle did not reach {expected:?}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[tokio::test]
    async fn paused_capture_status_hides_audio_levels_and_sample_age() {
        use super::super::{capture_registry, start_handler};
        use record_capture::{BoundaryRequestResult, StreamAcknowledgement};
        use serde_json::json;

        let _lock = capture_registry::capture_test_lock().lock().await;
        let capture_id = "cap_paused_audio_meter";
        let control = CaptureSessionControl::new(None, true, true, false);
        control.enable_pause(false).unwrap();
        let _reservation =
            capture_registry::reserve_test_capture(capture_id.to_owned(), control.clone());
        let at = Instant::now();
        control.backend_started_at(at);
        control.microphone_meter().unwrap().observe_i16(&[i16::MIN]);
        if let Some(level) = control.system_audio_meter() {
            level.observe_i16(&[i16::MIN]);
        }

        let read_status = || async {
            start_handler::readiness_status_handler(json!({"capture_id": capture_id}))
                .await
                .unwrap()
                .result
                .unwrap()
        };
        let active = read_status().await;
        assert_eq!(active["audio_meters"]["microphone"]["peak_dbfs"], 0.0);
        assert!(active["audio_meters"]["microphone"]["sample_age_ms"].is_number());

        {
            let mut timeline = control.timeline();
            let BoundaryRequestResult::Issued(boundary) = timeline.coordinator.request_pause_at(at)
            else {
                panic!("expected a Pause boundary");
            };
            for &stream in boundary.streams() {
                timeline.coordinator.acknowledge_at(
                    StreamAcknowledgement::PauseSealed {
                        stream,
                        generation: boundary.generation,
                    },
                    at,
                );
            }
        }

        let paused = read_status().await;
        assert_eq!(paused["pause"]["state"], "paused");
        for source in ["microphone", "system_audio"] {
            let meter = &paused["audio_meters"][source];
            assert_eq!(
                (&meter["peak_dbfs"], &meter["sample_age_ms"]),
                (&json!(null), &json!(null)),
                "{source} levels and sample age must be hidden during Pause"
            );
            assert!(meter["rms_dbfs"].is_null());
            assert!(meter["decayed_peak_dbfs"].is_null());
            assert_eq!(meter["clipping"], false);
            assert_eq!(meter["stale"], true);
        }
    }

    #[test]
    fn capture_session_control_waits_for_the_shared_backend_clock() {
        let control = CaptureSessionControl::new(Some(1_000), true, true, true);
        let clock = CaptureClock::new();
        control.observe_backend_start(clock.clone()).unwrap();

        let preparing = control.status();
        assert_eq!(preparing.phase, SessionPhase::Preparing);
        assert_eq!(
            preparing.selected_streams.streams(),
            &[
                RecordingStream::ScreenVideo,
                RecordingStream::MicrophoneAudio,
                RecordingStream::SystemAudio,
                RecordingStream::InputEvents,
            ]
        );

        clock.start();
        wait_for_phase(&control, SessionPhase::Recording);
    }

    #[test]
    fn capture_session_control_selects_the_explicit_passive_input_stream() {
        let control = CaptureSessionControl::new(None, false, false, true);

        assert_eq!(
            control.status().selected_streams.streams(),
            &[RecordingStream::ScreenVideo, RecordingStream::InputEvents]
        );
    }

    #[test]
    fn capture_session_control_does_not_claim_input_when_passive_capture_is_disabled() {
        let control = CaptureSessionControl::new(None, false, false, false);

        assert_eq!(
            control.status().selected_streams.streams(),
            &[RecordingStream::ScreenVideo]
        );
    }

    #[test]
    fn capture_session_control_stop_is_terminal_and_idempotent_before_late_start() {
        let control = CaptureSessionControl::new(None, false, false, false);
        let clock = CaptureClock::new();
        control.observe_backend_start(clock.clone()).unwrap();

        control.terminalize().unwrap();
        control.terminalize().unwrap();
        clock.start();
        std::thread::sleep(Duration::from_millis(30));

        let status = control.status();
        assert_eq!(status.phase, SessionPhase::Stopped);
        assert!(status.stop_requested);
        assert_eq!(
            status.selected_streams.streams(),
            &[RecordingStream::ScreenVideo]
        );
    }

    #[test]
    fn capture_session_control_stop_wins_before_native_launch_is_claimed() {
        let control = CaptureSessionControl::new(None, true, true, true);

        control.terminalize().unwrap();

        assert!(control.stop_requested());
        assert!(
            !control.claim_native_launch(),
            "a terminal session must never open the normal native capture path"
        );
        let status = control.status();
        assert_eq!(status.phase, SessionPhase::Stopped);
        assert_eq!(
            status.selected_streams.streams(),
            &[
                RecordingStream::ScreenVideo,
                RecordingStream::MicrophoneAudio,
                RecordingStream::SystemAudio,
                RecordingStream::InputEvents,
            ]
        );
    }

    #[test]
    fn capture_session_control_stop_after_native_launch_keeps_stop_dominant() {
        let control = CaptureSessionControl::new(None, false, false, false);

        assert!(control.claim_native_launch());
        control.terminalize().unwrap();

        assert!(control.stop_requested());
        assert_eq!(control.status().phase, SessionPhase::Stopped);
        assert!(
            !control.claim_native_launch(),
            "a terminal session cannot be re-opened by a later worker handoff"
        );
    }

    #[test]
    fn capture_session_control_terminalizes_after_recording_for_every_completion_path() {
        let control = CaptureSessionControl::new(None, false, false, false);
        let clock = CaptureClock::new();
        control.observe_backend_start(clock.clone()).unwrap();
        clock.start();
        wait_for_phase(&control, SessionPhase::Recording);

        // The worker invokes this same terminal operation after either a normal
        // backend return or a backend error, before finalization continues.
        control.terminalize().unwrap();
        assert_eq!(control.status().phase, SessionPhase::Stopped);
        assert!(control.status().stop_requested);
    }

    #[test]
    fn capture_session_control_stop_survives_a_poisoned_lifecycle_lock() {
        let control = CaptureSessionControl::new(None, false, false, false);
        let state = control.state.clone();
        let _ = std::panic::catch_unwind(move || {
            let _timeline = state.timeline.lock().unwrap();
            panic!("deliberately poison the lifecycle mutex");
        });

        control.terminalize().unwrap();
        let status = control.status();
        assert_eq!(status.phase, SessionPhase::Stopped);
        assert!(status.stop_requested);
    }

    #[cfg(unix)]
    #[test]
    fn live_control_binds_the_private_screen_scene_receipt_to_backend_time() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project.cutproj");
        fs::create_dir(&project).unwrap();
        let root = record_recovery::CaptureRoot::for_project(&project).unwrap();
        root.create_capture_dir("scene-live-control").unwrap();
        let control = CaptureSessionControl::new_live(
            None,
            false,
            false,
            false,
            &project,
            "scene-live-control",
        )
        .unwrap();
        let origin = Instant::now();

        control.backend_started_at(origin);
        assert_eq!(control.status().phase, SessionPhase::Recording);
        control.terminalize_at_for_test(origin).unwrap();
        assert_eq!(control.status().phase, SessionPhase::Stopped);
        drop(control);

        let reopened = PrivateSceneCoordinator::reopen(&root, "scene-live-control").unwrap();
        assert_eq!(
            reopened.project_at(0).unwrap(),
            SceneFixtureDescriptor {
                active_scene_id: SceneId::parse("screen-only").unwrap(),
                composition: SceneComposition::ScreenOnly,
                timer: SceneTimerFixture::Elapsed {
                    phase: TimerPhase::Ended,
                    elapsed_ms: 0,
                },
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn public_presenter_activation_refuses_before_journal_append_without_camera_admission() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project.cutproj");
        fs::create_dir(&project).unwrap();
        let root = record_recovery::CaptureRoot::for_project(&project).unwrap();
        root.create_capture_dir("scene-presenter-refusal").unwrap();
        let config: record_capture::RecordingSceneConfig = serde_json::from_value(
            serde_json::json!({
                "catalog_revision": 1,
                "initial_scene_id": "screen",
                "presets": [{
                    "id": "screen", "name": "Screen", "preset_revision": 1,
                    "layout": {"kind": "screen"}
                }, {
                    "id": "presenter", "name": "Presenter", "preset_revision": 2,
                    "layout": {"kind":"presenter_pip","corner":"top_right","size_percent":25,"shape":"circle"}
                }],
                "timer": {"kind": "elapsed"}
            }),
        )
        .unwrap();
        let control = CaptureSessionControl::new_recording_scenes_live(
            None,
            false,
            false,
            false,
            &project,
            "scene-presenter-refusal",
            config.accepted_snapshot().unwrap(),
            false,
        )
        .unwrap();
        let clock = CaptureClock::new();
        let origin = clock.start();
        control.bind_backend_clock_for_test(clock);
        control.backend_started_at(origin);

        let error = control
            .activate_recording_scene(
                SceneId::parse("presenter").unwrap(),
                record_core::PresetRevision::new(2).unwrap(),
            )
            .unwrap_err();
        assert!(error.to_string().contains("camera"));
        control
            .terminalize_after_capture_at_for_test(origin, 0)
            .unwrap();
        let projection = control
            .completed_recording_scene_projection()
            .unwrap()
            .unwrap();
        assert_eq!(
            projection.events().len(),
            2,
            "only start and end are durable"
        );
    }

    #[test]
    fn stop_reports_a_scene_duration_failure_with_safe_recovery_guidance() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path();
        let capture_id = "cap-scene-duration-failure";
        record_recovery::CaptureRoot::for_project(project)
            .unwrap()
            .create_capture_dir(capture_id)
            .unwrap();
        let control = CaptureSessionControl::new_recording_scenes_live(
            None,
            false,
            false,
            false,
            project,
            capture_id,
            record_capture::RecordingSceneConfig::default_screen()
                .accepted_snapshot()
                .unwrap(),
            false,
        )
        .unwrap();
        let clock = CaptureClock::new();
        let origin = clock.start();
        control.bind_backend_clock_for_test(clock);
        control.backend_started_at(origin);
        control.terminalize_at(origin, None).unwrap();

        let error = control
            .terminalize_at(origin + Duration::from_millis(10), Some(11))
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("exceeds the shared recorded-time stop boundary"));
        let error = super::super::scene_terminal_error(error);
        super::super::capture_terminal::publish_failure(project, capture_id, &error).unwrap();
        let stored = super::super::capture_terminal::read_failure(project, capture_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            stored.suggested_action.as_deref(),
            Some("Check Recover recordings for saved parts. Keep the recording folder if recovery is unavailable.")
        );
        let reply = super::super::record_err(stored);
        assert_eq!(reply.message, "The recording could not be finished.");
        assert_eq!(reply.code, record_core::error_codes::CAPTURE);
        assert_eq!(reply.cause, reply.message);
        assert_eq!(
            reply.suggested_action.as_deref(),
            Some("Check Recover recordings for saved parts. Keep the recording folder if recovery is unavailable.")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_take_that_ends_by_itself_stops_late_sound_at_its_media_end_not_after_file_finalization() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project.cutproj");
        fs::create_dir(&project).unwrap();
        let root = record_recovery::CaptureRoot::for_project(&project).unwrap();
        root.create_capture_dir("late-sound-natural-end").unwrap();
        let control = CaptureSessionControl::new_recording_scenes_live(
            None,
            false,
            false,
            false,
            &project,
            "late-sound-natural-end",
            record_capture::RecordingSceneConfig::default_screen()
                .accepted_snapshot()
                .unwrap(),
            false,
        )
        .unwrap();
        let clock = CaptureClock::new();
        let origin = clock.start();
        control.bind_backend_clock_for_test(clock);
        control.backend_started_at(origin);

        // The backend reached its 5 s deadline, then spent 4 s finishing its
        // files: the capture call returns 9 s after the first frame. The
        // microphone must end where the media ended, not where the files did.
        control
            .terminalize_after_capture_at_for_test(origin + Duration::from_millis(9_000), 5_000)
            .unwrap();
        assert_eq!(
            control.state.late_sound_terminal_at.get(),
            Some(&(origin + Duration::from_millis(5_000))),
        );
    }

    #[test]
    fn the_media_end_instant_ignores_time_spent_paused_and_never_moves_later() {
        use crate::screen_record::capture_session_control::natural_end_instant;
        let at = Instant::now();
        // 1 s recorded, 2 s paused, 3 s recorded = 4 s of media; finalization
        // adds 3 s of wall time that the logical clock also counted.
        let wall_since_origin_at_return = Duration::from_millis(9_000);
        let logical_at_return = 7_000;
        let end = natural_end_instant(at, None, logical_at_return, 4_000);
        assert_eq!(at - end, Duration::from_millis(3_000));
        assert!(wall_since_origin_at_return > Duration::from_millis(6_000));
        // Media longer than the logical clock (encoder tolerance): unchanged.
        assert_eq!(natural_end_instant(at, None, 4_000, 4_040), at);
        assert_eq!(natural_end_instant(at, None, 0, 5_000), at);
        // A gate close edge before `at` is the answer; one after it is not.
        let closed = at - Duration::from_millis(4_000);
        assert_eq!(natural_end_instant(at, Some(closed), 5_000, 5_000), closed);
        assert_eq!(
            natural_end_instant(at, Some(at + Duration::from_millis(1)), 5_000, 5_000),
            at
        );
    }

    /// Linux Wayland, measured on a real desktop: the backend closes the gate
    /// when its capture function returns, 0.2-0.3 s after the picture was cut
    /// at the set length. The logical clock frozen at that close therefore
    /// reads 6 263 ms for a 6 000 ms picture; the sound has to end at the
    /// picture's end, not at the close.
    #[test]
    fn a_gate_closed_after_the_set_length_still_ends_sound_at_the_media_end() {
        use crate::screen_record::capture_session_control::natural_end_instant;
        let at = Instant::now();
        let closed = at - Duration::from_millis(3_100);
        assert_eq!(
            natural_end_instant(at, Some(closed), 6_263, 6_000),
            closed - Duration::from_millis(263)
        );
        // Open-ended Stop: the logical clock and the media agree, no change.
        assert_eq!(natural_end_instant(at, Some(closed), 7_637, 7_637), closed);
    }

    #[test]
    fn a_take_resumed_just_before_its_end_keeps_the_sound_of_its_last_run() {
        use crate::screen_record::capture_session_control::not_before_active_run;
        let run_start = Instant::now();
        let early = run_start - Duration::from_millis(90);
        let later = run_start + Duration::from_millis(400);
        assert_eq!(not_before_active_run(early, Some(run_start)), run_start);
        assert_eq!(not_before_active_run(later, Some(run_start)), later);
        assert_eq!(not_before_active_run(early, None), early);
    }

    #[cfg(unix)]
    #[test]
    fn a_deadline_that_closed_the_gate_stops_late_sound_at_that_close_not_at_file_finalization() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project.cutproj");
        fs::create_dir(&project).unwrap();
        let root = record_recovery::CaptureRoot::for_project(&project).unwrap();
        root.create_capture_dir("late-sound-gate-close").unwrap();
        let control = CaptureSessionControl::new_recording_scenes_live(
            None,
            false,
            false,
            false,
            &project,
            "late-sound-gate-close",
            record_capture::RecordingSceneConfig::default_screen()
                .accepted_snapshot()
                .unwrap(),
            false,
        )
        .unwrap();
        control.enable_pause(false).unwrap();
        let clock = CaptureClock::new().with_pause_gate(control.pause_gate());
        let origin = clock.start();
        control.bind_backend_clock_for_test(clock.clone());
        control.backend_started_at(origin);

        // What the native backend does when its own deadline arrives: it seals
        // the gate at that instant (this also freezes the logical clock). The
        // capture call then returns 4 s later, after the files are written.
        let deadline = origin + Duration::from_millis(5_000);
        let stop = std::sync::atomic::AtomicBool::new(false);
        clock.stop_capture_at(&stop, deadline);

        control
            .terminalize_after_capture_at_for_test(origin + Duration::from_millis(9_000), 5_000)
            .unwrap();
        assert_eq!(control.state.late_sound_terminal_at.get(), Some(&deadline),);
    }

    #[cfg(unix)]
    #[test]
    fn public_scene_terminal_waits_for_the_backend_media_duration() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project.cutproj");
        fs::create_dir(&project).unwrap();
        let root = record_recovery::CaptureRoot::for_project(&project).unwrap();
        root.create_capture_dir("scene-media-duration").unwrap();
        let control = CaptureSessionControl::new_recording_scenes_live(
            None,
            false,
            false,
            false,
            &project,
            "scene-media-duration",
            record_capture::RecordingSceneConfig::default_screen()
                .accepted_snapshot()
                .unwrap(),
            false,
        )
        .unwrap();
        let clock = CaptureClock::new();
        let origin = clock.start();
        control.bind_backend_clock_for_test(clock);
        control.backend_started_at(origin);

        control
            .terminalize_at_for_test(origin + Duration::from_millis(75))
            .unwrap();
        assert!(
            control.completed_recording_scene_projection().is_err(),
            "a user Stop cannot invent the final backend media duration"
        );

        control
            .terminalize_after_capture_at_for_test(origin + Duration::from_millis(100), 40)
            .unwrap();
        let projection = control
            .completed_recording_scene_projection()
            .unwrap()
            .unwrap();
        assert_eq!(projection.logical_media_time_ms(), 40);
        assert_eq!(
            projection.events().last().unwrap().logical_media_time_ms,
            40
        );
        let timeline = EditableSceneTimeline::from_replay(
            projection.snapshot(),
            projection.events(),
            projection.logical_media_time_ms(),
            projection.journal_sha256(),
        )
        .unwrap();
        let mut plan = EditPlan::empty(1920, 1080, 40, 30.0);
        timeline.apply_to_edit_plan(&mut plan, None, None).unwrap();
        plan.validate().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn terminalization_consumes_a_short_capture_clock_before_a_delayed_observer() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project.cutproj");
        fs::create_dir(&project).unwrap();
        let root = record_recovery::CaptureRoot::for_project(&project).unwrap();
        root.create_capture_dir("scene-delayed-observer").unwrap();
        let control = CaptureSessionControl::new_live(
            None,
            false,
            false,
            false,
            &project,
            "scene-delayed-observer",
        )
        .unwrap();
        let clock = CaptureClock::new();
        // Deliberately bind without spawning the normal observer. This models a
        // valid backend that opens and returns before that detached thread gets
        // scheduled; terminalization must admit the same clock synchronously.
        control.bind_backend_clock_for_test(clock.clone());
        let origin = clock.start();

        control
            .terminalize_at_for_test(origin + Duration::from_millis(5))
            .unwrap();
        assert_eq!(control.status().phase, SessionPhase::Stopped);
        let projection =
            serde_json::to_value(control.completed_scene_projection().unwrap().unwrap()).unwrap();
        assert_eq!(projection["logical_media_time_ms"], 5);
        assert_eq!(projection["scene"]["timer"]["Elapsed"]["phase"], "Ended");
        drop(control);

        // Reopen replays the durable 0ms TimerStart before the 5ms TimerEnd.
        // Project at the terminal boundary: the reducer deliberately refuses a
        // projection earlier than its latest durable logical-media event.
        let reopened = PrivateSceneCoordinator::reopen(&root, "scene-delayed-observer").unwrap();
        assert_eq!(
            reopened.project_at(5).unwrap().timer,
            SceneTimerFixture::Elapsed {
                phase: TimerPhase::Ended,
                elapsed_ms: 5,
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn terminalization_rejects_a_clock_opened_after_its_stop_boundary() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project.cutproj");
        fs::create_dir(&project).unwrap();
        let root = record_recovery::CaptureRoot::for_project(&project).unwrap();
        let capture_dir = root.create_capture_dir("scene-stop-before-clock").unwrap();
        let control = CaptureSessionControl::new_live(
            None,
            false,
            false,
            false,
            &project,
            "scene-stop-before-clock",
        )
        .unwrap();
        let clock = CaptureClock::new();
        control.bind_backend_clock_for_test(clock.clone());
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        control.install_terminal_stop_hook(entered.clone(), release.clone());
        let stop_at = Instant::now();
        let terminal_control = control.clone();
        let terminal =
            std::thread::spawn(move || terminal_control.terminalize_at_for_test(stop_at));
        // The terminal owner has set its physical stop signal but has not yet
        // inspected the clock. Open it now: this forces the exact historical
        // scheduler race where a late backend origin would otherwise produce
        // a clamped zero-length TimerEnd while its source is nonempty.
        entered.wait();
        assert!(control.stop_requested());
        let origin = clock.start();
        assert!(origin > stop_at);
        release.wait();

        let error = terminal.join().unwrap().unwrap_err();
        assert!(error
            .to_string()
            .contains("opened after the terminal Stop boundary"));
        assert_eq!(control.status().phase, SessionPhase::Stopped);
        assert!(control.stop_requested());
        assert!(control.completed_scene_projection().is_err());
        let journal =
            fs::read_to_string(capture_dir.join("recorder-scenes.journal.jsonl")).unwrap();
        assert!(!journal.contains("TimerStart"));
        assert!(!journal.contains("TimerEnd"));
    }

    #[cfg(unix)]
    #[test]
    fn scene_timer_start_commits_before_a_later_concurrent_scene_action() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project.cutproj");
        fs::create_dir(&project).unwrap();
        let root = record_recovery::CaptureRoot::for_project(&project).unwrap();
        root.create_capture_dir("scene-start-transaction").unwrap();
        let control = Arc::new(
            CaptureSessionControl::new_live(
                None,
                false,
                false,
                false,
                &project,
                "scene-start-transaction",
            )
            .unwrap(),
        );
        let origin = Instant::now();
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        control.install_scene_append_hook(entered.clone(), release.clone());

        let start_control = control.clone();
        let start = std::thread::spawn(move || start_control.backend_started_at(origin));
        entered.wait();
        let (attempted_send, attempted_receive) = mpsc::channel();
        let action_control = control.clone();
        let action = std::thread::spawn(move || {
            attempted_send.send(()).unwrap();
            action_control.append_scene_event_at(
                SceneEventKind::TimerPause,
                origin + Duration::from_millis(100),
            )
        });
        attempted_receive.recv().unwrap();
        release.wait();

        start.join().unwrap();
        let fixture = action.join().unwrap().unwrap().unwrap();
        assert_eq!(
            fixture.timer,
            SceneTimerFixture::Elapsed {
                phase: TimerPhase::Paused,
                elapsed_ms: 100,
            }
        );
        drop(control);

        let reopened = PrivateSceneCoordinator::reopen(&root, "scene-start-transaction").unwrap();
        assert_eq!(
            reopened.project_at(100).unwrap().timer,
            SceneTimerFixture::Elapsed {
                phase: TimerPhase::Paused,
                elapsed_ms: 100,
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn concurrent_scene_actions_cannot_overtake_their_issued_logical_times() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project.cutproj");
        fs::create_dir(&project).unwrap();
        let root = record_recovery::CaptureRoot::for_project(&project).unwrap();
        root.create_capture_dir("scene-action-transaction").unwrap();
        let control = Arc::new(
            CaptureSessionControl::new_live(
                None,
                false,
                false,
                false,
                &project,
                "scene-action-transaction",
            )
            .unwrap(),
        );
        let origin = Instant::now();
        control.backend_started_at(origin);
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        control.install_scene_append_hook(entered.clone(), release.clone());

        let first_control = control.clone();
        let first = std::thread::spawn(move || {
            first_control.append_scene_event_at(
                SceneEventKind::TimerPause,
                origin + Duration::from_millis(100),
            )
        });
        entered.wait();
        let (attempted_send, attempted_receive) = mpsc::channel();
        let second_control = control.clone();
        let second = std::thread::spawn(move || {
            attempted_send.send(()).unwrap();
            second_control.append_scene_event_at(
                SceneEventKind::TimerEnd,
                origin + Duration::from_millis(200),
            )
        });
        attempted_receive.recv().unwrap();
        release.wait();

        let paused = first.join().unwrap().unwrap().unwrap();
        assert_eq!(
            paused.timer,
            SceneTimerFixture::Elapsed {
                phase: TimerPhase::Paused,
                elapsed_ms: 100,
            }
        );
        let ended = second.join().unwrap().unwrap().unwrap();
        assert_eq!(
            ended.timer,
            SceneTimerFixture::Elapsed {
                phase: TimerPhase::Ended,
                elapsed_ms: 100,
            }
        );
        drop(control);

        let reopened = PrivateSceneCoordinator::reopen(&root, "scene-action-transaction").unwrap();
        assert_eq!(
            reopened.project_at(200).unwrap().timer,
            SceneTimerFixture::Elapsed {
                phase: TimerPhase::Ended,
                elapsed_ms: 100,
            }
        );
    }

    #[test]
    fn terminalize_after_capture_at_closes_physical_capture_promptly_and_lands_after_3s_timeline_hold(
    ) {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project.cutproj");
        std::fs::create_dir(&project).unwrap();
        let root = record_recovery::CaptureRoot::for_project(&project).unwrap();
        root.create_capture_dir("timeline-lock-3s-hold").unwrap();
        let control = CaptureSessionControl::new_recording_scenes_live(
            None,
            true,
            false,
            false,
            &project,
            "timeline-lock-3s-hold",
            record_capture::RecordingSceneConfig::default_screen()
                .accepted_snapshot()
                .unwrap(),
            false,
        )
        .unwrap();
        control.enable_pause(false).unwrap();
        let clock = CaptureClock::new().with_pause_gate(control.pause_gate());
        let origin = clock.start();
        control.bind_backend_clock_for_test(clock);
        control.backend_started_at(origin);
        let mic = super::super::switchable_microphone::SwitchableMicrophoneCapture::new_for_test(
            project.clone(),
            origin,
            control.pause_gate(),
        );
        control.install_microphone_for_test(mic.clone());

        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let holder_control = control.clone();
        let holder = std::thread::spawn(move || {
            let held = holder_control
                .state
                .timeline
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            locked_tx.send(()).unwrap();
            let _ = release_rx.recv_timeout(Duration::from_secs(10));
            drop(held);
        });
        locked_rx.recv().unwrap();

        let (tx, rx) = std::sync::mpsc::channel();
        let control_for_thread = control.clone();
        let hold_start = Instant::now();
        let late_return_at = origin + Duration::from_millis(9_000);
        let waiter = std::thread::spawn(move || {
            let result =
                control_for_thread.terminalize_after_capture_at_for_test(late_return_at, 5_000);
            let _ = tx.send(result);
        });

        let close_deadline = Instant::now() + Duration::from_secs(1);
        while !(control.stop_requested()
            && control.pause_gate().is_terminal()
            && control.pause_gate().is_paused()
            && control.readiness_status().terminal
            && control.audio_meters_status(false).microphone.state == "stopped"
            && mic.is_terminal_for_test())
            && Instant::now() < close_deadline
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        let closed_while_held = control.stop_requested()
            && control.pause_gate().is_terminal()
            && control.pause_gate().is_paused()
            && control.readiness_status().terminal
            && control.audio_meters_status(false).microphone.state == "stopped"
            && mic.is_terminal_for_test()
            && !control.claim_native_launch();
        let late_sound_unset_while_held = control.state.late_sound_terminal_at.get().is_none()
            && mic.terminal_at_ms_for_test() == u64::MAX;

        let remaining_hold = Duration::from_secs(3).saturating_sub(hold_start.elapsed());
        if !remaining_hold.is_zero() {
            std::thread::sleep(remaining_hold);
        }
        let _ = release_tx.send(());
        holder.join().unwrap();

        let result = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("terminalize_after_capture_at must finish after timeline lock release");
        waiter.join().unwrap();

        assert!(
            closed_while_held,
            "physical capture (gate, stop signal, readiness, native launch) must close promptly before timeline lock release"
        );
        assert!(
            late_sound_unset_while_held,
            "late sound terminal timestamp must wait for natural media end instead of latching late return time"
        );
        assert!(
            result.is_ok(),
            "held timeline lock must not fail a completed take: {result:?}"
        );
        assert!(control.terminal_scene_result().is_ok());
        assert_eq!(
            control.state.late_sound_terminal_at.get(),
            Some(&(origin + Duration::from_millis(5_000)))
        );
        assert_eq!(mic.terminal_at_ms_for_test(), 5_000);
        let projection = control
            .completed_recording_scene_projection()
            .unwrap()
            .unwrap();
        assert_eq!(projection.logical_media_time_ms(), 5_000);
    }

    #[test]
    fn terminalize_after_capture_at_with_gate_close_edge_lands_after_3s_timeline_hold() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project.cutproj");
        std::fs::create_dir(&project).unwrap();
        let root = record_recovery::CaptureRoot::for_project(&project).unwrap();
        root.create_capture_dir("timeline-lock-3s-gate-edge")
            .unwrap();
        let control = CaptureSessionControl::new_recording_scenes_live(
            None,
            false,
            false,
            false,
            &project,
            "timeline-lock-3s-gate-edge",
            record_capture::RecordingSceneConfig::default_screen()
                .accepted_snapshot()
                .unwrap(),
            false,
        )
        .unwrap();
        control.enable_pause(false).unwrap();
        let clock = CaptureClock::new().with_pause_gate(control.pause_gate());
        let origin = clock.start();
        control.bind_backend_clock_for_test(clock.clone());
        control.backend_started_at(origin);
        let gate_deadline = origin + Duration::from_millis(5_000);
        let backend_stop = std::sync::atomic::AtomicBool::new(false);
        clock.stop_capture_at(&backend_stop, gate_deadline);

        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let holder_control = control.clone();
        let holder = std::thread::spawn(move || {
            let held = holder_control
                .state
                .timeline
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            locked_tx.send(()).unwrap();
            let _ = release_rx.recv_timeout(Duration::from_secs(10));
            drop(held);
        });
        locked_rx.recv().unwrap();

        let (tx, rx) = std::sync::mpsc::channel();
        let control_for_thread = control.clone();
        let hold_start = Instant::now();
        let waiter = std::thread::spawn(move || {
            let result = control_for_thread.terminalize_after_capture_at_for_test(
                origin + Duration::from_millis(9_000),
                5_000,
            );
            let _ = tx.send(result);
        });

        let close_deadline = Instant::now() + Duration::from_secs(1);
        while !(control.stop_requested()
            && control.pause_gate().is_terminal()
            && control.readiness_status().terminal)
            && Instant::now() < close_deadline
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        let closed_while_held = control.stop_requested()
            && control.pause_gate().is_terminal()
            && control.readiness_status().terminal;

        let remaining_hold = Duration::from_secs(3).saturating_sub(hold_start.elapsed());
        if !remaining_hold.is_zero() {
            std::thread::sleep(remaining_hold);
        }
        let _ = release_tx.send(());
        holder.join().unwrap();

        let result = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("terminalize_after_capture_at must finish after timeline lock release");
        waiter.join().unwrap();

        assert!(closed_while_held);
        assert!(result.is_ok(), "unexpected error: {result:?}");
        assert!(control.terminal_scene_result().is_ok());
        assert_eq!(
            control.state.late_sound_terminal_at.get(),
            Some(&gate_deadline)
        );
        let projection = control
            .completed_recording_scene_projection()
            .unwrap()
            .unwrap();
        assert_eq!(projection.logical_media_time_ms(), 5_000);
    }

    #[test]
    fn terminalize_at_closes_physical_capture_promptly_and_lands_after_3s_timeline_hold() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project.cutproj");
        std::fs::create_dir(&project).unwrap();
        let root = record_recovery::CaptureRoot::for_project(&project).unwrap();
        root.create_capture_dir("timeline-lock-3s-stop").unwrap();
        let control = CaptureSessionControl::new_recording_scenes_live(
            None,
            false,
            false,
            false,
            &project,
            "timeline-lock-3s-stop",
            record_capture::RecordingSceneConfig::default_screen()
                .accepted_snapshot()
                .unwrap(),
            false,
        )
        .unwrap();
        control.enable_pause(false).unwrap();
        let clock = CaptureClock::new().with_pause_gate(control.pause_gate());
        let origin = clock.start();
        control.bind_backend_clock_for_test(clock);
        control.backend_started_at(origin);

        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let holder_control = control.clone();
        let holder = std::thread::spawn(move || {
            let held = holder_control
                .state
                .timeline
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            locked_tx.send(()).unwrap();
            let _ = release_rx.recv_timeout(Duration::from_secs(10));
            drop(held);
        });
        locked_rx.recv().unwrap();

        let (tx, rx) = std::sync::mpsc::channel();
        let control_for_thread = control.clone();
        let hold_start = Instant::now();
        let stop_at = origin + Duration::from_millis(5_000);
        let waiter = std::thread::spawn(move || {
            let result = control_for_thread.terminalize_at_for_test(stop_at);
            let _ = tx.send(result);
        });

        let close_deadline = Instant::now() + Duration::from_secs(1);
        while !(control.stop_requested()
            && control.pause_gate().is_terminal()
            && control.readiness_status().terminal)
            && Instant::now() < close_deadline
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        let closed_while_held = control.stop_requested()
            && control.pause_gate().is_terminal()
            && control.readiness_status().terminal;

        let remaining_hold = Duration::from_secs(3).saturating_sub(hold_start.elapsed());
        if !remaining_hold.is_zero() {
            std::thread::sleep(remaining_hold);
        }
        let _ = release_tx.send(());
        holder.join().unwrap();

        let result = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("terminalize_at must finish after timeline lock release");
        waiter.join().unwrap();

        assert!(closed_while_held);
        assert!(result.is_ok(), "unexpected stop error: {result:?}");
        assert!(control.terminal_scene_result().is_ok());
        assert_eq!(control.state.late_sound_terminal_at.get(), Some(&stop_at));

        control
            .terminalize_after_capture_at_for_test(origin + Duration::from_millis(9_000), 5_000)
            .unwrap();
        let projection = control
            .completed_recording_scene_projection()
            .unwrap()
            .unwrap();
        assert_eq!(projection.logical_media_time_ms(), 5_000);
    }

    #[test]
    fn terminalize_after_capture_at_succeeds_after_brief_timeline_lock_contention() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project.cutproj");
        std::fs::create_dir(&project).unwrap();
        let root = record_recovery::CaptureRoot::for_project(&project).unwrap();
        root.create_capture_dir("timeline-lock-brief").unwrap();
        let control = CaptureSessionControl::new_recording_scenes_live(
            None,
            false,
            false,
            false,
            &project,
            "timeline-lock-brief",
            record_capture::RecordingSceneConfig::default_screen()
                .accepted_snapshot()
                .unwrap(),
            false,
        )
        .unwrap();
        control.enable_pause(false).unwrap();
        let clock = CaptureClock::new().with_pause_gate(control.pause_gate());
        let origin = clock.start();
        control.bind_backend_clock_for_test(clock);
        control.backend_started_at(origin);

        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let holder_control = control.clone();
        let holder = std::thread::spawn(move || {
            let held = holder_control
                .state
                .timeline
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            locked_tx.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(60));
            drop(held);
        });
        locked_rx.recv().unwrap();

        control
            .terminalize_after_capture_at_for_test(origin + Duration::from_millis(9_000), 5_000)
            .unwrap();
        holder.join().unwrap();

        assert_eq!(
            control.state.late_sound_terminal_at.get(),
            Some(&(origin + Duration::from_millis(5_000)))
        );
        let projection = control
            .completed_recording_scene_projection()
            .unwrap()
            .unwrap();
        assert_eq!(projection.logical_media_time_ms(), 5_000);
    }
}
