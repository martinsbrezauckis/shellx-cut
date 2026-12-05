//! Bounded ownership for Cut's passive native input listener.
//!
//! A failed platform stop must never wedge the recording worker or release the
//! process-global admission guard while a native hook might still be live.

#[cfg(any(test, all(windows, feature = "capture-windows")))]
use std::sync::OnceLock;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[path = "input_clock.rs"]
mod clock;
pub(crate) use clock::InputClock;

use record_core::{error_codes, ClickPositionQuality, RecordError, Result};

use crate::input::{map_button, Input, InputSnapshot};

const SEAL_WAIT: Duration = Duration::from_millis(250);
const RETIRED_POLL: Duration = Duration::from_millis(100);
pub(crate) type InputObserver = Box<dyn FnMut(&rdevin::Event, u64, Instant) + Send>;

/// Sample state and its acceptance gate deliberately share one mutex. A native
/// callback queued before sealing cannot append after `seal` acquires this lock.
struct InputState {
    accepting: bool,
    input: Input,
    initial_seed: Option<seed::PendingSeed>,
    pause_seen: Arc<std::sync::atomic::AtomicBool>,
}
impl InputState {
    fn new() -> Self {
        Self {
            accepting: true,
            input: Input::default(),
            initial_seed: None,
            pause_seen: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }
}
#[path = "input_seed.rs"]
mod seed;

#[path = "input_pause_handle.rs"]
pub(crate) mod pause_handle;

use pause_handle::{NativeInputListener, SharedNative};

/// Owns the passive native listener, its acceptance gate, and every sample it
/// may append. Sealing stops native delivery before any post-video work begins.
pub(crate) struct InputListener<L: NativeInputListener = rdevin::OwnedListener> {
    state: Arc<Mutex<InputState>>,
    native: Option<SharedNative<L>>,
    #[cfg_attr(not(all(windows, feature = "capture-windows")), allow(dead_code))]
    clock: InputClock,
}

impl InputListener<rdevin::OwnedListener> {
    #[cfg_attr(
        all(windows, feature = "capture-windows"),
        allow(dead_code, reason = "Windows uses the deferred first-frame clock")
    )]
    #[cfg(not(target_os = "macos"))]
    pub(crate) fn start_with_pause_gate(
        start: Instant,
        capture_keys: bool,
        gate: Option<crate::PauseGate>,
    ) -> Result<Self> {
        Self::start_with_policy(
            InputClock::Immediate(start).with_gate(gate),
            capture_keys,
            false,
            None,
        )
    }

    /// Start a listener that is mandatory for the caller's immutable stream
    /// selection. Unlike [`Self::start_with_pause_gate`], this never turns an unavailable
    /// native hook into an empty successful input stream.
    #[cfg(all(windows, feature = "capture-windows"))]
    pub(crate) fn start_required(start: Instant, capture_keys: bool) -> Result<Self> {
        Self::start_with_policy(InputClock::Immediate(start), capture_keys, true, None)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn start_macos(
        start: Instant,
        capture_pointer: bool,
        capture_keys: bool,
        gate: Option<crate::PauseGate>,
        observer: Option<InputObserver>,
    ) -> Result<Self> {
        Self::start_with_policy(
            InputClock::Immediate(start).with_gate(gate),
            capture_pointer,
            capture_keys,
            false,
            observer,
        )
    }

    #[cfg(all(windows, feature = "capture-windows"))]
    pub(crate) fn start_deferred(
        origin: Arc<OnceLock<Instant>>,
        capture_keys: bool,
        gate: Option<crate::PauseGate>,
        observer: Option<InputObserver>,
    ) -> Result<Self> {
        Self::start_with_policy(
            InputClock::Deferred(origin).with_gate(gate),
            capture_keys,
            false,
            observer,
        )
    }

    fn start_with_policy(
        clock: InputClock,
        #[cfg(target_os = "macos")] capture_pointer: bool,
        capture_keys: bool,
        required: bool,
        mut observer: Option<InputObserver>,
    ) -> Result<Self> {
        let state = Arc::new(Mutex::new(InputState::new()));
        let callback_state = state.clone();
        let callback_clock = clock.clone();
        let on_event = move |event| {
            record_event(
                &callback_state,
                &callback_clock,
                capture_keys,
                &mut observer,
                event,
                Instant::now(),
            );
        };
        #[cfg(target_os = "macos")]
        let native = rdevin::listen_owned_macos(capture_pointer, capture_keys, on_event);
        #[cfg(not(target_os = "macos"))]
        let (native, capture_pointer) = (rdevin::listen_owned(on_event).map(Some), true);
        let native = match native {
            Ok(listener) => listener,
            Err(error) => {
                if required {
                    return Err(listener_error(
                        "start required passive input listener",
                        error,
                    ));
                }
                listener_start_policy(error)?;
                None
            }
        };
        if capture_pointer && native.is_some() && !clock.is_deferred() {
            seed::read_initial(&state, &clock, None, rdevin::current_pointer_position);
        }
        Ok(Self {
            state,
            native: native.map(SharedNative::new),
            clock,
        })
    }
}

impl<L: NativeInputListener> InputListener<L> {
    #[cfg(all(windows, feature = "capture-windows"))]
    pub(crate) fn seed_handle(&self) -> InputSeedHandle {
        InputSeedHandle {
            state: self.state.clone(),
            has_native: self.native.is_some(),
            clock: self.clock.clone(),
        }
    }

    pub(crate) fn pause_handle(&self, gate: crate::PauseGate) -> Arc<dyn crate::PauseHandle> {
        pause_handle::listener_handle(&self.state, self.native.as_ref(), gate)
    }

    /// The owned listener has acknowledged startup; event count is not evidence.
    pub(crate) fn startup_observation(&self, capture_keys: bool) -> crate::InputHookStartup {
        crate::InputHookStartup::rdevin(self.native.is_some(), capture_keys)
    }

    /// Close acceptance, stop the native route, and accept a snapshot only once
    /// native teardown is observed. Failure retains ownership in a background
    /// reaper instead of risking a blocking Stop or a second global listener.
    pub(crate) fn seal(mut self, duration_ms: u64) -> Result<InputSnapshot> {
        self.close_gate();
        let Some(mut native) = self.native.take() else {
            return Ok(self.snapshot(duration_ms));
        };
        if let Err(error) = native.request_stop() {
            retain_until_exit(native, "stop delivery failed");
            return Err(listener_error("stop passive input listener", error));
        }
        match native.wait_for_exit(SEAL_WAIT) {
            Ok(true) => Ok(self.snapshot(duration_ms)),
            Ok(false) => {
                retain_until_exit(
                    native,
                    "native listener did not exit before the seal deadline",
                );
                Err(listener_error(
                    "seal passive input listener",
                    format!("listener did not exit within {} ms", SEAL_WAIT.as_millis()),
                ))
            }
            Err(error) => Err(listener_error("join passive input listener", error)),
        }
    }

    fn close_gate(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.accepting = false;
    }

    fn snapshot(&self, duration_ms: u64) -> InputSnapshot {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        seed::flush_initial(&mut state, &self.clock, true);
        snapshot_before(&state.input, duration_ms)
    }
}

impl<L: NativeInputListener> Drop for InputListener<L> {
    fn drop(&mut self) {
        self.close_gate();
        if let Some(native) = self.native.take() {
            // A destructor cannot wait on a possibly wedged native listener.
            // The reaper owns both the handle and its singleton guard until exit.
            let _ = native.request_stop();
            retain_until_exit(native, "capture aborted before passive input sealed");
        }
    }
}

fn retain_until_exit<L: NativeInputListener>(native: L, _reason: &'static str) {
    let retained = Arc::new(Mutex::new(Some(native)));
    let worker = retained.clone();
    let spawn = std::thread::Builder::new()
        .name("cut-input-reaper".into())
        .spawn(move || {
            let mut native = worker
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take()
                .expect("input reaper owns one retained listener");
            loop {
                match native.wait_for_exit(RETIRED_POLL) {
                    Ok(true) => return,
                    Ok(false) => continue,
                    Err(_) => return,
                }
            }
        });
    if spawn.is_err() {
        // Resource exhaustion must remain fail-closed. Leaking this single
        // ownership object is preferable to admitting another listener while
        // the native callback might still be registered.
        let native = retained
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .expect("failed input reaper keeps its listener");
        Box::leak(Box::new(native));
    }
}

#[path = "input_events.rs"]
mod events;
#[cfg(test)]
use events::push_click;
#[cfg(all(windows, feature = "capture-windows"))]
pub(crate) use events::InputSeedHandle;
use events::{record_event, seed_initial_position};

fn append_if_accepting(state: &Mutex<InputState>, append: impl FnOnce(&mut InputState)) -> bool {
    let mut state = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !state.accepting {
        return false;
    }
    append(&mut state);
    true
}

fn snapshot_before(input: &Input, duration_ms: u64) -> InputSnapshot {
    let (mut cursor, mut clicks, mut scrolls, mut keys) = input.snapshot();
    cursor.retain(|sample| sample.t_ms < duration_ms);
    clicks.retain(|sample| sample.t_ms < duration_ms);
    scrolls.retain(|sample| sample.t_ms < duration_ms);
    keys.retain(|sample| sample.t_ms < duration_ms);
    // Native payload time can precede callback delivery. Preserve chronological
    // interpolation and stable press/release order at equal timestamps.
    cursor.sort_by_key(|sample| sample.t_ms);
    clicks.sort_by_key(|sample| sample.t_ms);
    (cursor, clicks, scrolls, keys)
}

fn listener_error(context: &str, error: impl std::fmt::Display) -> RecordError {
    RecordError::new(error_codes::CAPTURE, context, error.to_string())
        .with_action("retry the recording; if this repeats, collect the capture logs")
}

fn listener_start_policy(error: rdevin::OwnedListenerStartError) -> Result<()> {
    if matches!(error, rdevin::OwnedListenerStartError::AlreadyActive) {
        return Err(listener_error("start passive input listener", error));
    }
    // Native input is optional when the host cannot provide a passive hook (for
    // example no X11 RECORD display or a denied macOS event tap). Do not invent
    // samples or fail an otherwise-valid screen capture.
    Ok(())
}

#[cfg(test)]
#[path = "input_listener_tests.rs"]
mod tests;
