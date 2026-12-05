//! The input clock, with the coordinator-owned pause view when supplied.
use std::sync::{Arc, OnceLock};
use std::time::Instant;

#[derive(Clone)]
pub(crate) enum InputClock {
    Immediate(Instant),
    Gated(Box<InputClock>, crate::PauseGate),
    #[cfg_attr(not(all(windows, feature = "capture-windows")), allow(dead_code))]
    Deferred(Arc<OnceLock<Instant>>),
}

impl InputClock {
    pub(crate) fn with_gate(self, gate: Option<crate::PauseGate>) -> Self {
        match gate {
            Some(gate) => Self::Gated(Box::new(self), gate),
            None => self,
        }
    }

    pub(crate) fn is_deferred(&self) -> bool {
        match self {
            Self::Deferred(_) => true,
            Self::Gated(clock, _) => clock.is_deferred(),
            _ => false,
        }
    }

    /// Check native button time before storage or observer delivery. Subtracting
    /// age from compact milliseconds alone would admit a delayed paused click.
    pub(crate) fn accepts_age(&self, now: Instant, age_ms: u32) -> bool {
        match self {
            Self::Gated(_, gate) => now
                .checked_sub(std::time::Duration::from_millis(u64::from(age_ms)))
                .and_then(|at| gate.compact_for_stream(crate::RecordingStream::InputEvents, at))
                .is_some(),
            _ => true,
        }
    }

    #[cfg(all(target_os = "linux", feature = "capture-linux"))]
    pub(crate) fn event_ms(&self, now: Instant, event_at: Instant) -> Option<u64> {
        let delivered_ms = self.elapsed_ms(now)?;
        match self {
            Self::Gated(clock, gate) => {
                let event_ms =
                    gate.compact_for_stream(crate::RecordingStream::InputEvents, event_at)?;
                // Preserve base delivery stamps in the original active interval.
                // After any Resume, the gate rejects the original origin. This
                // exact Instant check also detects sub-millisecond pauses.
                if gate
                    .compact_for_stream(crate::RecordingStream::InputEvents, clock.origin()?)
                    .is_some()
                {
                    Some(delivered_ms)
                } else {
                    Some(event_ms)
                }
            }
            _ => Some(delivered_ms),
        }
    }

    pub(super) fn origin(&self) -> Option<Instant> {
        match self {
            Self::Immediate(start) => Some(*start),
            Self::Deferred(cell) => cell.get().copied(),
            Self::Gated(clock, _) => clock.origin(),
        }
    }

    pub(super) fn gate(&self) -> Option<&crate::PauseGate> {
        match self {
            Self::Gated(_, gate) => Some(gate),
            _ => None,
        }
    }
    pub(crate) fn raw_ms(&self, now: Instant) -> Option<u64> {
        if let Self::Gated(clock, _) = self {
            return clock.raw_ms(now);
        }
        let origin = self.origin()?;
        let elapsed = if matches!(self, Self::Immediate(_)) {
            now.saturating_duration_since(origin)
        } else {
            now.checked_duration_since(origin)?
        };
        Some(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
    }

    pub(crate) fn elapsed_ms(&self, now: Instant) -> Option<u64> {
        match self {
            Self::Gated(clock, gate) => {
                clock.raw_ms(now)?;
                gate.compact_for_stream(crate::RecordingStream::InputEvents, now)
            }
            _ => self.raw_ms(now),
        }
    }
}
