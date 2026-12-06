//! Screen writer admission at the coordinator's pause and resume boundaries.

use std::time::{Duration, Instant};

use super::{
    sxc_screen_writer_sample_pts_ns, CMSampleBuffer, NativeSegment, PauseGate, ScreenWriter, State,
};

impl ScreenWriter {
    /// Permit cleanup of a prepared Resume writer whose first native append
    /// failed before any picture was accepted. The caller reports the failure
    /// to the current activation generation before clearing this latch.
    pub(crate) fn clear_unstarted_resume_failure(&self) -> bool {
        let mut state = self.lock();
        let eligible = state.failure.is_some()
            && state.current.is_some()
            && state.resume_floor_ns.is_some()
            && state.frames == 0
            && state.pause_gate.as_ref().is_some_and(PauseGate::is_paused)
            && state.rotation_cut_ns.is_none()
            && state.rotation_handoff.is_empty()
            && state.rotation_handoff_bytes == 0;
        if eligible {
            state.failure = None;
        }
        eligible
    }

    /// Preview may show only pictures admitted to the active recording
    /// interval. It remains a read-only check on the native sample clock.
    pub(crate) fn observes_sample(&self, sample: &CMSampleBuffer) -> bool {
        let state = self.lock();
        let Some(gate) = state.pause_gate.as_ref() else {
            return true;
        };
        if state.current.is_none()
            || state.stop_pts_ns.is_some()
            || gate.is_paused()
            || gate.active_since().is_none()
        {
            return false;
        }
        let pts = unsafe { sxc_screen_writer_sample_pts_ns(sample.as_ptr()) };
        if state.limit_pts().is_some_and(|limit| pts >= limit) {
            return false;
        }
        let current_interval = !state.resume_floor_ns.is_some_and(|floor| pts < floor)
            && state
                .sample_instant(pts)
                .is_some_and(|at| gate.compact(at).is_some());
        current_interval || state.initial_open_start_sample(pts, gate)
    }

    /// Fill an empty resumed file from a newly requested native screenshot.
    /// A callback from an older resume can never seed a later active interval.
    pub(crate) fn seed_after_resume(&self, sample: &CMSampleBuffer, opened: Instant) -> bool {
        let mut state = self.lock();
        let same_interval = state
            .pause_gate
            .as_ref()
            .is_some_and(|gate| gate.screen_active_since() == Some(opened));
        let pts = unsafe { sxc_screen_writer_sample_pts_ns(sample.as_ptr()) };
        if same_interval
            && state.frames == 0
            && state.rotation_cut_ns.is_none()
            && !state.seed_floor_ns.is_some_and(|floor| pts < floor)
            && state.accepts_sample(pts)
        {
            if state.holding_resume_picture {
                // Only the first picture is held; a second seed is refused.
                if state.held_resume_picture.is_some() || state.resume_discarded {
                    return false;
                }
                state.hold_resume_picture(sample);
                return true;
            }
            state.append_sample(sample)
        } else {
            false
        }
    }

    /// The owner's Resume edge is durable and admitted: write the held first
    /// picture. Later pictures are written as they arrive. A native write
    /// failure is latched like any other and surfaces at the next check.
    pub(crate) fn release_resume_picture(&self) {
        let mut state = self.lock();
        state.holding_resume_picture = false;
        if let Some(sample) = state.held_resume_picture.take() {
            state.append_sample(&sample);
        }
    }

    /// Stop won or the append failed: the held picture never reaches the file.
    /// The writer keeps refusing pictures until it is replaced.
    pub(crate) fn discard_resume_picture(&self) {
        let mut state = self.lock();
        state.held_resume_picture = None;
        state.resume_discarded = true;
    }

    /// Seal the current writer at the caller's original press instant. This
    /// runs on the command sender before the worker drains or publishes files.
    pub(crate) fn request_stop_at(&self, pressed_at: Instant) {
        let mut state = self.lock();
        state.clear_startup();
        state.held_resume_picture = None;
        let stop = state.pts_at(pressed_at);
        state.stop_pts_ns = Some(
            state
                .stop_pts_ns
                .map_or(stop, |existing| existing.min(stop)),
        );
    }

    /// Prepare a fresh file while the shared gate remains closed. The gate
    /// opens only after every selected stream has acknowledged readiness.
    pub(crate) fn install_after_pause(
        &self,
        next: NativeSegment,
        requested_at: Instant,
    ) -> Result<(), String> {
        let mut state = self.lock();
        state.check()?;
        if state.current.is_some() {
            return Err("screen writer is still open".into());
        }
        let sealed_at = state
            .stop_pts_ns
            .ok_or_else(|| "screen writer was not sealed for pause".to_string())?;
        let floor = state.pts_at(requested_at);
        if floor < sealed_at {
            return Err("resume precedes the sealed pause boundary".into());
        }
        // A prepared Resume can be refused before the gate ever opens. Its
        // replacement writer is then discarded while the take stays paused;
        // a later retry must keep the same unspent active-time budget.
        let run_opened = state.resume_floor_ns.is_none_or(|prior_floor| {
            state
                .pause_gate
                .as_ref()
                .and_then(|gate| gate.last_recording_started_at())
                .is_some_and(|opened| state.pts_at(opened) >= prior_floor)
        });
        if let Some(old_deadline) = state.limit_pts().filter(|_| run_opened) {
            let closed = state
                .pause_gate
                .as_ref()
                .and_then(|gate| gate.closed_at())
                .map(|at| state.pts_at(at));
            let sealed = closed.map_or(sealed_at, |closed| sealed_at.min(closed));
            state.remaining_limit_ns = Some(old_deadline.saturating_sub(sealed).max(0));
        }
        state.current = Some(next);
        state.holding_resume_picture = true;
        state.held_resume_picture = None;
        state.resume_discarded = false;
        state.stop_pts_ns = None;
        state.resume_floor_ns = Some(floor);
        state.seed_floor_ns = Some(floor);
        state.clear_startup();
        state.frames = 0;
        state.first_pts_ns = None;
        state.last_pts_ns = None;
        state.last_duration_ns = 0;
        state.last_arrival = Instant::now();
        Ok(())
    }
}

impl State {
    /// Keep only the first picture; later ones during the append are dropped.
    pub(super) fn hold_resume_picture(&mut self, sample: &CMSampleBuffer) {
        if self.held_resume_picture.is_none() && self.frames == 0 && !self.resume_discarded {
            self.held_resume_picture = Some(sample.clone());
        }
    }

    pub(super) fn limit_anchor(&self) -> Option<Instant> {
        match (self.resume_floor_ns, self.pause_gate.as_ref()) {
            (Some(floor), Some(gate)) => gate
                .last_recording_started_at()
                .filter(|opened| self.pts_at(*opened) >= floor),
            (Some(floor), None) => self.sample_instant(floor),
            (None, _) => Some(self.origin_instant),
        }
    }

    pub(super) fn limit_pts(&self) -> Option<i64> {
        Some(
            self.pts_at(self.limit_anchor()?)
                .saturating_add(self.remaining_limit_ns?),
        )
    }

    fn initial_open_start_sample(&self, pts_ns: i64, gate: &PauseGate) -> bool {
        // SCK can acquire the first picture before Display/Region's clock
        // opens, then deliver that callback only after the open. Preserve the
        // ordinary first picture while this exact initial part is active.
        pts_ns < self.origin_ns
            && self.current.is_some()
            && self.stop_pts_ns.is_none()
            && self.resume_floor_ns.is_none()
            && self.seed_floor_ns.is_none()
            && gate.active_since() == Some(self.origin_instant)
    }

    pub(super) fn append_sample(&mut self, sample: &CMSampleBuffer) -> bool {
        if self.failure.is_some() {
            return false;
        }
        let Some(current) = self.current.as_ref() else {
            return false;
        };
        match current.append(sample) {
            Ok(()) => {
                let ns = unsafe { sxc_screen_writer_sample_pts_ns(sample.as_ptr()) };
                self.first_pts_ns.get_or_insert(ns);
                self.last_pts_ns = Some(ns);
                self.latest_admitted_pts_ns = Some(ns);
                self.last_duration_ns = sample
                    .duration()
                    .as_seconds()
                    .map(|seconds| (seconds * 1_000_000_000.0) as i64)
                    .unwrap_or(0);
                self.last_arrival = Instant::now();
                self.frames = self.frames.saturating_add(1);
                true
            }
            Err(error) => {
                self.failure = Some(error);
                false
            }
        }
    }

    pub(super) fn accepts_sample(&self, pts_ns: i64) -> bool {
        if self.limit_pts().is_some_and(|limit| pts_ns >= limit) {
            return false;
        }
        if self.resume_floor_ns.is_some_and(|floor| pts_ns < floor) {
            return false;
        }
        if let Some(stop) = self.stop_pts_ns {
            // A callback queued before Pause may drain after the gate closed.
            // Keep it only if it was captured after this run actually opened.
            // Resume preparation can last after the request but before every
            // stream has acknowledged readiness; none of those pictures may
            // enter the sealed file when the next Pause arrives.
            // The coordinator can close the gate at the original press before
            // request_stop_at reaches this writer. That gate edge is the
            // authoritative upper bound even if the request carries a later
            // delivery instant.
            let closed = self
                .pause_gate
                .as_ref()
                .and_then(|gate| gate.closed_at())
                .map(|at| self.pts_at(at));
            let end = closed.map_or(stop, |closed| stop.min(closed));
            return pts_ns < end
                && self.pause_gate.as_ref().is_none_or(|gate| {
                    gate.last_recording_started_at().is_some_and(|opened| {
                        self.sample_instant(pts_ns)
                            .is_some_and(|sampled| sampled >= opened)
                    })
                });
        }
        self.pause_gate.as_ref().is_none_or(|gate| {
            self.sample_instant(pts_ns).is_some_and(|at| {
                gate.screen_picture_admitted_since()
                    .is_some_and(|opened| at >= opened)
            }) || self.initial_open_start_sample(pts_ns, gate)
        })
    }

    pub(super) fn rotation_settle_at(
        &self,
        rotating: bool,
        pts_ns: i64,
    ) -> Result<Option<Instant>, String> {
        if !rotating || self.pause_gate.is_none() {
            return Ok(None);
        }
        let until = self
            .sample_instant(pts_ns)
            .ok_or_else(|| "screen rotation has an invalid sample time".to_string())?;
        let ahead = until.saturating_duration_since(Instant::now());
        let one_frame = u64::try_from(self.nominal_duration_ns).unwrap_or(0);
        if ahead > Duration::from_nanos(one_frame).saturating_mul(2) {
            return Err("screen sample time is too far ahead of the capture clock".into());
        }
        Ok(Some(until))
    }

    pub(super) fn pts_at(&self, at: Instant) -> i64 {
        let elapsed = at.saturating_duration_since(self.origin_instant).as_nanos();
        self.origin_ns
            .saturating_add(i64::try_from(elapsed).unwrap_or(i64::MAX))
    }

    pub(super) fn sample_instant(&self, pts_ns: i64) -> Option<Instant> {
        let pts = u64::try_from(pts_ns).ok()?;
        let origin = u64::try_from(self.origin_ns).ok()?;
        if pts <= origin {
            self.origin_instant
                .checked_sub(Duration::from_nanos(origin - pts))
        } else {
            self.origin_instant
                .checked_add(Duration::from_nanos(pts - origin))
        }
    }
}
