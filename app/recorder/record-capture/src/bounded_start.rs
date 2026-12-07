//! A bounded wait for a native start step that can stall.
//!
//! The macOS video writer is built by an AVFoundation call that has been seen
//! to never return on a guest (the screen stream kept delivering frames while
//! the writer construction hung). Start must not hang with it: the step runs on
//! its own thread and the caller waits a fixed time. A step that finishes after
//! the caller gave up hands its value to a closed channel, so the value is
//! dropped there and whatever it owns (a native writer) is released.

use std::sync::mpsc;
use std::time::Duration;

/// Runs `step` on a helper thread and waits at most `limit` for its result.
/// `None` means the step did not finish in time (or no thread could be made):
/// the caller refuses to start and must not wait any longer.
pub(crate) fn run_bounded<T, E>(
    limit: Duration,
    step: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Option<Result<T, E>>
where
    T: Send + 'static,
    E: Send + 'static,
{
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("cut-bounded-start".into())
        .spawn(move || {
            // A closed receiver means the caller already refused; the value
            // returned in the error is dropped here.
            let _ = tx.send(step());
        })
        .ok()?;
    rx.recv_timeout(limit).ok()
}

#[cfg(test)]
#[path = "bounded_start_tests.rs"]
mod tests;
