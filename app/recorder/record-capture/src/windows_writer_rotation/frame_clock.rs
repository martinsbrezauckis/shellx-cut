//! Absolute native frame time for the Windows pause privacy gate.
//!
//! The first-frame media origin can deliberately cap callback age. Pause
//! admission instead needs a separately sampled physical QPC/Instant pair.

use std::time::{Duration, Instant};

use crate::windows_wgc_clock_origin::QpcCaptureOrigin;
use crate::PauseGate;

#[derive(Clone, Copy)]
pub(crate) struct GateFrameClock {
    sampled_at: Instant,
    qpc: QpcCaptureOrigin,
}

impl GateFrameClock {
    // QpcCaptureOrigin::sample rejects a QPC bracket wider than one millisecond.
    // A native frame at the exact gate edge can otherwise map just after it.
    const PAIR_UNCERTAINTY: Duration = Duration::from_millis(1);

    #[cfg(all(windows, feature = "capture-windows"))]
    pub(crate) fn sample() -> Result<Self, &'static str> {
        let sampled_at = Instant::now();
        let qpc = QpcCaptureOrigin::sample(sampled_at)?;
        Ok(Self { sampled_at, qpc })
    }

    /// Reject a delayed callback stamped inside Pause even after Resume opens.
    /// Invalid or pre-sample native timestamps fail closed before pixel access.
    pub(crate) fn accepts(
        &self,
        gate: &PauseGate,
        native_hns: i64,
        resume_origin: Option<(Instant, QpcCaptureOrigin)>,
    ) -> bool {
        gate.screen_picture_admitted_since().is_some_and(|opened| {
            // A first compositor timestamp ahead of its callback anchors
            // media time behind physical time. Never hold a Resume picture
            // that the journal's native cut would place before the probe.
            let media_ready = resume_origin.is_none_or(|(start, origin)| {
                origin
                    .native_cut(start, native_hns)
                    .is_ok_and(|(_, at)| at >= opened)
            });
            media_ready
                && self
                    .qpc
                    .native_cut(self.sampled_at, native_hns)
                    .ok()
                    .is_some_and(|(_, at)| {
                        at.checked_sub(Self::PAIR_UNCERTAINTY)
                            .is_some_and(|safe_at| safe_at >= opened)
                    })
        })
    }
}

/// The one admission rule of the screen writer, applied before a callback's
/// pixels are copied or queued. `send` runs only for an admitted frame.
pub(crate) fn admit_then<T>(
    clock: Option<&GateFrameClock>,
    gate: Option<&PauseGate>,
    establishes_origin: bool,
    native_hns: Option<i64>,
    resume_origin: Option<(Instant, QpcCaptureOrigin)>,
    send: impl FnOnce() -> T,
) -> Option<T> {
    let admitted = match gate {
        None => true,
        // The take's first frame sets the capture origin, so it arrives before
        // the gate has opened. Stop closes that way in too.
        Some(gate) if establishes_origin => !gate.is_terminal(),
        Some(gate) => clock
            .zip(native_hns)
            .is_some_and(|(clock, native)| clock.accepts(gate, native, resume_origin)),
    };
    admitted.then(send)
}

#[cfg(test)]
#[path = "frame_clock_tests.rs"]
mod tests;
