//! Screen pause commands own writers; the shared gate owns every stream's time.

use super::activation::{resume_refusal, PendingResume};
use super::*;
use crate::windows_writer_rotation::control::{Command, ScreenPauseHandle};
use crate::{PauseGate, StreamBoundaryKind};
use std::sync::mpsc::{Receiver, TryRecvError};

pub(super) struct PauseRoute {
    gate: PauseGate,
    handle: Arc<ScreenPauseHandle>,
    sealing: Option<(Command, Receiver<Result<()>>)>,
    resume_waiting: Option<u64>,
    prepare_after_resume: bool,
    current_screen: Option<Arc<crate::NativeResumeSelection>>,
    pending_screen: Option<Arc<crate::NativeResumeSelection>>,
    changed_on_resume: bool,
    native_source_changed_without_commit: bool,
    awaiting_shared_gate: Option<PendingResume>,
    pending_settings_cut: Option<record_recovery::SettingsCut>,
    paused_at: Option<(Instant, u64)>,
    paused_ms: u64,
    camera_only_committed: bool,
}

/// One camera-only journal step on the publisher: a Resume reserves the cut,
/// and a Resume that Stop closed is taken back by pausing again at its instant.
pub(super) fn camera_only_journal(
    publisher: &BackgroundWindowsPublisher,
    cfg: &CaptureConfig,
    start: Instant,
    step: crate::pause_gate::CameraOnlyJournal,
) -> std::result::Result<(), String> {
    match step {
        crate::pause_gate::CameraOnlyJournal::Commit { generation, at } => {
            let cut = cfg
                .clock
                .as_ref()
                .and_then(|clock| clock.resume_selection(generation))
                .and_then(|selection| selection.settings_cut.clone());
            publisher.camera_only_resume_with_settings(elapsed_at(start, at), generation, cut)
        }
        crate::pause_gate::CameraOnlyJournal::Withdraw { at } => {
            publisher.camera_only_pause(elapsed_at(start, at))
        }
    }
    .map_err(|cause| cause.cause)
}

impl PauseRoute {
    pub(super) fn new(cfg: &CaptureConfig, stop: &Arc<AtomicBool>) -> Result<Option<Self>> {
        let Some(clock) = cfg.clock.as_ref() else {
            return Ok(None);
        };
        let Some(gate) = clock.pause_gate().cloned() else {
            return Ok(None);
        };
        let handle = ScreenPauseHandle::new(stop.clone());
        clock
            .register_pause_handle(handle.clone())
            .map_err(|cause| error(&cause))?;
        Ok(Some(Self {
            gate,
            handle,
            sealing: None,
            resume_waiting: None,
            prepare_after_resume: false,
            current_screen: None,
            pending_screen: None,
            changed_on_resume: false,
            native_source_changed_without_commit: false,
            awaiting_shared_gate: None,
            pending_settings_cut: None,
            paused_at: None,
            paused_ms: 0,
            camera_only_committed: false,
        }))
    }

    pub(super) fn wall_limit(&self, active_limit: u64) -> u64 {
        active_limit.saturating_add(self.paused_ms)
    }

    pub(super) fn paused_end(&self) -> Option<u64> {
        self.paused_at.map(|(_, at)| at)
    }

    pub(super) fn camera_only_committed(&self) -> bool {
        self.camera_only_committed
    }

    pub(super) fn gate_closed(&self) -> bool {
        self.gate.is_paused()
    }

    pub(super) fn stop_at(&self) -> Option<Instant> {
        self.gate.closed_at()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn service(
        &mut self,
        cfg: &CaptureConfig,
        control: &mut LiveWgcControl,
        publisher: &BackgroundWindowsPublisher,
        active: &mut Option<ActiveWriter>,
        prepared: &mut Option<PreparedWriter>,
        stop: &Arc<AtomicBool>,
        start: Instant,
        origin: QpcCaptureOrigin,
        settings: &Settings,
        next_boundary_ms: &mut u64,
        interval: u64,
        start_control: &mut impl FnMut(
            &Path,
            u64,
            bool,
            Option<&crate::ResumeScreenSelection>,
            Option<SharedPrivateStaging>,
        ) -> Result<(LiveWgcControl, WgcTimingRecorder)>,
        notes: &mut Vec<String>,
    ) -> Result<()> {
        for crate::pause_gate::CameraOnlyEdge::Pause(at) in self.gate.take_camera_only_edges() {
            publisher.camera_only_pause(elapsed_at(start, at))?;
        }
        let camera_only_committed = self
            .gate
            .service_camera_only_resume(|step| camera_only_journal(publisher, cfg, start, step));
        self.camera_only_committed |= camera_only_committed;
        if let Some(generation) = self.resume_waiting {
            let since_pause = |at: &Instant| self.paused_at.is_some_and(|(paused, _)| *at > paused);
            let opened =
                super::refresh::resume_opening(&self.gate, control, active, self.changed_on_resume);
            if let Some(opened) = opened.filter(since_pause) {
                let probe_ms = elapsed_at(start, opened);
                let refreshed = super::refresh::activate_after_resume(
                    cfg,
                    stop,
                    &self.gate,
                    control,
                    active,
                    opened,
                    probe_ms,
                    self.pending_screen
                        .as_ref()
                        .map(|selection| &selection.screen),
                    self.changed_on_resume,
                    start_control,
                )?;
                let first_frame_at = active.as_ref().and_then(|writer| {
                    let native = writer.timing.first_accepted_native_timestamp_100ns()?;
                    origin.native_cut(start, native).ok()
                });
                let cleanup = match (refreshed, first_frame_at) {
                    (
                        super::refresh::RefreshOutcome::Complete(cleanup),
                        Some((resume_ms, first_at)),
                    ) => {
                        self.native_source_changed_without_commit |= self.changed_on_resume;
                        self.awaiting_shared_gate = Some(PendingResume {
                            edge: (generation, resume_ms, first_at),
                            cleanup,
                        });
                        None
                    }
                    (outcome, _) => super::activation::report(
                        cfg,
                        control,
                        stop,
                        generation,
                        outcome,
                        None,
                        || Ok(()),
                        || Ok(()),
                    )?,
                };
                self.resume_waiting = None;
                if let Some(warning) = cleanup.and_then(|close| close()) {
                    notes.push(warning);
                }
            } else if control.source_closed.load(Ordering::Acquire)
                || control.capture_halted.load(Ordering::Acquire)
            {
                super::activation::revoke_readiness(
                    cfg,
                    stop,
                    generation,
                    self.selected_window(cfg) && control.source_closed.load(Ordering::Acquire),
                )?;
                self.resume_waiting = None;
                self.pending_screen = None;
                self.changed_on_resume = false;
                self.pending_settings_cut = None;
            }
        }
        if let Some(pending) = &self.awaiting_shared_gate {
            let (generation, resume_ms, first_at) = pending.edge;
            if self.gate.screen_active_since().is_some() {
                if control.source_closed.load(Ordering::Acquire)
                    || control.capture_halted.load(Ordering::Acquire)
                {
                    super::activation::revoke_readiness(
                        cfg,
                        stop,
                        generation,
                        self.selected_window(cfg) && control.source_closed.load(Ordering::Acquire),
                    )?;
                } else {
                    match self.gate.note_screen_resume_frame(generation, first_at) {
                        Ok(true) => {
                            super::activation::report(
                                cfg,
                                control,
                                stop,
                                generation,
                                super::refresh::RefreshOutcome::Complete(None),
                                Some(first_at),
                                || {
                                    publisher.resume_with_settings(
                                        resume_ms,
                                        self.pending_settings_cut.clone(),
                                    )
                                },
                                || publisher.withdraw_resume(resume_ms),
                            )?;
                        }
                        Ok(false) => {}
                        Err(cause) => {
                            super::activation::refuse_readiness(cfg, stop, generation, &cause)?
                        }
                    }
                }
            }
        }
        self.finish_shared_resume(active, next_boundary_ms, interval, notes);
        if self.prepare_after_resume {
            if let Some(writer) = active.as_ref() {
                if let Some(first) = media_start(&writer.timing, origin, writer.reserved_start_ms)?
                {
                    // The resumed part's real first frame determines the CFR
                    // plan. Preparing before this fact could encode it twice.
                    if publisher.prepare_previous(first) {
                        self.prepare_after_resume = false;
                    }
                }
            }
        }
        if let Some((command, reply)) = self.sealing.take() {
            match reply.try_recv() {
                Ok(result) => {
                    result.map_err(|_| {
                        error(
                            "The paused recording could not be saved. Check the recording folder.",
                        )
                    })?;
                    self.handle.acknowledge(&command, false);
                }
                Err(TryRecvError::Empty) => self.sealing = Some((command, reply)),
                Err(TryRecvError::Disconnected) => {
                    return Err(error("The paused recording could not be saved."))
                }
            }
        }
        let Some(command) = self.handle.take_command() else {
            return Ok(());
        };
        match command.boundary.kind {
            StreamBoundaryKind::Pause => {
                prepared.take();
                let retired = control
                    .take_writer
                    .as_mut()
                    .ok_or_else(|| error("The screen recorder cannot pause."))?(
                    command.at
                )?;
                control
                    .resume_activation_pending
                    .store(false, Ordering::Release);
                let old = active
                    .take()
                    .ok_or_else(|| error("The screen recording is already paused."))?;
                if self.paused_at.is_some() {
                    // The provisional writer never advanced the durable pause.
                    // Seal the actual writer before acknowledging the recovery.
                    self.resume_waiting = None;
                    self.pending_screen = None;
                    self.changed_on_resume = false;
                    self.finish_refresh(notes);
                    self.pending_settings_cut = None;
                    if retired.encoder.finish().is_err() {
                        notes.push("The unused screen writer could not close cleanly.".into());
                    }
                    drop(old);
                    self.handle.acknowledge(&command, false);
                    return Ok(());
                }
                let end_ms = elapsed_at(start, command.at).max(old.reserved_start_ms);
                let part = retired_part(old, retired, origin, end_ms, command.at)?;
                let reply = submit_pause(publisher, part)?;
                self.paused_at = Some((command.at, end_ms));
                self.sealing = Some((command, reply));
            }
            StreamBoundaryKind::Resume => {
                control
                    .resume_activation_pending
                    .store(true, Ordering::Release);
                let resumed = self.prepare_resume(
                    cfg,
                    control,
                    active,
                    start,
                    origin,
                    settings,
                    command.at,
                    command.boundary.generation,
                    start_control,
                );
                match resumed {
                    Ok(()) => {
                        self.resume_waiting = Some(command.boundary.generation);
                        self.handle.acknowledge(&command, true);
                    }
                    Err(cause) => {
                        // Keep the durable prefix and the closed shared gate.
                        // The registry turns this actual refusal into a sentence.
                        self.handle.refuse(&command, resume_refusal(&cause.cause));
                    }
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_resume(
        &mut self,
        cfg: &CaptureConfig,
        control: &mut LiveWgcControl,
        active: &mut Option<ActiveWriter>,
        start: Instant,
        origin: QpcCaptureOrigin,
        settings: &Settings,
        at: Instant,
        generation: u64,
        _start_control: &mut impl FnMut(
            &Path,
            u64,
            bool,
            Option<&crate::ResumeScreenSelection>,
            Option<SharedPrivateStaging>,
        ) -> Result<(LiveWgcControl, WgcTimingRecorder)>,
    ) -> Result<()> {
        if self.paused_at.is_none() {
            return Err(error("The recording is not paused."));
        }
        let requested = cfg
            .clock
            .as_ref()
            .and_then(|clock| clock.resume_selection(generation));
        let settings_cut = requested
            .as_ref()
            .and_then(|selection| selection.settings_cut.clone());
        let explicit_change = match requested.as_deref().map(|selection| &selection.screen) {
            Some(crate::ResumeScreenSelection::End) => {
                return Err(error(
                    "Screen End requires the camera-only output owner to be admitted first.",
                ));
            }
            Some(crate::ResumeScreenSelection::Keep) | None => false,
            Some(_) => true,
        };
        let changed = explicit_change || self.native_source_changed_without_commit;
        let selection = if explicit_change {
            requested
        } else {
            self.current_screen.clone()
        };
        if let Some(choice) = selection.as_ref().map(|selection| &selection.screen) {
            crate::windows::validate_resume_source(cfg, choice).map_err(|cause| {
                if cause.code == crate::windows_capture_source::WINDOW_MINIMIZED_REASON {
                    error("The selected window is minimized. Restore it and try again.")
                } else {
                    error("The selected screen source is no longer available.")
                }
            })?;
        }
        if !changed && control.source_closed.load(Ordering::Acquire) {
            return Err(error(if self.selected_window(cfg) {
                "The selected window was closed. Choose a screen source while paused, or stop to save the recording."
            } else {
                "The selected display capture ended. Check that the display is connected, choose a screen source while paused, or stop to save the recording."
            }));
        }
        if !changed && control.capture_halted.load(Ordering::Acquire) {
            return Err(error("Screen capture could not restart because its native session ended. Choose a screen source while paused, or stop to save the recording."));
        }
        if selection.is_none() {
            if let Some(id) = cfg.window.as_deref() {
                crate::windows_capture_source::window(
                    id,
                    crate::windows_capture_source::WindowResolution::ReadinessCheck,
                )
                .map_err(|cause| {
                    if cause.code == crate::windows_capture_source::WINDOW_MINIMIZED_REASON {
                        error("The selected window is minimized. Restore it and try again.")
                    } else {
                        error("The selected window is no longer available.")
                    }
                })?;
            } else {
                crate::windows_capture_source::monitor(cfg.monitor, cfg.monitor_id.as_deref())
                    .map_err(|_| {
                        error(
                            "The selected display could not be found. Check that it is connected.",
                        )
                    })?;
            }
        }
        // A different stream may have refused the previous Resume. The screen
        // writer is still ready behind the closed gate and can be reused.
        let reserved = elapsed_at(start, at);
        if active
            .as_ref()
            .is_some_and(|writer| writer.timing.accepted_frames() > 0)
        {
            // A pre-open failure can leave a private frame behind. Retrying
            // must use a new writer, even when reselecting the original source.
            let retired = control
                .take_writer
                .as_mut()
                .ok_or_else(|| error("The unused screen writer could not close."))?(
                at
            )?;
            retired
                .encoder
                .finish()
                .map_err(|_| error("The unused screen writer could not close."))?;
            active.take();
        }
        if active.is_some() {
            control.suspend_picture(changed);
            self.pending_screen = selection;
            self.changed_on_resume = changed;
            self.pending_settings_cut = settings_cut;
            return Ok(());
        }
        let insert = control
            .insert_writer
            .as_mut()
            .ok_or_else(|| error("The screen recorder cannot resume."))?;
        let next = prepare_writer(cfg, settings, start, origin, reserved)
            .map_err(|_| error("The resumed screen writer could not be created. Check the recording folder and try again."))?;
        let PreparedWriter {
            encoder,
            stage,
            timing,
        } = next;
        let inserted = insert(WriterSwap {
            encoder,
            timing: timing.clone(),
        });
        if let Err(failure) = inserted {
            // Native close can wait; it must run after the callback lock left.
            let (_, unused) = *failure;
            drop(unused);
            return Err(error(super::refresh::RESTART_FAILURE));
        }
        *active = Some(ActiveWriter {
            stage: WriterStage::Private(stage),
            timing,
            reserved_start_ms: reserved,
        });
        // The previous WGC callback may still run while the new item starts.
        // It must not supply the first picture of this changed segment.
        control.suspend_picture(changed);
        self.pending_screen = selection;
        self.changed_on_resume = changed;
        self.pending_settings_cut = settings_cut;
        Ok(())
    }

    fn finish_refresh(&mut self, notes: &mut Vec<String>) {
        if let Some(pending) = self.awaiting_shared_gate.take() {
            pending.finish(notes);
        }
    }

    fn finish_shared_resume(
        &mut self,
        active: &mut Option<ActiveWriter>,
        next_boundary_ms: &mut u64,
        interval: u64,
        notes: &mut Vec<String>,
    ) {
        let Some(pending) = &self.awaiting_shared_gate else {
            return;
        };
        let (generation, resume_ms, first_at) = pending.edge;
        if self.gate.last_recording_started_at() == Some(first_at) {
            let (_, pause_ms) = self.paused_at.expect("resume has a pause");
            self.paused_at = None;
            self.pending_settings_cut = None;
            self.paused_ms = self
                .paused_ms
                .saturating_add(resume_ms.saturating_sub(pause_ms));
            active
                .as_mut()
                .expect("activated screen writer")
                .reserved_start_ms = resume_ms;
            *next_boundary_ms = resume_ms.saturating_add(interval);
            self.prepare_after_resume = true;
            self.finish_refresh(notes);
            if self.changed_on_resume {
                self.current_screen = self.pending_screen.take();
            }
            self.pending_screen = None;
            self.changed_on_resume = false;
            self.native_source_changed_without_commit = false;
        } else if self.gate.is_terminal()
            || self
                .gate
                .resume_activation_status()
                .is_some_and(|status| status.generation == generation && status.failure.is_some())
        {
            self.finish_refresh(notes);
            self.pending_screen = None;
            self.changed_on_resume = false;
            self.pending_settings_cut = None;
        }
    }

    fn selected_window(&self, cfg: &CaptureConfig) -> bool {
        match self
            .pending_screen
            .as_ref()
            .or(self.current_screen.as_ref())
            .map(|selection| &selection.screen)
        {
            Some(crate::ResumeScreenSelection::Window { .. }) => true,
            Some(crate::ResumeScreenSelection::Keep) | None => cfg.window.is_some(),
            Some(_) => false,
        }
    }
}

fn submit_pause(
    publisher: &BackgroundWindowsPublisher,
    mut part: RetiredPart,
) -> Result<Receiver<Result<()>>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match publisher.try_pause(part) {
            Ok(reply) => return Ok(reply),
            Err((failure, returned)) => {
                if failure.cause == "Windows checkpoint writer queue is full"
                    && Instant::now() < deadline
                {
                    // Control messages and a just-retired part share one bounded
                    // queue. The callback is detached and the gate is closed.
                    part = *returned;
                    thread::sleep(Duration::from_millis(5));
                } else {
                    let _ = (returned.close_writer)();
                    return Err(failure);
                }
            }
        }
    }
}

pub(super) fn retired_part(
    old: ActiveWriter,
    retired: crate::windows_writer_rotation::RetiredWriter,
    origin: QpcCaptureOrigin,
    end_ms: u64,
    boundary_at: Instant,
) -> Result<RetiredPart> {
    let media_start_ms = media_start(&old.timing, origin, old.reserved_start_ms)?;
    let timing = retired.timing.clone();
    Ok(RetiredPart {
        stage: old.stage,
        reserved_start_ms: old.reserved_start_ms,
        media_start_ms,
        end_ms,
        boundary_at,
        next_start_ms: None,
        next_media_start: None,
        timing: retired.timing,
        close_writer: Box::new(move || {
            let finished = retired.encoder.finish_after_control_stop(boundary_at);
            timing.encoder_finished(Instant::now(), finished.is_ok());
            if let Ok(Some(held_ms)) = &finished {
                timing.held_pixel_duration(*held_ms);
            }
            finished
                .map(|_| ())
                .map_err(|_| error("The screen writer could not seal its part."))
        }),
    })
}
