//! Writer ownership changes are serialized by the native callback mutex.

use super::*;

impl Handler {
    /// Atomically take a resumed writer only when no native picture entered it.
    /// The callback lock prevents a frame racing between this check and detach.
    pub(crate) fn take_empty_writer(
        &mut self,
        boundary_at: Instant,
    ) -> Result<Option<crate::windows_writer_rotation::RetiredWriter>> {
        let timing = self
            .timing
            .as_ref()
            .ok_or_else(|| cap_err("refresh screen writer", "capture timing is missing"))?;
        if timing.accepted_frames() != 0 {
            return Ok(None);
        }
        self.take_writer(boundary_at).map(Some)
    }

    pub(crate) fn take_writer(
        &mut self,
        boundary_at: Instant,
    ) -> Result<crate::windows_writer_rotation::RetiredWriter> {
        if self.timing.is_none() {
            return Err(cap_err(
                "pause recording",
                "The screen recording has no timing information.",
            ));
        }
        let encoder = self
            .encoder
            .take()
            .ok_or_else(|| cap_err("pause recording", "The screen recording is already paused."))?;
        let timing = self.timing.take().expect("timing was checked");
        Ok(crate::windows_writer_rotation::RetiredWriter {
            encoder,
            timing,
            boundary_at,
        })
    }

    pub(crate) fn insert_writer(
        &mut self,
        next: crate::windows_writer_rotation::WriterSwap,
    ) -> crate::windows_writer_rotation::WriterInsertionResult {
        if self.encoder.is_some()
            || (self.source_closed.load(Ordering::Acquire)
                && !self.resume_activation_pending.load(Ordering::Acquire))
        {
            return Err(Box::new((cap_err("resume recording", "The selected screen or window is no longer available. Restore it, or stop to save the recording."), next)));
        }
        let Some(_guard) = crate::windows_wgc_encoder::writer_swap_guard() else {
            return Err(Box::new((crate::wgc_reaper_active_error(), next)));
        };
        self.encoder = Some(next.encoder);
        self.timing = Some(next.timing);
        Ok(())
    }

    /// The callback mutex serializes this exchange with every arriving frame.
    /// The retired encoder is returned without closing or verifying it here.
    pub(crate) fn rotate_writer(
        &mut self,
        next: crate::windows_writer_rotation::WriterSwap,
    ) -> Result<crate::windows_writer_rotation::WriterRotation> {
        let boundary_at = Instant::now();
        if self
            .pause_gate
            .as_ref()
            .is_some_and(|gate| gate.is_paused())
        {
            // Return the prepared sink; never close it under the callback lock.
            return Ok(crate::windows_writer_rotation::WriterRotation::Paused(next));
        }
        if self.encoder.is_none() || self.timing.is_none() {
            return Ok(crate::windows_writer_rotation::WriterRotation::Refused(
                cap_err("rotate recording writer", "capture writer already closed"),
                next,
            ));
        }
        let Some(_guard) = crate::windows_wgc_encoder::writer_swap_guard() else {
            return Ok(crate::windows_writer_rotation::WriterRotation::Refused(
                crate::wgc_reaper_active_error(),
                next,
            ));
        };
        let encoder = self
            .encoder
            .replace(next.encoder)
            .expect("writer was checked");
        let timing = self
            .timing
            .replace(next.timing)
            .expect("timing was checked");
        Ok(crate::windows_writer_rotation::WriterRotation::Rotated(
            crate::windows_writer_rotation::RetiredWriter {
                encoder,
                timing,
                boundary_at,
            },
        ))
    }

    /// Apply the owner's verdict on the held first picture of a Resume. Runs
    /// under the callback mutex, so no frame can interleave. A failed release
    /// is latched in the encoder and fails the next frame like any write error.
    pub(crate) fn settle_resume_picture(&mut self, admitted: bool) {
        if let Some(encoder) = self.encoder.as_mut() {
            if admitted {
                if let Err(error) = encoder.release_held() {
                    encoder.latch_failure(error);
                }
            } else {
                encoder.discard_held();
            }
        }
    }

    /// Stop won the Resume: nothing more may be held or offered by this
    /// writer, whatever the pending flag becomes. Callback mutex held.
    pub(crate) fn refuse_resume_pictures(&mut self) {
        if let Some(encoder) = self.encoder.as_mut() {
            encoder.refuse_pictures();
        }
    }

    pub(crate) fn current_timing(&self) -> Option<WgcTimingRecorder> {
        self.timing.clone()
    }

    pub(crate) fn finish_after_control_stop(
        &mut self,
        stop_at: Instant,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        // A source-close callback may already have consumed the encoder. It
        // must never be recast as a successful owned still-pixel Stop.
        if let Some(encoder) = self.encoder.take() {
            let finished = encoder.finish_after_control_stop(stop_at);
            if let Some(timing) = &self.timing {
                timing.encoder_finished(Instant::now(), finished.is_ok());
                if let Ok(Some(held_ms)) = finished.as_ref() {
                    timing.held_pixel_duration(*held_ms);
                }
            }
            finished?;
        }
        Ok(())
    }
}
