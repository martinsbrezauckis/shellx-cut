//! Only the checkpoint owner can activate a private resumed consumer.

use super::pause::SegmentGate;
use crate::CaptureClock;
use std::time::Instant;

pub(crate) fn commit_first_frame(
    gate: &SegmentGate,
    clock: &CaptureClock,
    commit: impl FnOnce(Instant) -> Result<(), String>,
) -> Result<bool, String> {
    let Some(at) = gate.first_frame_at() else {
        return Ok(false);
    };
    let generation = gate.resume_generation.expect("resumed consumer generation");
    if !clock.note_screen_resume_frame(generation, at)? {
        return Ok(false);
    }
    clock.commit_screen_resume_at(generation, at, || commit(at))?;
    Ok(true)
}
