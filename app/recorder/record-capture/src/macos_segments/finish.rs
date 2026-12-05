//! Stop during a pause has no open video writer and no active-time tail.
use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn paused(
    cfg: &CaptureConfig,
    stream: &SCStream,
    writer: &ScreenWriter,
    sys_tap: &mut Option<SystemAudioTap>,
    input: InputListener,
    checkpoints: &Option<Checkpoints>,
    capture_end_ms: u64,
    clear_preview: &mut dyn FnMut(),
    prepare: PrepareWorker,
    spool: SystemAudioSpool,
    mut notes: Vec<String>,
) -> Result<SegmentsDone> {
    if let Some(lifecycle) = cfg.source_lifecycle.as_ref() {
        lifecycle.expect_terminal_close();
    }
    clear_preview();
    let mut stop_error = None;
    let stopped_system_audio = stop_audio_at_video_boundary(
        || {
            stop_error = stream.stop_capture().err();
        },
        sys_tap,
        SystemAudioTap::finish,
    );
    crate::release_system_audio_lease(cfg);
    if let Some(error) = stop_error {
        notes.push(paused_stop_warning(&error).into());
    }
    writer
        .drain()
        .map_err(|e| finish_error("drain paused screen samples", e))?;
    let gate = cfg.clock.as_ref().and_then(crate::CaptureClock::pause_gate);
    let shared_stop_ms = gate.map(|gate| gate.logical_elapsed_ms_at(Instant::now()));
    let duration_ms = match shared_stop_ms {
        Some(duration_ms) if gate.is_some_and(|gate| gate.screen_is_retired()) => duration_ms,
        _ => compact_end(checkpoints, capture_end_ms, shared_stop_ms),
    };
    let sealed_input = input.seal(duration_ms)?;
    prepare.finish(checkpoints.as_ref().map(Checkpoints::published));
    Ok(SegmentsDone {
        duration_ms,
        sealed_input,
        stopped_system_audio,
        spool,
        notes,
    })
}

pub(super) fn paused_stop_warning(_error: impl std::fmt::Display) -> &'static str {
    "The paused screen stream could not close cleanly."
}

pub(super) fn active(
    cfg: &CaptureConfig,
    stream: &SCStream,
    writer: &ScreenWriter,
    sys_tap: &mut Option<SystemAudioTap>,
    stop: &AtomicBool,
    clear_preview: &mut dyn FnMut(),
) -> Result<Option<SystemAudioResult>> {
    if let Some(lifecycle) = cfg.source_lifecycle.as_ref() {
        lifecycle.expect_terminal_close();
    }
    let now = Instant::now();
    // Publishing the preceding part can delay this worker past the limit.
    // Admission already enforces this exact active-time deadline in the writer.
    let pressed = writer.recording_deadline().map_or(now, |end| now.min(end));
    cfg.clock
        .clone()
        .unwrap_or_default()
        .stop_capture_at(stop, pressed);
    writer.request_stop_at(pressed);
    clear_preview();

    let mut stop_error = None;
    let sound = stop_audio_at_video_boundary(
        || {
            stop_error = stream.stop_capture().err();
        },
        sys_tap,
        SystemAudioTap::finish,
    );
    crate::release_system_audio_lease(cfg);
    if let Some(error) = stop_error {
        return Err(finish_error("stop screen capture", error));
    }
    writer
        .drain()
        .map_err(|e| finish_error("drain screen samples", e))?;
    Ok(sound)
}

/// An encoder or publication error must stop every capture-side producer too.
pub(super) struct StopOnError<'a> {
    pub(super) stream: &'a mut SCStream,
    pub(super) stop: &'a AtomicBool,
    pub(super) clock: crate::CaptureClock,
    pub(super) armed: bool,
}
impl Drop for StopOnError<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.clock.stop_capture_at(self.stop, Instant::now());
            let _ = self.stream.stop_capture();
        }
    }
}

pub(super) fn spool_new_sound(tap: Option<&SystemAudioTap>, spool: &mut SystemAudioSpool) {
    let Some(new) = tap.and_then(SystemAudioTap::copy_new) else {
        return;
    };
    if let Some(samples) = new.samples.as_ref() {
        spool.append(
            samples.as_slice(),
            new.channels,
            new.rate,
            new.first_packet_offset_ms,
            new.gaps.as_ref(),
        );
    }
}
