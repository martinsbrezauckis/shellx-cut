//! Publish one closed consumer before acknowledging its exact pause boundary.

use super::pause::{millis, SegmentGate, WaylandPause};
use crate::checkpoint::Checkpoints;
use crate::cursor_correlation::PipewireCursorCapture;
use crate::linux_runtime::cap_err;
use crate::StreamBoundaryKind;
use record_core::Result;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub(super) struct Sealed<'a> {
    pub result: std::result::Result<PipewireCursorCapture, String>,
    pub checkpoint: (u64, PathBuf),
    pub path: &'a Path,
    pub prepared: bool,
    pub stopped: bool,
    pub prior_end_ms: u64,
    pub origin: Instant,
    pub limit_ms: u64,
}

pub(super) fn publish(
    request: Sealed<'_>,
    owner: &mut Checkpoints,
    control: &WaylandPause,
    cursor: &mut Option<PipewireCursorCapture>,
) -> Result<u64> {
    let pause_command = control
        .command()
        .filter(|command| command.kind == StreamBoundaryKind::Pause);
    publish_part(request, owner, Some(control), cursor, pause_command).map_err(|error| {
        if pause_command.is_some() {
            cap_err(
                "save paused screen",
                "The paused recording could not be saved. Check the recording folder.",
            )
        } else {
            error
        }
    })
}

pub(super) fn publish_rolling(
    request: Sealed<'_>,
    owner: &mut Checkpoints,
    cursor: &mut Option<PipewireCursorCapture>,
) -> Result<u64> {
    publish_part(request, owner, None, cursor, None)
}

fn publish_part(
    request: Sealed<'_>,
    owner: &mut Checkpoints,
    control: Option<&WaylandPause>,
    cursor: &mut Option<PipewireCursorCapture>,
    pause_command: Option<super::pause::Command>,
) -> Result<u64> {
    let mut captured = request
        .result
        .map_err(|error| cap_err("capture screen", error))?;
    let ended_ms = control.map_or(captured.capture_end_ms, |control| {
        control.sealed_end_ms(
            request.origin,
            captured.capture_end_ms,
            request
                .limit_ms
                .saturating_add(owner.pause_spans().total_paused_ms()),
        )
    });
    captured.capture_end_ms = ended_ms;
    if let Some(last) = captured.segments.last_mut() {
        last.end_ms = ended_ms;
    }
    let empty = captured.segments.is_empty();
    let (sequence, staging) = request.checkpoint;
    if empty {
        // Zero accepted pixels is a native fact; discard the encoder's
        // empty container before P0 checks its empty-stage proof.
        if request.path.exists() {
            std::fs::remove_file(request.path)
                .map_err(|error| cap_err("remove empty screen stage", error))?;
        }
        let held = super::empty::seal(
            owner,
            super::empty::EmptyScreen {
                sequence,
                staging: &staging,
                encoder_path: request.path,
                origin: request.origin,
                end_ms: ended_ms,
                prior_end_ms: request.prior_end_ms,
                pause: pause_command,
                stopped: request.stopped,
                has_prefix: cursor.is_some(),
            },
        )?;
        if let Some(held) = held {
            super::tail::append_held(cursor, held);
        }
    } else {
        if request.prepared {
            record_recovery::publish_new_synced(request.path, &staging)
                .map_err(|error| cap_err("seal resumed screen stage", error))?;
        }
        owner.publish(
            sequence,
            &staging,
            record_recovery::CheckpointFacts {
                start_ms: captured.capture_start_ms,
                end_ms: ended_ms,
                event_offset_ms: captured.capture_start_ms,
                audio_offset_ms: None,
            },
        )?;
        super::tail::append_cursor(cursor, captured)?;
        if let Some(command) = pause_command {
            owner.pause_start(millis(request.origin, command.at))?;
        }
    }

    if let (Some(control), Some(command)) = (control, pause_command) {
        control.seal_pause(command.generation);
    }
    Ok(ended_ms)
}

/// No accepted pixel is a native fact; the real recovery Pause determines its end.
pub(super) fn empty_capture(
    control: &WaylandPause,
    origin: Instant,
    start_ms: u64,
    limit_ms: u64,
) -> PipewireCursorCapture {
    PipewireCursorCapture {
        metadata: Vec::new(),
        invalidations: Vec::new(),
        segments: Vec::new(),
        frame_width: 0,
        frame_height: 0,
        capture_start_ms: start_ms,
        capture_end_ms: control.end_ms(origin, Instant::now(), limit_ms),
    }
}

/// Discard a cancelled/unopened preparation without changing the prior prefix.
pub(super) fn finish_unopened_resume(
    control: &WaylandPause,
    _gate: &SegmentGate,
    generation: u64,
    _stopped_before_commit: bool,
) -> Result<()> {
    control.refuse_resume(generation);
    Ok(())
}
