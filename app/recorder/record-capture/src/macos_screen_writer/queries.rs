//! Read-only questions asked of a screen writer: its active-time deadline,
//! the pictures it has admitted and the window of frames it holds.

use std::time::Instant;

use super::{sxc_screen_writer_sample_pts_ns, FrameWindow, ScreenWriter};

impl ScreenWriter {
    /// Configure an active-time limit before the capture stream begins.
    pub(crate) fn set_recording_limit_ms(&self, duration_ms: Option<u64>) {
        self.lock().remaining_limit_ns =
            duration_ms.map(|ms| i64::try_from(ms.saturating_mul(1_000_000)).unwrap_or(i64::MAX));
    }

    /// Deadline on the capture clock. A pending Resume has no active deadline
    /// until the screen publishes its first new picture.
    pub(crate) fn recording_deadline(&self) -> Option<Instant> {
        let state = self.lock();
        let ns = u64::try_from(state.remaining_limit_ns?).ok()?;
        state
            .limit_anchor()?
            .checked_add(std::time::Duration::from_nanos(ns))
    }

    /// The first picture of the current writer, written or still held.
    pub(crate) fn first_picture_at(&self) -> Option<Instant> {
        let state = self.lock();
        let pts = state.first_pts_ns.or_else(|| {
            state
                .held_resume_picture
                .as_ref()
                .map(|sample| unsafe { sxc_screen_writer_sample_pts_ns(sample.as_ptr()) })
        })?;
        state.sample_instant(pts)
    }

    pub(crate) fn window(&self) -> Result<FrameWindow, String> {
        let mut state = self.lock();
        state.flush_startup();
        state.check()?;
        Ok(state.window())
    }
}
