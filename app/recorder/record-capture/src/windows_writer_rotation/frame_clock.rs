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
    pub(crate) fn accepts(&self, gate: &PauseGate, native_hns: i64) -> bool {
        gate.screen_active_since().is_some_and(|opened| {
            self.qpc
                .native_cut(self.sampled_at, native_hns)
                .ok()
                .is_some_and(|(_, at)| {
                    at.checked_sub(Self::PAIR_UNCERTAINTY)
                        .is_some_and(|safe_at| safe_at >= opened)
                })
        })
    }
}
