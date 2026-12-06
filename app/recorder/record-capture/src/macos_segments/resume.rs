//! A paused take holds its stream open; only a ready writer can resume it.

use super::resume_source::discard_prepared;
use super::types::Resumed;
use super::*;
use crate::StreamBoundaryKind;
use pause::PauseControl;

#[allow(clippy::too_many_arguments)]
pub(super) fn wait(
    control: &PauseControl,
    stream: &mut SCStream,
    stream_admission: &mut StreamAdmission,
    region_mode: &mut Option<crate::macos_region_mode::RegionModeGuard>,
    region_terminal: &crate::macos_region_terminal::RegionTerminalSink,
    input_source_change: &crate::macos_input::SourceInputChange,
    writer: &ScreenWriter,
    size: (u32, u32, u32),
    cfg: &mut CaptureConfig,
    start: Instant,
    pause_at: Instant,
    stop: &Arc<AtomicBool>,
    source: &Arc<super::SourceStatus>,
    checkpoints: &mut Checkpoints,
    fresh_frame: &mut super::fresh::FreshFrame,
    on_tick: &mut dyn FnMut(),
    notes: &mut Vec<String>,
) -> Result<Option<Resumed>> {
    let clock = cfg
        .clock
        .clone()
        .unwrap_or_default()
        .with_resume_activation_stream(crate::RecordingStream::ScreenVideo);
    let mut prepared: Option<record_recovery::PrivateStaging> = None;
    let mut prepared_generation = None;
    let mut requested_frame = None;
    let mut target_check = super::target::TargetCheck::default();
    let mut retired: Option<super::resume_source::RetiredSource> = None;
    loop {
        on_tick();
        for crate::pause_gate::CameraOnlyEdge::Pause(at) in control.gate.take_camera_only_edges() {
            checkpoints.pause_start(elapsed_ms(start, at))?;
        }
        camera_only_journal(&control.gate, checkpoints, start, &clock);
        if stop.load(Ordering::Acquire) {
            break;
        }
        if prepared.is_some() {
            if let Some(opened) = control
                .gate
                .screen_active_since()
                .filter(|at| *at > pause_at)
            {
                if requested_frame != Some(opened) {
                    requested_frame = Some(opened);
                    fresh_frame.request(opened);
                }
                fresh_frame.poll(notes);
                source.check_writer(writer, Some(&clock)).map_err(|_| {
                    finish_error(
                        "write resumed screen sample",
                        "The resumed screen picture could not be saved.",
                    )
                })?;
                if let (Some(generation), Some(first_at)) = (
                    source.activation_generation(&clock),
                    writer.first_picture_at(),
                ) {
                    if prepared_generation != Some(generation) {
                        continue;
                    }
                    match clock.note_screen_resume_frame(generation, first_at) {
                        Ok(true) => {}
                        Ok(false) => {
                            thread::sleep(Duration::from_millis(5));
                            continue;
                        }
                        Err(reason) => {
                            source.fail_activation(&clock, generation, Instant::now(), reason);
                            continue;
                        }
                    }
                    let at_ms = elapsed_ms(start, first_at);
                    let settings_cut = clock
                        .resume_selection(generation)
                        .and_then(|selection| selection.settings_cut.clone());
                    let outcome = source.commit_resume(&clock, generation, first_at, || {
                        checkpoints
                            .resume_segment_with_settings(at_ms, false, settings_cut)
                            .map_err(|cause| cause.cause)
                    });
                    let settled =
                        outcome.map(|outcome| checkpoints.settle_screen_resume(outcome, at_ms));
                    // The held first picture enters the private file only after
                    // a durable, admitted Resume edge.
                    settle_held_picture(writer, &settled);
                    match settled {
                        // Stop won while the write ran: the Stop check above
                        // discards the private writer; nothing is published.
                        Ok(None) => continue,
                        Ok(Some(segment)) => {
                            input_source_change
                                .confirm_cut(checkpoints.pause_spans().compact(at_ms));
                            if let Some(previous) = retired.take() {
                                previous.commit();
                            }
                            return Ok(Some(Resumed {
                                stage: prepared.take().expect("private screen writer"),
                                segment,
                                at_ms,
                            }));
                        }
                        Err(reason) => {
                            source.fail_activation(&clock, generation, Instant::now(), reason);
                        }
                    }
                }
            }
        }
        if let Some(command) = control.screen.take() {
            if command.boundary.kind != StreamBoundaryKind::Resume {
                // A failed provisional activation has a real Pause command.
                // Close its private writer without ending the original pause.
                if let Some(stage) = prepared.take() {
                    discard_prepared(writer, command.at)?;
                    drop(stage);
                }
                if let Some(previous) = retired.take() {
                    previous.restore(
                        stream,
                        stream_admission,
                        region_mode,
                        cfg,
                        fresh_frame,
                        input_source_change,
                        source,
                    );
                }
                prepared_generation = None;
                source.end_resume();
                control.screen.reply(&command, false);
                continue;
            }
            if let Some(stage) = prepared.take() {
                discard_prepared(writer, command.at)?;
                drop(stage);
            }
            if let Some(previous) = retired.take() {
                previous.restore(
                    stream,
                    stream_admission,
                    region_mode,
                    cfg,
                    fresh_frame,
                    input_source_change,
                    source,
                );
            }
            prepared_generation = None;
            let attempt = (|| {
                let selection = cfg
                    .clock
                    .as_ref()
                    .and_then(|clock| clock.resume_selection(command.boundary.generation));
                let replacement_requested = selection.as_deref().is_some_and(|plan| {
                    matches!(
                        &plan.screen,
                        crate::ResumeScreenSelection::Display { .. }
                            | crate::ResumeScreenSelection::Window { .. }
                            | crate::ResumeScreenSelection::Region { .. }
                    )
                });
                if !source.begin_resume(replacement_requested) {
                    return Err(source.refusal_reason());
                }
                let stage =
                    private_stage(cfg.checkpoint.as_ref().expect("pause requires checkpoints"))
                        .map_err(|_| "The resumed screen writer could not be created. Check the recording folder and try again.".to_owned())?;
                let native = NativeSegment::new(stage.path(), size.0, size.1, size.2)
                    .map_err(|_| "The screen writer could not start.".to_owned())?;
                let replacement = match selection.as_deref().map(|plan| &plan.screen) {
                    None | Some(crate::ResumeScreenSelection::Keep) => {
                        if region_mode
                            .as_ref()
                            .is_some_and(|mode| !mode.prestart_current())
                        {
                            return Err("the recorded area changed while paused".into());
                        }
                        target_check.verify(
                            cfg.window.as_deref(),
                            cfg.monitor_id.as_deref(),
                            stop,
                        )?;
                        None
                    }
                    Some(crate::ResumeScreenSelection::End) => {
                        return Err("the screen cannot end until the remaining camera and sound streams are admitted".into());
                    }
                    Some(choice) => {
                        let (candidate_cfg, target) =
                            crate::macos_capture_target::prepare_resume_target(
                                cfg,
                                choice,
                                (size.0, size.1),
                                size.2,
                            )
                            .map_err(|_| {
                                "The selected screen source could not be prepared.".to_owned()
                            })?
                            .ok_or_else(|| {
                                "the selected screen source was not prepared".to_string()
                            })?;
                        target_check.verify(
                            candidate_cfg.window.as_deref(),
                            candidate_cfg.monitor_id.as_deref(),
                            stop,
                        )?;
                        let (filter, _, _, _, configuration, _, clicks, _, mode) = target;
                        let candidate_region = mode.map(|mode| {
                            crate::macos_region_mode::RegionModeGuard::new(
                                mode,
                                stop.clone(),
                                writer.clone(),
                                region_terminal.clone(),
                            )
                            .with_pause_gate(Some(control.gate.clone()))
                        });
                        if candidate_region
                            .as_ref()
                            .is_some_and(|guard| !guard.prestart_current())
                        {
                            return Err(
                                "the selected display changed before ScreenCaptureKit started"
                                    .into(),
                            );
                        }
                        let candidate_epoch = candidate_cfg
                            .source_lifecycle
                            .as_ref()
                            .map(|lifecycle| {
                                lifecycle.prepare_replacement().ok_or_else(|| {
                                    "the recording ended before the new source was admitted"
                                        .to_string()
                                })
                            })
                            .transpose()?;
                        let candidate_admission = Arc::new(std::sync::RwLock::new(false));
                        let callbacks = super::stream_callbacks(
                            &candidate_cfg,
                            stop,
                            source,
                            &clicks,
                            candidate_region.as_ref().map(|_| region_terminal.clone()),
                            candidate_admission.clone(),
                            candidate_epoch,
                        );
                        let mut candidate =
                            SCStream::new_with_delegate(&filter, &configuration, callbacks);
                        crate::macos_readiness::attach_screen_writer_observer_with_clock(
                            &mut candidate,
                            candidate_cfg.readiness.clone(),
                            None,
                            clicks,
                            candidate_region.clone(),
                            writer.clone(),
                            candidate_cfg.clock.clone(),
                            source.clone(),
                            candidate_admission.clone(),
                        )
                        .map_err(str::to_owned)?;
                        candidate
                            .start_capture()
                            .map_err(|_| "The selected screen could not restart.".to_owned())?;
                        Some((
                            candidate,
                            candidate_admission,
                            candidate_region,
                            filter,
                            configuration,
                            candidate_cfg,
                            candidate_epoch,
                        ))
                    }
                };
                if stop.load(Ordering::Acquire) || control.gate.is_terminal() {
                    if let Some((candidate, ..)) = replacement.as_ref() {
                        let _ = candidate.stop_capture();
                    }
                    return Err("the recording is ending".into());
                }
                if writer.install_after_pause(native, command.at).is_err() {
                    if let Some((candidate, ..)) = replacement.as_ref() {
                        let _ = candidate.stop_capture();
                    }
                    return Err("The screen writer could not restart.".into());
                }
                if let Some((
                    candidate,
                    candidate_admission,
                    candidate_region,
                    filter,
                    configuration,
                    candidate_cfg,
                    candidate_epoch,
                )) = replacement
                {
                    let old_fresh = match fresh_frame.replace_target(
                        filter,
                        configuration,
                        candidate_region.clone(),
                    ) {
                        Ok(previous) => previous,
                        Err(reason) => {
                            let _ = candidate.stop_capture();
                            discard_prepared(writer, command.at).map_err(|_| {
                                "The unused screen writer could not close.".to_owned()
                            })?;
                            return Err(reason);
                        }
                    };
                    // Existing callbacks finish before retirement. Once the
                    // new source is active, no old pixel or close event can
                    // belong to this Resume generation.
                    *stream_admission
                        .write()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = false;
                    let old_live = source.live.load(Ordering::Acquire);
                    let old_failure = (!old_live).then(|| source.refusal_reason());
                    let old = std::mem::replace(stream, candidate);
                    let old_admission = std::mem::replace(stream_admission, candidate_admission);
                    let old_region = std::mem::replace(region_mode, candidate_region);
                    let old_cfg = std::mem::replace(cfg, candidate_cfg);
                    retired = Some(super::resume_source::RetiredSource::new(
                        old,
                        old_admission,
                        old_region,
                        old_cfg,
                        old_fresh,
                        old_live,
                        old_failure,
                    ));
                    input_source_change.retire_original_window();
                    source.replacement_started(
                        cfg.source_lifecycle.clone(),
                        candidate_epoch,
                        cfg.window.is_some(),
                    );
                    *stream_admission
                        .write()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
                }
                if let Some(preview) = cfg.active_preview.as_ref() {
                    preview.begin_segment();
                }
                Ok(stage)
            })();
            match attempt {
                Ok(stage) => {
                    prepared = Some(stage);
                    prepared_generation = Some(command.boundary.generation);
                    control.screen.reply(&command, false);
                }
                Err(reason) => {
                    source.end_resume();
                    notes.push(super::pause::resume_refusal_message(&reason));
                    control.screen.refuse(&command, reason);
                }
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    if prepared.is_some() {
        discard_prepared(writer, Instant::now())?;
    }
    if let Some(previous) = retired.take() {
        previous.commit();
    }
    source.end_resume();
    if !source.live.load(Ordering::Acquire) {
        notes.push("The screen source closed. The recording before it closed was saved.".into());
    }
    Ok(None)
}

/// The owner's verdict on the held first picture: kept after an admitted Resume,
/// dropped when Stop won or the append failed.
pub(crate) fn settle_held_picture<T>(
    writer: &ScreenWriter,
    settled: &std::result::Result<Option<T>, String>,
) {
    match settled {
        Ok(Some(_)) => writer.release_resume_picture(),
        Ok(None) | Err(_) => writer.discard_resume_picture(),
    }
}

/// Journal the shared gate's camera-only steps on the screen owner: a Resume
/// reserves the cut, and one that Stop closed is taken back.
pub(crate) fn camera_only_journal(
    gate: &crate::PauseGate,
    checkpoints: &mut Checkpoints,
    start: Instant,
    clock: &crate::CaptureClock,
) -> bool {
    gate.service_camera_only_resume(|step| checkpoints.camera_only_step(step, start, clock))
}

fn elapsed_ms(start: Instant, at: Instant) -> u64 {
    u64::try_from(at.saturating_duration_since(start).as_millis()).unwrap_or(u64::MAX)
}
