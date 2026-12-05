//! Rollover admits pictures without a timestamp overlap at a concurrent Pause.

use std::time::Instant;

use super::{
    clock_now_ns,
    startup::{sample_bytes, MAX_BUFFERED_BYTES, MAX_BUFFERED_FRAMES},
    sxc_screen_writer_sample_pts_ns, Boundary, CMSampleBuffer, NativeSegment, ScreenWriter, State,
};

impl State {
    pub(super) fn queue_rotation_handoff(&mut self, sample: &CMSampleBuffer) {
        let Some(bytes) = sample_bytes(sample) else {
            self.failure = Some("screen rotation picture size is unavailable".into());
            return;
        };
        let total = self.rotation_handoff_bytes.checked_add(bytes);
        if self.rotation_handoff.len() >= MAX_BUFFERED_FRAMES
            || total.is_none_or(|total| total > MAX_BUFFERED_BYTES)
        {
            self.failure = Some("screen rotation handoff buffer exceeded its limit".into());
            return;
        }
        self.rotation_handoff.push(sample.clone());
        self.rotation_handoff_bytes = total.unwrap();
    }
}

impl ScreenWriter {
    /// Keep the old native file active until its chosen endpoint is no longer
    /// in the future. Finalization runs only after this method releases it.
    pub(crate) fn switch(
        &self,
        next: Option<NativeSegment>,
    ) -> Result<(NativeSegment, Boundary), String> {
        self.switch_with_terminal_reason(next, false)
    }

    pub(crate) fn switch_after_region_mode_failure(
        &self,
    ) -> Result<(NativeSegment, Boundary), String> {
        self.switch_with_terminal_reason(None, true)
    }

    fn switch_with_terminal_reason(
        &self,
        next: Option<NativeSegment>,
        region_mode_failed: bool,
    ) -> Result<(NativeSegment, Boundary), String> {
        let mut state = self.lock();
        state.flush_startup();
        state.check()?;
        let rotating = next.is_some();
        let wall_ns = state.stop_pts_ns.unwrap_or_else(clock_now_ns);
        // Use the sample clock for an active moving screen. Callback backlog
        // under load must not move a checkpoint forward on the wall clock.
        // A still screen retains its elapsed held-picture interval.
        let candidate_ns = if next.is_some() && state.last_arrival.elapsed().as_millis() <= 250 {
            state
                .last_pts_ns
                .map(|pts| {
                    pts.saturating_add(if state.last_duration_ns > 0 {
                        state.last_duration_ns
                    } else {
                        state.nominal_duration_ns
                    })
                })
                .unwrap_or(wall_ns)
        } else {
            wall_ns
        };
        let pts_ns = state
            .limit_pts()
            .map_or(candidate_ns, |limit| candidate_ns.min(limit));
        // A sample's final frame interval can end slightly in the future.
        // During that short wait, pre-endpoint pictures stay in the old file;
        // later pictures wait for the next file in a bounded in-memory queue.
        let settle_until = state.rotation_settle_at(rotating, pts_ns)?;
        if let Some(until) = settle_until {
            state.rotation_cut_ns = Some(pts_ns);
            drop(state);
            let wait = until.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                std::thread::sleep(wait);
            }
            state = self.lock();
            state.check()?;
        }
        let closed_at = state
            .pause_gate
            .as_ref()
            .and_then(|gate| gate.closed_at())
            .map(|at| state.pts_at(at));
        let cut = [state.stop_pts_ns, closed_at, state.limit_pts()]
            .into_iter()
            .flatten()
            .min();
        let exact_end_ns = cut.map_or(pts_ns, |cut| pts_ns.min(cut));
        // Preserve the exact Pause, Stop and limit cuts. A region mode failure
        // racing a checkpoint may only drop the empty tail at its existing edge.
        let end_ns = state
            .last_boundary_pts_ns
            .filter(|&previous| {
                region_mode_failed
                    && state.frames == 0
                    && closed_at.is_none()
                    && state.limit_pts().is_none_or(|limit| previous <= limit)
                    && exact_end_ns < previous
            })
            .unwrap_or(exact_end_ns);
        let boundary = Boundary {
            pts_ns: end_ns,
            elapsed_ms: state.elapsed_ms(end_ns),
            window: state.window(),
        };
        let old = std::mem::replace(&mut state.current, next)
            .ok_or_else(|| "screen writer is already closed".to_string())?;
        state.last_boundary_pts_ns = Some(end_ns);
        if rotating && state.pause_gate.is_some() {
            // A screenshot requested just after Resume can complete after
            // several checkpoint rotations. Its epoch is still current, but
            // its old PTS cannot seed this newer file. Ordinary SCK callbacks
            // keep their existing admission rule.
            state.seed_floor_ns = Some(
                state
                    .seed_floor_ns
                    .map_or(end_ns, |previous| previous.max(end_ns)),
            );
        }
        state.rotation_cut_ns = None;
        let handoff = std::mem::take(&mut state.rotation_handoff);
        state.rotation_handoff_bytes = 0;
        state.frames = 0;
        state.first_pts_ns = None;
        state.last_pts_ns = None;
        for sample in handoff {
            let pts = unsafe { sxc_screen_writer_sample_pts_ns(sample.as_ptr()) };
            if pts >= end_ns && state.accepts_sample(pts) {
                state.append_sample(&sample);
            }
        }
        Ok((old, boundary))
    }
}
