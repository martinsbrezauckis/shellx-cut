//! A screen or camera-only Resume is journaled before the shared gate admits
//! it. Stop can win in between; the journal then takes the Resume back, so no
//! part and no recorded time exists after the pause.

use std::path::PathBuf;
use std::time::Instant;

use record_core::Result;

use super::pause::pause_storage_error;
use super::Checkpoints;
use crate::pause_gate::CameraOnlyJournal;
use crate::{CaptureClock, ResumeCommit};

#[cfg(test)]
thread_local! {
    /// Test stand-in for a stalled drive: runs while the screen append is due.
    pub(crate) static BEFORE_SCREEN_APPEND: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Test stand-in for a stalled drive: runs when the take-back append is due.
    pub(crate) static BEFORE_TAKE_BACK: std::cell::RefCell<Option<Box<dyn FnOnce() + Send>>> =
        const { std::cell::RefCell::new(None) };
}

/// Run the armed stalled-drive hook, if any (owners that append directly).
#[cfg(test)]
pub(crate) fn stall_before_screen_append() {
    if let Some(stalled) = BEFORE_SCREEN_APPEND.with(|hook| hook.borrow_mut().take()) {
        stalled();
    }
}

/// How long the owner waits for the take-back append. After it the owner
/// stays write-blocked and the save ends at the pause.
pub(crate) const TAKE_BACK_DEADLINE: std::time::Duration = std::time::Duration::from_secs(2);

impl Checkpoints {
    /// Pause again at the instant of a Resume the gate never admitted.
    ///
    /// If this append fails or stalls, the journal keeps its "pause ended" and
    /// an unpublished open part. A failed append leaves the owner
    /// `write_blocked` (`ManifestOwner::withdraw_resume`), so that part can
    /// never be published; the take is then saved only up to the pause, from
    /// the checkpoints published before it. A stalled append blocks only this
    /// owner for at most `TAKE_BACK_DEADLINE`: the append runs on a helper
    /// thread and, once the deadline passes, the part stays blocked and the
    /// save completes with the take ending at the pause.
    pub(crate) fn withdraw_resume(&mut self, at_ms: u64) -> Result<()> {
        #[cfg(test)]
        let before_write: Box<dyn FnOnce() + Send> = BEFORE_TAKE_BACK
            .with(|hook| hook.borrow_mut().take())
            .unwrap_or_else(|| Box::new(|| {}));
        #[cfg(not(test))]
        let before_write = || {};
        self.owner
            .withdraw_resume_within(at_ms, TAKE_BACK_DEADLINE, before_write)
            .map_err(|cause| {
                pause_storage_error("The paused recording could not be saved.", cause)
            })?;
        self.next = self.owner.manifest().next_sequence();
        Ok(())
    }

    /// Reserve the resumed screen part through the shared gate. `None`: Stop
    /// won while the append ran, and nothing may be published for this part.
    // The Windows owner journals through its publication thread and the macOS
    // owner through its source status instead.
    #[cfg_attr(
        any(all(windows, feature = "capture-windows"), target_os = "macos"),
        allow(dead_code)
    )]
    pub(crate) fn commit_screen_resume(
        &mut self,
        clock: &CaptureClock,
        generation: u64,
        first_frame_at: Instant,
        at_ms: u64,
        settings_cut: Option<record_recovery::SettingsCut>,
    ) -> std::result::Result<Option<(u64, PathBuf)>, String> {
        let outcome = clock.commit_screen_resume_at(generation, first_frame_at, || {
            #[cfg(test)]
            stall_before_screen_append();
            self.resume_segment_with_settings(at_ms, false, settings_cut)
                .map_err(|error| error.cause)
        })?;
        Ok(self.settle_screen_resume(outcome, at_ms))
    }

    /// Keep a reserved part only if the gate admitted it. After Stop the
    /// journal takes the Resume back and the part is never published.
    #[cfg_attr(all(windows, feature = "capture-windows"), allow(dead_code))]
    pub(crate) fn settle_screen_resume<T>(
        &mut self,
        outcome: ResumeCommit<T>,
        at_ms: u64,
    ) -> Option<T> {
        match outcome {
            ResumeCommit::Admitted(part) => Some(part),
            ResumeCommit::ClosedByStop(_) => {
                // A journal that cannot take the part back refuses all further
                // writes, so the part still cannot be published.
                let _ = self.withdraw_resume(at_ms);
                None
            }
        }
    }

    /// One camera-only journal step of the shared gate, on the screen owner.
    // The Windows owner journals through its publication thread instead.
    #[cfg_attr(all(windows, feature = "capture-windows"), allow(dead_code))]
    pub(crate) fn camera_only_step(
        &mut self,
        step: CameraOnlyJournal,
        origin: Instant,
        clock: &CaptureClock,
    ) -> std::result::Result<(), String> {
        let millis = |at: Instant| {
            u64::try_from(at.saturating_duration_since(origin).as_millis()).unwrap_or(u64::MAX)
        };
        match step {
            CameraOnlyJournal::Commit { generation, at } => {
                #[cfg(test)]
                stall_before_screen_append();
                let settings_cut = clock
                    .resume_selection(generation)
                    .and_then(|selection| selection.settings_cut.clone());
                self.resume_camera_segment(millis(at), generation, settings_cut)
            }
            CameraOnlyJournal::Withdraw { at } => self.withdraw_resume(millis(at)),
        }
        .map_err(|error| error.cause)
    }
}
