//! Only the checkpoint owner can activate a private resumed consumer.

use super::pause::SegmentGate;
use crate::CaptureClock;
use std::time::Instant;

/// Where one resumed consumer's journal commit stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FirstFrame {
    Waiting,
    Admitted,
    /// Stop won while the append ran: the part is never published.
    ClosedByStop,
}

/// `commit` journals the part through the shared gate and says whether the
/// gate admitted it.
pub(crate) fn commit_first_frame(
    gate: &SegmentGate,
    clock: &CaptureClock,
    commit: impl FnOnce(u64, Instant) -> Result<bool, String>,
) -> Result<FirstFrame, String> {
    let Some(at) = gate.first_frame_at() else {
        return Ok(FirstFrame::Waiting);
    };
    let generation = gate.resume_generation.expect("resumed consumer generation");
    if !clock.note_screen_resume_frame(generation, at)? {
        return Ok(FirstFrame::Waiting);
    }
    Ok(if commit(generation, at)? {
        FirstFrame::Admitted
    } else {
        FirstFrame::ClosedByStop
    })
}

/// The owner's verdict on the held first picture: written only after a durable,
/// admitted Resume edge; dropped when Stop won or the append failed.
pub(crate) fn settle_first_picture(gate: &SegmentGate, outcome: &Result<FirstFrame, String>) {
    match outcome {
        Ok(FirstFrame::Admitted) => gate.release_first_picture(),
        Ok(FirstFrame::ClosedByStop) | Err(_) => gate.discard_first_picture(),
        Ok(FirstFrame::Waiting) => {}
    }
}
