//! Retain only the first passive pointer seed while the backend opens its clock.
//! No key/click/move/scroll event is deferred across a pause.
use super::*;
use std::sync::atomic::Ordering;

pub(super) struct PendingSeed {
    at: Instant,
    t_ms: u64,
    point: Option<(f64, f64)>,
}

pub(super) fn read_initial(
    state: &Arc<Mutex<InputState>>,
    clock: &InputClock,
    timestamp_ms: Option<u64>,
    read: impl FnOnce() -> Option<(f64, f64)>,
) {
    let at = Instant::now();
    let Some(origin) = clock.origin() else {
        return;
    };
    if at < origin {
        return;
    }
    let preparing = clock
        .gate()
        .is_some_and(|gate| gate.last_recording_started_at().is_none());
    if !preparing && clock.elapsed_ms(at).is_none() {
        return;
    }
    let point = read();
    let observed_at = Instant::now();
    let mut state_guard = state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !state_guard.accepting || state_guard.pause_seen.load(Ordering::Acquire) {
        return;
    }
    let t_ms = timestamp_ms.unwrap_or_else(|| clock.raw_ms(observed_at).unwrap_or(0));
    if clock.elapsed_ms(at).is_some() {
        seed_initial_position(&mut state_guard.input, t_ms, point);
        return;
    }
    if !preparing
        || clock
            .gate()
            .is_none_or(|gate| gate.last_recording_started_at().is_some())
    {
        return;
    }
    state_guard.initial_seed = Some(PendingSeed { at, t_ms, point });
    drop(state_guard);
    let state = Arc::downgrade(state);
    let clock = clock.clone();
    // This worker owns no native hook. Weak ownership ends it after capture
    // teardown; the append mutex and pause observer retain the same barrier.
    let _ = std::thread::Builder::new()
        .name("cut-initial-input-position".into())
        .spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                {
                    let Some(state) = state.upgrade() else {
                        return;
                    };
                    let mut state = state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if !state.accepting {
                        return;
                    } // The final snapshot owns a sealed no-pause seed.
                    if state.pause_seen.load(Ordering::Acquire) {
                        state.initial_seed = None;
                        return;
                    }
                    if clock
                        .gate()
                        .is_some_and(|gate| gate.last_recording_started_at().is_some())
                    {
                        flush_initial(&mut state, &clock, false);
                        return;
                    }
                    if Instant::now() >= deadline {
                        state.initial_seed = None;
                        return;
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
}

pub(super) fn flush_initial(state: &mut InputState, clock: &InputClock, finishing: bool) {
    let Some(seed) = state.initial_seed.take() else {
        return;
    };
    if state.pause_seen.load(Ordering::Acquire) {
        return;
    }
    let started = clock
        .gate()
        .and_then(crate::PauseGate::last_recording_started_at);
    if started.is_none() {
        state.initial_seed = Some(seed);
        return;
    }
    if started != clock.origin() {
        return;
    }
    if !finishing && clock.elapsed_ms(seed.at).is_none() {
        return;
    }
    seed_initial_position(&mut state.input, seed.t_ms, seed.point);
}
