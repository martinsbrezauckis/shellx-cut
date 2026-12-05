//! Seal an exact Pause or Stop edge that arrives while a checkpoint is publishing.

use super::pause::{millis, WaylandPause};
use crate::checkpoint::Checkpoints;
use crate::cursor_correlation::{CaptureSegment, PipewireCursorCapture};
use crate::linux_runtime::cap_err;
use crate::StreamBoundaryKind;
use record_core::Result;
use std::time::Instant;

/// A late boundary has no encoder of its own. Preserve its active interval with
/// the last verified picture before acknowledging a Pause to the coordinator.
pub(super) fn seal_late_boundary(
    owner: &mut Checkpoints,
    control: &WaylandPause,
    origin: Instant,
    limit_ms: u64,
    last_end: &mut u64,
    cursor: &mut Option<PipewireCursorCapture>,
) -> Result<()> {
    if owner.pause_spans().open_start_ms().is_some() {
        return Ok(());
    }

    let pause = control
        .command()
        .filter(|command| command.kind == StreamBoundaryKind::Pause);
    // Both the coordinator's closed edge and the command timestamp are exact.
    // Without either, elapsed publication time is not evidence of recording.
    let edge = pause
        .map(|command| command.at)
        .or_else(|| control.gate.closed_at());
    if let Some(edge) = edge {
        let full_end = limit_ms.saturating_add(owner.pause_spans().total_paused_ms());
        let end_ms = millis(origin, edge).min(full_end);
        let start_ms = (*last_end).max(
            owner
                .pause_spans()
                .spans()
                .last()
                .map_or(0, |span| span.end_ms),
        );
        if end_ms > start_ms {
            let captured = cursor.as_mut().ok_or_else(|| {
                cap_err(
                    "seal screen boundary",
                    "The screen supplied no picture before it stopped. Start a new recording.",
                )
            })?;
            let (sequence, staging) = owner.begin(start_ms)?;
            owner.publish_held_frame(
                sequence,
                &staging,
                record_recovery::CheckpointFacts {
                    start_ms,
                    end_ms,
                    event_offset_ms: start_ms,
                    audio_offset_ms: None,
                },
            )?;
            captured.segments.push(CaptureSegment { start_ms, end_ms });
            captured.capture_end_ms = captured.capture_end_ms.max(end_ms);
            *last_end = end_ms;
        }
    }

    if let Some(command) = pause {
        if cursor.is_none() {
            return Err(cap_err(
                "pause screen",
                "The screen supplied no picture before it paused. Start a new recording.",
            ));
        }
        owner.pause_start(millis(origin, command.at))?;
        control.seal_pause(command.generation);
    }
    Ok(())
}

pub(super) fn append_cursor(
    accumulated: &mut Option<PipewireCursorCapture>,
    captured: PipewireCursorCapture,
) -> Result<()> {
    match accumulated {
        Some(all)
            if all.frame_width == captured.frame_width
                && all.frame_height == captured.frame_height =>
        {
            all.metadata.extend(captured.metadata);
            all.invalidations.extend(captured.invalidations);
            all.segments.extend(captured.segments);
            all.capture_start_ms = all.capture_start_ms.min(captured.capture_start_ms);
            all.capture_end_ms = all.capture_end_ms.max(captured.capture_end_ms);
        }
        Some(_) => {
            return Err(cap_err(
                "continue screen recording",
                "The shared screen changed size. Stop and start a new recording.",
            ))
        }
        None => *accumulated = Some(captured),
    }
    Ok(())
}

pub(super) fn append_held(cursor: &mut Option<PipewireCursorCapture>, held: CaptureSegment) {
    if let Some(cursor) = cursor.as_mut() {
        cursor.capture_end_ms = cursor.capture_end_ms.max(held.end_ms);
        cursor.segments.push(held);
    }
}
