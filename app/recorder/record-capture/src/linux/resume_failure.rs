//! Report a failed screen restart without stopping or inventing a pause.

use super::pause::{resume_failure_reason, SegmentGate, WaylandPause};
use crate::linux_runtime::cap_err;
use crate::{CaptureClock, StreamBoundaryKind};
use record_core::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// A preflight failure refuses the still-closed Resume. Once the screen has
/// acknowledged readiness, P1 owns the race with the shared opening and P2
/// owns delivery of any real follow-up Pause to every selected stream.
pub(super) async fn refuse(
    control: &WaylandPause,
    gate: &SegmentGate,
    clock: &CaptureClock,
    generation: u64,
    cause: &str,
    stop: &AtomicBool,
) -> Result<()> {
    if stop.load(Ordering::Acquire) || control.gate.is_terminal() || gate.cancelled() {
        return Ok(());
    }
    if !gate.is_ready() {
        control.refuse_resume_with_reason(generation, cause);
        return Ok(());
    }

    let reason = resume_failure_reason(cause);
    if let Err(error) = clock.report_resume_activation_failure(generation, Instant::now(), reason) {
        if stop.load(Ordering::Acquire)
            || control.gate.is_terminal()
            || gate.cancelled()
            || control
                .command()
                .is_some_and(|command| command.generation != generation)
        {
            return Ok(());
        }
        // Another selected stream may have already admitted the same failure.
        // Its retained fact, not this rejected duplicate, owns the Pause edge.
        if !control
            .gate
            .resume_activation_status()
            .is_some_and(|status| status.generation == generation && status.failure.is_some())
        {
            return Err(cap_err("refuse screen resume", error));
        }
    }

    let Some(failure) = control
        .gate
        .resume_activation_status()
        .filter(|status| status.generation == generation)
        .and_then(|status| status.failure)
    else {
        // Stop or a newer Resume superseded this report after it was admitted.
        return Ok(());
    };
    if failure.opened_at.is_some() {
        // Only the coordinator can issue this boundary. A user Pause racing the
        // failure may own it; either way the command must be real and delivered.
        control.await_closed_boundary(stop).await?;
        if !stop.load(Ordering::Acquire)
            && !control
                .command()
                .is_some_and(|command| command.kind == StreamBoundaryKind::Pause)
        {
            return Err(cap_err(
                "refuse screen resume",
                "The failed Resume did not deliver its pause boundary.",
            ));
        }
    }
    Ok(())
}
