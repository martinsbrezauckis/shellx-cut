//! Sound first selected at a paused cut. The exact capture owner retains the
//! worker through Stop and publishes only the ordinary per-stream WAV name.

use super::super::switchable_microphone::SwitchableMicrophoneCapture;
use super::{pause::refusal, *};
use cut_core::CutError;
use record_capture::{MicrophoneCaptureOutcome, MicrophoneSource, RollingAudioLevel};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

#[derive(Default)]
pub(super) struct LateSoundState {
    capture_dir: Option<PathBuf>,
    microphone: Option<Arc<SwitchableMicrophoneCapture>>,
    microphone_bootstrap: Option<JoinHandle<()>>,
    microphone_requested: bool,
    /// A device start at a paused cut runs outside this lock (CUT-203-FZ-06);
    /// this marks it so only one runs and Stop's save knows to wait briefly.
    starting: bool,
    #[cfg(any(windows, target_os = "linux"))]
    system: Option<LateSystemSound>,
    #[cfg(target_os = "macos")]
    mac_system: Option<Arc<record_capture::LateMacSystemAudioCapture>>,
}

impl std::fmt::Debug for LateSoundState {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("LateSoundState")
            .field("capture_dir_bound", &self.capture_dir.is_some())
            .field("microphone_owned", &self.microphone.is_some())
            .finish_non_exhaustive()
    }
}

#[cfg(any(windows, target_os = "linux"))]
struct LateSystemSound {
    stop: Arc<AtomicBool>,
    worker: JoinHandle<()>,
    handle: Arc<super::super::system_audio_pause::SystemAudioPauseHandle>,
}

/// Longest time Stop's save waits for a sound device that is still starting at
/// a paused cut. That device was never registered, so it recorded nothing.
const LATE_START_WAIT: Duration = Duration::from_secs(2);
const RECORDING_ENDING: &str = "This recording is ending. Pause and resume are unavailable.";

impl CaptureSessionControl {
    /// Start one sound device at a paused cut without holding the late-sound
    /// lock, so a stalled device (or its clean-up) cannot hold up Stop. The
    /// lock is taken again only to install the result. A device that finishes
    /// starting after Stop is discarded outside the lock and never registered.
    pub(super) fn start_late_device<T>(
        &self,
        start: impl FnOnce(PathBuf) -> Result<T, CutError>,
        discard: impl FnOnce(T),
    ) -> Result<(T, std::sync::MutexGuard<'_, LateSoundState>), CutError> {
        let capture_dir = {
            let mut late = self
                .state
                .late_sound
                .lock()
                .map_err(|_| refusal("Sound controls are unavailable."))?;
            if late.starting {
                return Err(refusal("Wait for the sound device to finish starting."));
            }
            let dir = late
                .capture_dir
                .clone()
                .ok_or_else(|| refusal("The recording folder is unavailable."))?;
            late.starting = true;
            dir
        };
        let started = start(capture_dir);
        let mut late = self
            .state
            .late_sound
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        late.starting = false;
        let device = started?;
        if self.stop_requested() || self.state.late_sound_terminal_at.get().is_some() {
            drop(late);
            discard(device);
            return Err(refusal(RECORDING_ENDING));
        }
        Ok((device, late))
    }

    /// Stop's save waits at most LATE_START_WAIT for a device start at a pause.
    fn wait_for_late_start(&self) {
        let deadline = Instant::now() + LATE_START_WAIT;
        while self.state.late_sound.lock().is_ok_and(|late| late.starting)
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub(crate) fn save_sound_notes(&self, out_dir: &Path, capture_id: &str) {
        let notes = self.pause_gate().audio_capture_time_notes();
        if let Err(error) =
            super::super::camera_capture_outcome::CameraCaptureOutcome::persist_capture_notices(
                out_dir, &notes,
            )
        {
            tracing::warn!(%capture_id, code = %error.code, "Could not save recording sound notes.");
        }
    }

    /// Actual native ownership, independent of the last accepted settings cut.
    pub(crate) fn microphone_input_open(&self) -> bool {
        self.state
            .late_sound
            .lock()
            .ok()
            .and_then(|late| late.microphone.clone())
            .is_some_and(|owner| owner.input_open())
    }

    /// The ordinary audio-selected Start delegates one native microphone to
    /// this take owner. Its thread waits for the backend's first-frame clock,
    /// then registers the actual pause handle before Pause becomes available.
    pub(crate) fn start_switchable_microphone(
        &self,
        clock: CaptureClock,
        source: MicrophoneSource,
    ) -> Result<(), CutError> {
        let dir = {
            let late = self
                .state
                .late_sound
                .lock()
                .map_err(|_| refusal("Sound controls are unavailable."))?;
            if late.microphone_bootstrap.is_some() || late.microphone.is_some() {
                return Err(refusal("This recording already owns its microphone."));
            }
            late.capture_dir
                .clone()
                .ok_or_else(|| refusal("The recording folder is unavailable."))?
        };
        let control = self.clone();
        let bootstrap = std::thread::Builder::new()
            .name("cut-microphone-owner".into())
            .spawn(move || {
                let Some(origin) = clock.wait_started(&control.state.stop) else {
                    return;
                };
                if control.stop_requested() {
                    return;
                }
                let Some(meter) = control.microphone_meter() else {
                    return;
                };
                let gate = control.pause_gate();
                let owner =
                    match SwitchableMicrophoneCapture::start(dir, origin, &source, gate, meter) {
                        Ok(owner) => owner,
                        Err(_) => return,
                    };
                let mut late = control
                    .state
                    .late_sound
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if control.stop_requested() {
                    owner.stop();
                    let _ = owner.finish();
                    return;
                }
                if control.register_pause_handle(owner.clone()).is_err() {
                    owner.stop();
                    let _ = owner.finish();
                    return;
                }
                late.microphone = Some(owner);
            })
            .map_err(|_| refusal("Microphone worker could not start."))?;
        let mut late = self
            .state
            .late_sound
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        late.microphone_requested = true;
        late.microphone_bootstrap = Some(bootstrap);
        Ok(())
    }

    /// Bind the already admitted recording directory once, before the native
    /// worker launches. A later settings request cannot supply a new path.
    pub(crate) fn bind_late_sound_capture_dir(&self, capture_dir: &Path) -> Result<(), CutError> {
        let mut late = self
            .state
            .late_sound
            .lock()
            .map_err(|_| refusal("Sound controls are unavailable."))?;
        if late.capture_dir.is_some() || self.stop_requested() {
            return Err(refusal("This recording's sound folder is already fixed."));
        }
        late.capture_dir = Some(capture_dir.to_path_buf());
        Ok(())
    }

    /// Prepare one exact native input while the take is paused. The caller has
    /// already performed ordinary Start permission and source admission.
    pub(crate) fn prepare_late_microphone(
        &self,
        source: &MicrophoneSource,
    ) -> Result<(), CutError> {
        let _request =
            self.state.pause_request.try_lock().map_err(|_| {
                refusal("Wait for the current Pause or Resume before changing sound.")
            })?;
        let (origin, gate) = {
            let timeline = self.timeline();
            if self.stop_requested() || timeline.coordinator.phase() != SessionPhase::Paused {
                return Err(refusal(
                    "The microphone can join only while this take is paused.",
                ));
            }
            let origin = timeline
                .backend_clock
                .as_ref()
                .and_then(CaptureClock::started_at)
                .ok_or_else(|| refusal("The recording clock is not ready for a microphone."))?;
            (origin, timeline.coordinator.pause_gate())
        };
        let existing = self
            .state
            .late_sound
            .lock()
            .map_err(|_| refusal("Sound controls are unavailable."))?
            .microphone
            .clone();
        if let Some(owner) = existing {
            let meter = Arc::new(RollingAudioLevel::new());
            owner.replace(source, meter.clone())?;
            self.state.audio_meters.replace_microphone(meter);
            return Ok(());
        }
        let meter = Arc::new(RollingAudioLevel::new());
        let discard = |worker: Arc<SwitchableMicrophoneCapture>| {
            worker.stop();
            let _ = worker.finish();
        };
        let (worker, mut late) = self.start_late_device(
            |capture_dir| {
                SwitchableMicrophoneCapture::start(capture_dir, origin, source, gate, meter.clone())
            },
            discard,
        )?;
        if late.microphone.is_some() {
            drop(late);
            discard(worker);
            return Err(refusal("This recording already owns its microphone."));
        }
        if !self.state.audio_meters.activate_microphone(meter.clone()) {
            drop(late);
            discard(worker);
            return Err(refusal("The microphone meter could not join this take."));
        }
        if let Err(error) = self.register_paused_audio_handle(worker.clone()) {
            drop(late);
            self.state.audio_meters.retract_microphone(&meter);
            discard(worker);
            return Err(error);
        }
        late.microphone = Some(worker);
        Ok(())
    }

    /// Release a selected microphone at an explicit paused cut while keeping
    /// its sealed run available for the take's one final mic.wav.
    pub(crate) fn seal_late_microphone_at_cut(&self) -> Result<(), CutError> {
        let _request =
            self.state.pause_request.try_lock().map_err(|_| {
                refusal("Wait for the current Pause or Resume before changing sound.")
            })?;
        if self.stop_requested() || self.timeline().coordinator.phase() != SessionPhase::Paused {
            return Err(refusal("Pause before ending the microphone at this cut."));
        }
        let owner = self
            .state
            .late_sound
            .lock()
            .map_err(|_| refusal("Sound controls are unavailable."))?
            .microphone
            .clone();
        owner.map_or(Ok(()), |owner| owner.seal_at_cut())
    }

    #[cfg(test)]
    pub(super) fn install_microphone_for_test(&self, mic: Arc<SwitchableMicrophoneCapture>) {
        self.state
            .late_sound
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .microphone = Some(mic);
    }

    /// Close active late-sound devices immediately at shutdown without yet
    /// fixing `late_sound_terminal_at` (used when `terminalize_after_capture_at`
    /// must wait for the timeline lock to compute the natural media end).
    pub(super) fn stop_late_sound_devices(&self) {
        let Ok(late) = self.state.late_sound.try_lock() else {
            return;
        };
        if let Some(worker) = late.microphone.as_ref() {
            worker.stop_device_without_terminal_timestamp();
        }
        stop_late_system_devices(&late);
    }

    pub(crate) fn stop_late_sound(&self, at: Instant) {
        // This fact is outside the native reservation lock. Stop keeps its
        // exact instant even if a pending microphone open holds that lock.
        let _ = self.state.late_sound_terminal_at.set(at);
        let at = *self
            .state
            .late_sound_terminal_at
            .get()
            .expect("terminal sound instant set before source lock");
        // P2's terminal gate must close immediately even if an explicit
        // source change is still reserving a device under this owner lock.
        let Ok(late) = self.state.late_sound.try_lock() else {
            return;
        };
        if let Some(worker) = late.microphone.as_ref() {
            worker.stop_at(at);
        }
        stop_late_system_devices(&late);
    }

    pub(crate) fn finish_late_microphone(
        &self,
    ) -> Result<Option<(Option<String>, MicrophoneCaptureOutcome)>, CutError> {
        self.wait_for_late_start();
        let bootstrap = self
            .state
            .late_sound
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .microphone_bootstrap
            .take();
        if let Some(bootstrap) = bootstrap {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !bootstrap.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if !bootstrap.is_finished() {
                return Err(refusal(
                    "The microphone is still opening and cannot be saved yet.",
                ));
            }
            bootstrap
                .join()
                .map_err(|_| refusal("The microphone startup worker stopped unexpectedly."))?;
        }
        let mut late = self
            .state
            .late_sound
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let worker = late.microphone.take();
        let requested = late.microphone_requested;
        drop(late);
        worker.map_or_else(
            || Ok(requested.then_some((None, MicrophoneCaptureOutcome::MicrophoneLostNoTrack))),
            |worker| {
                if let Some(at) = self.state.late_sound_terminal_at.get().copied() {
                    worker.stop_at(at);
                }
                worker.finish().map(Some)
            },
        )
    }

    /// Start the ordinary process/PipeWire loopback only after the person has
    /// enabled it at a paused cut. The first native packet receives the same
    /// original capture clock and timing sidecar as a Start-selected stream.
    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) fn prepare_late_system_audio(&self) -> Result<(), CutError> {
        let _request =
            self.state.pause_request.try_lock().map_err(|_| {
                refusal("Wait for the current Pause or Resume before changing sound.")
            })?;
        let (origin, gate) = {
            let timeline = self.timeline();
            if self.stop_requested() || timeline.coordinator.phase() != SessionPhase::Paused {
                return Err(refusal(
                    "System sound can join only while this take is paused.",
                ));
            }
            let origin = timeline
                .backend_clock
                .as_ref()
                .and_then(CaptureClock::started_at)
                .ok_or_else(|| refusal("The recording clock is not ready for system sound."))?;
            (origin, timeline.coordinator.pause_gate())
        };
        let owned = self
            .state
            .late_sound
            .lock()
            .map_err(|_| refusal("Sound controls are unavailable."))?
            .system
            .is_some();
        if owned || self.state.audio_meters.system_audio_meter().is_some() {
            return Err(refusal("This take already owns its system-sound stream."));
        }
        let meter = Arc::new(RollingAudioLevel::new());
        // Clean-up joins the worker, which may itself be stalled in its
        // device open: it always runs after the late-sound lock is released.
        let discard = |(sound, log): (LateSystemSound, PathBuf)| {
            sound.stop.store(true, Ordering::Release);
            let _ = super::super::system_audio_capture::finalize_worker(Some(sound.worker), &log);
        };
        let ((sound, log), mut late) = self.start_late_device(
            |capture_dir| {
                let lease = super::super::system_audio_capture::reserve(true)?
                    .ok_or_else(|| refusal("System sound could not be reserved."))?;
                let worker_stop = Arc::new(AtomicBool::new(false));
                let handle = super::super::system_audio_pause::SystemAudioPauseHandle::new(
                    gate.clone(),
                    meter.clone(),
                    worker_stop.clone(),
                );
                let handle_for_worker = handle.clone();
                let stop_for_worker = worker_stop.clone();
                let meter_for_worker = meter.clone();
                let worker_dir = capture_dir.clone();
                let worker = std::thread::Builder::new()
                    .name("cut-late-system-audio".into())
                    .spawn(move || {
                        let _lease = lease;
                        let _guard = handle_for_worker.worker_guard();
                        if let Err(error) =
                            super::super::system_audio::capture_system_audio_artifact_with_pause_gate(
                                &worker_dir.join("system.wav"),
                                None,
                                stop_for_worker,
                                origin,
                                Some(meter_for_worker),
                                Some(gate),
                            )
                        {
                            handle_for_worker.mark_failed(&error);
                        }
                    })
                    .map_err(|_| refusal("System sound could not start."))?;
                let sound = LateSystemSound {
                    stop: worker_stop,
                    worker,
                    handle,
                };
                Ok((sound, capture_dir.join("capture.log")))
            },
            discard,
        )?;
        if late.system.is_some() {
            drop(late);
            discard((sound, log));
            return Err(refusal("This take already owns its system-sound stream."));
        }
        if !self.state.audio_meters.activate_system_audio(meter.clone()) {
            drop(late);
            discard((sound, log));
            return Err(refusal("The system-sound meter could not join this take."));
        }
        if let Err(error) = self.register_paused_audio_handle(sound.handle.clone()) {
            drop(late);
            self.state.audio_meters.retract_system_audio(&meter);
            discard((sound, log));
            return Err(error);
        }
        late.system = Some(sound);
        Ok(())
    }

    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) fn finish_late_system_audio(
        &self,
        log_path: &Path,
    ) -> Result<(), record_core::RecordError> {
        self.wait_for_late_start();
        let worker = self
            .state
            .late_sound
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .system
            .take();
        if let Some(worker) = worker.as_ref() {
            worker.stop.store(true, Ordering::Release);
        }
        let handle = worker.as_ref().map(|owned| owned.handle.clone());
        super::super::system_audio_capture::finalize_worker(
            worker.map(|owned| owned.worker),
            log_path,
        )?;
        match handle.and_then(|handle| {
            handle
                .failure_reason()
                .map(|reason| (reason, handle.failure_is_native_source()))
        }) {
            Some((_, true)) => {
                require_no_failed_system_publication(log_path)?;
                warn_late_system_sound(log_path);
                Ok(())
            }
            Some((cause, false)) => Err(record_core::RecordError::new(
                record_core::error_codes::IO,
                "system sound could not be finalized safely",
                cause,
            )),
            None => Ok(()),
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn prepare_late_system_audio(&self) -> Result<(), CutError> {
        let _request =
            self.state.pause_request.try_lock().map_err(|_| {
                refusal("Wait for the current Pause or Resume before changing sound.")
            })?;
        let (origin, gate) = {
            let timeline = self.timeline();
            if self.stop_requested()
                || timeline.coordinator.phase() != SessionPhase::Paused
                || timeline
                    .coordinator
                    .selected_streams()
                    .streams()
                    .contains(&record_capture::RecordingStream::SystemAudio)
            {
                return Err(refusal(
                    "System sound can join only once while this take is paused.",
                ));
            }
            let origin = timeline
                .backend_clock
                .as_ref()
                .and_then(CaptureClock::started_at)
                .ok_or_else(|| refusal("The recording clock is not ready for system sound."))?;
            (origin, timeline.coordinator.pause_gate())
        };
        if self
            .state
            .late_sound
            .lock()
            .map_err(|_| refusal("Sound controls are unavailable."))?
            .mac_system
            .is_some()
        {
            return Err(refusal("This take already owns system sound."));
        }
        let discard = |worker: Arc<record_capture::LateMacSystemAudioCapture>| {
            worker.stop();
            let _ = worker.finish();
        };
        let (worker, mut late) = self.start_late_device(
            |capture_dir| {
                record_capture::LateMacSystemAudioCapture::start(capture_dir, origin, gate)
                    .map_err(super::super::record_err)
            },
            discard,
        )?;
        if late.mac_system.is_some() {
            drop(late);
            discard(worker);
            return Err(refusal("This take already owns system sound."));
        }
        if let Err(error) = self.register_paused_audio_handle(worker.clone()) {
            drop(late);
            discard(worker);
            return Err(error);
        }
        late.mac_system = Some(worker);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn finish_late_system_audio(
        &self,
        log_path: &Path,
    ) -> Result<(), record_core::RecordError> {
        self.wait_for_late_start();
        let worker = self
            .state
            .late_sound
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .mac_system
            .take();
        worker.map_or(Ok(()), |worker| {
            worker.stop();
            match worker.finish_joined()? {
                Some(error) if error.code == record_core::error_codes::CAPTURE => {
                    require_no_failed_system_publication(log_path)?;
                    warn_late_system_sound(log_path);
                    Ok(())
                }
                Some(error) => Err(error),
                None => Ok(()),
            }
        })
    }
}

fn stop_late_system_devices(late: &LateSoundState) {
    #[cfg(any(windows, target_os = "linux"))]
    if let Some(worker) = late.system.as_ref() {
        worker.stop.store(true, Ordering::Release);
    }
    #[cfg(target_os = "macos")]
    if let Some(worker) = late.mac_system.as_ref() {
        worker.stop();
    }
}

fn require_no_failed_system_publication(log_path: &Path) -> Result<(), record_core::RecordError> {
    let dir = log_path.parent().ok_or_else(|| {
        record_core::RecordError::new(
            record_core::error_codes::IO,
            "late system sound publication is unsafe",
            "the capture log has no recording folder",
        )
    })?;
    for leaf in [
        "system.wav",
        "system-audio.json",
        "system-audio.json.pending",
    ] {
        match std::fs::symlink_metadata(dir.join(leaf)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => {
                return Err(record_core::RecordError::new(
                    record_core::error_codes::IO,
                    "late system sound publication is unsafe",
                    format!("a failed source left {leaf} in the recording folder"),
                ));
            }
        }
    }
    Ok(())
}

fn warn_late_system_sound(log_path: &Path) {
    use std::io::Write;

    let Some(capture_id) = log_path
        .parent()
        .and_then(Path::file_name)
        .and_then(|id| id.to_str())
        .filter(|id| super::super::recovery::validate_capture_id(id).is_ok())
    else {
        return;
    };
    if let Ok(mut log) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
    {
        let _ = writeln!(
            log,
            "capture_id={capture_id} code={}",
            record_core::error_codes::CAPTURE
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_sound_instant_survives_native_reservation_lock_contention() {
        let control = CaptureSessionControl::new(None, false, false, false);
        let held = control.state.late_sound.lock().unwrap();
        let first = Instant::now();
        control.stop_late_sound(first);
        assert_eq!(control.state.late_sound_terminal_at.get(), Some(&first));
        drop(held);
        control.stop_late_sound(first + Duration::from_secs(5));
        assert_eq!(control.state.late_sound_terminal_at.get(), Some(&first));
    }

    #[test]
    fn failed_late_source_cannot_leave_an_unverified_public_sound_file() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("capture.log");
        assert!(require_no_failed_system_publication(&log).is_ok());
        for leaf in [
            "system.wav",
            "system-audio.json",
            "system-audio.json.pending",
        ] {
            let path = dir.path().join(leaf);
            std::fs::write(&path, b"unfinished").unwrap();
            assert!(require_no_failed_system_publication(&log).is_err());
            std::fs::remove_file(path).unwrap();
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn joined_late_source_failure_saves_picture_but_publication_failure_refuses() {
        const PATH: &str = "/private/late-sound-path-marker";
        const NATIVE: &str = "late-system-sound-native-diagnostic-marker";

        fn finish_case(
            code: &str,
            leftover: bool,
        ) -> (Result<(), record_core::RecordError>, String) {
            let control = CaptureSessionControl::new(None, false, false, false);
            let meter = Arc::new(RollingAudioLevel::new());
            let stop = Arc::new(AtomicBool::new(false));
            let handle = super::super::super::system_audio_pause::SystemAudioPauseHandle::new(
                control.timeline().coordinator.pause_gate(),
                meter,
                stop.clone(),
            );
            handle.mark_failed(&CutError::new(
                code,
                "late sound failed",
                format!("{NATIVE}: {PATH}"),
            ));
            control.state.late_sound.lock().unwrap().system = Some(LateSystemSound {
                stop,
                worker: std::thread::spawn(|| {}),
                handle,
            });
            let dir = tempfile::tempdir().unwrap();
            let capture_dir = dir.path().join("cap_late_sound");
            std::fs::create_dir(&capture_dir).unwrap();
            let log = capture_dir.join("capture.log");
            if leftover {
                std::fs::write(capture_dir.join("system.wav"), b"unverified").unwrap();
            }
            let result = control.finish_late_system_audio(&log);
            let warning = std::fs::read_to_string(log).unwrap_or_default();
            let failure = result.as_ref().err().map(ToString::to_string);
            for marker in [PATH, NATIVE] {
                assert!(!warning.contains(marker));
                assert!(!failure.as_deref().is_some_and(|text| text.contains(marker)));
            }
            (result, warning)
        }
        let (source, warning) = finish_case(record_core::error_codes::CAPTURE, false);
        assert!(source.is_ok());
        assert_eq!(warning, "capture_id=cap_late_sound code=capture\n");
        let (unsafe_publication, warning) = finish_case(record_core::error_codes::IO, false);
        assert!(unsafe_publication.is_err());
        assert!(warning.is_empty());
        let (leftover, warning) = finish_case(record_core::error_codes::CAPTURE, true);
        assert!(leftover.is_err());
        assert!(warning.is_empty());
    }
}
