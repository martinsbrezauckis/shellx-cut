//! Capture-clock placement for a macOS camera file across a pause boundary.
//!
//! P1 owns the gate and compact clock. This module only maps an actual native
//! sample PTS into `Instant`, then checks a caller-supplied snapshot of that
//! gate. A closed gate can admit a delayed pre-Pause sample only when an epoch
//! was already observed while its exact recording interval was open.

use std::time::{Duration, Instant};

// A sample delivered more than the maximum supported take length after its
// capture cannot be a live camera frame for this run.
const MAX_SAMPLE_AGE_NS: u64 = 7 * 24 * 60 * 60 * 1_000_000_000;

/// One P1 recording interval. `closed_at` is the exact Pause/Stop edge, not
/// the later native-file completion time; the upper bound is exclusive.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RunSnapshot {
    pub(crate) last_open: Instant,
    pub(crate) closed_at: Option<Instant>,
}

/// One observed compact-clock point from P1 while this interval was open.
/// It is cached so a delayed pre-Pause sample can be mapped after gate close.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CompactEpoch {
    last_open: Instant,
    observed_at: Instant,
    compact_ns: u64,
}

impl CompactEpoch {
    pub(crate) fn observed_while_open(
        run: RunSnapshot,
        observed_at: Instant,
        compact_duration: Duration,
    ) -> Option<Self> {
        if run.closed_at.is_some() || observed_at < run.last_open {
            return None;
        }
        Some(Self {
            last_open: run.last_open,
            observed_at,
            compact_ns: u64::try_from(compact_duration.as_nanos()).ok()?,
        })
    }
}

/// A PTS mapped into the native-clock call's enclosing Rust Instant bracket.
/// The real capture Instant lies in [earliest, latest]. Midpoint placement
/// limits clock-conversion error to half the measured bracket width; admission
/// checks the whole bracket, never an assumed fixed transit tolerance.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SampleBracket {
    pub(crate) earliest: Instant,
    pub(crate) latest: Instant,
    pub(crate) midpoint: Instant,
}

pub(crate) fn sample_bracket(
    sample_pts_ns: u64,
    session_clock_now_ns: u64,
    before_clock: Instant,
    after_clock: Instant,
) -> Option<SampleBracket> {
    if sample_pts_ns == 0 || session_clock_now_ns == 0 || after_clock < before_clock {
        return None;
    }
    let age = session_clock_now_ns.checked_sub(sample_pts_ns)?;
    if age > MAX_SAMPLE_AGE_NS {
        return None;
    }
    let earliest = before_clock.checked_sub(Duration::from_nanos(age))?;
    let latest = after_clock.checked_sub(Duration::from_nanos(age))?;
    let midpoint = earliest.checked_add(after_clock.duration_since(before_clock) / 2)?;
    Some(SampleBracket {
        earliest,
        latest,
        midpoint,
    })
}

/// Return the frame's exact compact nanosecond offset if it belongs to this
/// recording interval. The caller must pass a P1 epoch; this function never
/// guesses paused duration, even for an otherwise valid quick empty run.
pub(crate) fn admit_sample(
    sample_at: Instant,
    run: RunSnapshot,
    epoch: Option<CompactEpoch>,
) -> Option<u64> {
    if sample_at < run.last_open
        || run
            .closed_at
            .is_some_and(|closed| closed <= run.last_open || sample_at >= closed)
    {
        return None;
    }
    let epoch = epoch.filter(|epoch| epoch.last_open == run.last_open)?;
    if sample_at >= epoch.observed_at {
        let delta = u64::try_from(sample_at.duration_since(epoch.observed_at).as_nanos()).ok()?;
        epoch.compact_ns.checked_add(delta)
    } else {
        let delta = u64::try_from(epoch.observed_at.duration_since(sample_at).as_nanos()).ok()?;
        epoch.compact_ns.checked_sub(delta)
    }
}
