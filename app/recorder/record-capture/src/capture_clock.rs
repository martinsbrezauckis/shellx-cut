//! One capture-wide elapsed clock shared by screen, input, mic, and system audio.
//!
//! Portal selection and encoder setup may take significant time. Audio must not
//! begin on a speculative pre-portal clock: backends open this gate only when the
//! user-approved capture session is ready, and every checkpoint/event timestamp
//! is measured from that same instant.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

mod resume_activation;
mod resume_selection;
pub use resume_activation::ResumeActivationCallback;
use resume_activation::ResumeActivationReporter;
pub use resume_activation::ResumeCommit;
pub use resume_activation::RESUME_SAVE_REFUSAL;
use resume_selection::SelectionRead;
pub use resume_selection::{
    NativeResumeSelection, ResumeDeviceChange, ResumeScreenSelection, ResumeSelectionRead,
};
#[cfg(all(target_os = "linux", feature = "capture-linux"))]
pub use resume_selection::{ResumePortalRegion, ResumePortalSource};

/// Registration transport only; the server owns membership and acknowledgements.
pub type PauseRegistrationCallback =
    dyn Fn(Arc<dyn crate::PauseHandle>) -> Result<(), String> + Send + Sync;

#[derive(Clone)]
struct PauseRegistration(Arc<PauseRegistrationCallback>);

impl std::fmt::Debug for PauseRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PauseRegistration(..)")
    }
}

#[derive(Debug, Clone, Default)]
pub struct CaptureClock {
    state: Arc<(Mutex<Option<Instant>>, Condvar)>,
    pause_gate: Option<crate::PauseGate>,
    pause_registration: Option<PauseRegistration>,
    resume_activation: ResumeActivationReporter,
    resume_selection: Option<SelectionRead>,
}

impl CaptureClock {
    pub fn new() -> Self {
        Self::default()
    }

    /// Attach the take coordinator's gate before cloning this clock for workers.
    /// Existing callers without a gate retain their original recording behavior.
    pub fn with_pause_gate(mut self, gate: crate::PauseGate) -> Self {
        self.pause_gate = Some(gate);
        self
    }

    /// The same optional read handle supplied to all capture workers.
    pub fn pause_gate(&self) -> Option<&crate::PauseGate> {
        self.pause_gate.as_ref()
    }

    /// Stop the whole take, permanently sealing its gate before setting the
    /// shared physical stop flag. Native stop producers must use this instead
    /// of writing that flag directly. This does not wait for timeline/storage
    /// ownership, alter the backend origin, or stop an independent device flag.
    /// Without an attached pause gate, this only sets the existing stop flag.
    pub fn stop_capture_at(&self, stop: &AtomicBool, at: Instant) {
        if let Some(gate) = &self.pause_gate {
            gate.closer().close_terminal_and_stop_at(stop, at);
        } else {
            stop.store(true, Ordering::Release);
        }
    }

    /// Attach registration before cloning for workers. The callback should hold
    /// Weak server ownership when the server also retains this capture clock.
    pub fn with_pause_registration(mut self, callback: Arc<PauseRegistrationCallback>) -> Self {
        self.pause_registration = Some(PauseRegistration(callback));
        self
    }

    /// Register the actual worker's handle and preserve the server's refusal.
    /// No clock lock is held across the callback and no acknowledgement is made.
    pub fn register_pause_handle(&self, handle: Arc<dyn crate::PauseHandle>) -> Result<(), String> {
        let registration = self.pause_registration.as_ref().ok_or_else(|| {
            "Recording pause registration is unavailable. Attach the session registration callback before starting capture.".to_string()
        })?;
        (registration.0)(handle)
    }

    /// Open the clock once after the backend has obtained its real capture
    /// session. Repeated calls keep the original origin.
    pub fn start(&self) -> Instant {
        self.start_with(Instant::now)
    }

    /// Open the clock once anchored at an already-sampled capture instant.
    pub fn start_at(&self, at: Instant) -> Instant {
        self.start_with(|| at)
    }

    fn start_with(&self, make_origin: impl FnOnce() -> Instant) -> Instant {
        let (lock, wake) = &*self.state;
        let mut started = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let origin = *started.get_or_insert_with(make_origin);
        wake.notify_all();
        origin
    }

    /// Return the backend-owned origin if capture has actually opened it.
    ///
    /// This is intentionally a non-blocking observation: terminal owners use
    /// it to consume an already-open capture clock before they signal Stop,
    /// so a short successful capture cannot depend on a scheduled observer
    /// thread winning that race.
    #[doc(hidden)]
    pub fn started_at(&self) -> Option<Instant> {
        let (lock, _) = &*self.state;
        *lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Measure one instant against the sole backend-owned capture origin.
    ///
    /// Callers that need a durable media timestamp (such as Recording Scenes)
    /// must use this instead of retaining an independent wall-clock origin.
    /// An instant preceding the source origin is rejected rather than clamped.
    pub fn elapsed_at(&self, at: Instant) -> Option<Duration> {
        at.checked_duration_since(self.started_at()?)
    }

    /// Wait for the backend-owned origin without holding up a failed/stopped
    /// capture. The wait is interruptible so a permission/portal error cannot
    /// strand an audio worker.
    pub fn wait_started(&self, stop: &AtomicBool) -> Option<Instant> {
        let (lock, wake) = &*self.state;
        let mut started = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if let Some(origin) = *started {
                return Some(origin);
            }
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            let (next, _) = wake
                .wait_timeout(started, Duration::from_millis(25))
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            started = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CaptureClock;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn sidecar_waits_for_backend_owned_origin() {
        let clock = CaptureClock::new();
        let stop = Arc::new(AtomicBool::new(false));
        let (sent, received) = mpsc::channel();
        let waiter_clock = clock.clone();
        let waiter_stop = stop.clone();
        let waiter = std::thread::spawn(move || {
            sent.send(waiter_clock.wait_started(&waiter_stop)).unwrap();
        });
        assert!(received.recv_timeout(Duration::from_millis(20)).is_err());
        let origin = clock.start();
        assert_eq!(
            received.recv_timeout(Duration::from_secs(1)).unwrap(),
            Some(origin)
        );
        waiter.join().unwrap();
    }

    #[test]
    fn elapsed_at_refuses_instants_before_the_backend_owned_origin() {
        let clock = CaptureClock::new();
        let before = Instant::now();
        // Anchor the origin strictly after `before`: two reads of the Windows
        // performance counter can return the same tick, which made an origin
        // taken by `start()` equal to `before` and the refusal flaky there.
        let origin = clock.start_at(before + Duration::from_millis(1));
        assert_eq!(clock.elapsed_at(before), None);
        assert_eq!(clock.elapsed_at(origin), Some(Duration::ZERO));
        assert_eq!(
            clock.elapsed_at(origin + Duration::from_millis(25)),
            Some(Duration::from_millis(25))
        );
    }
}
