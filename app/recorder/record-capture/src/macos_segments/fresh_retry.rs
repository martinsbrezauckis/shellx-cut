//! The still-picture request after Resume: how a failed OS screenshot is
//! handled. Kept free of ScreenCaptureKit types so the rules can be tested.

use std::time::{Duration, Instant};

/// Total time the worker may spend on screenshot tries. It stays below the
/// five seconds after which `FreshFrame::poll` reports a stalled request.
pub(super) const REFRESH_BUDGET: Duration = Duration::from_millis(4000);
/// Pause between two tries. Tries are sequential on one worker thread, so
/// never more than one OS request is in flight.
pub(super) const REFRESH_PAUSE: Duration = Duration::from_millis(250);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refresh<T> {
    /// The OS returned a picture for this interval.
    Picture(T),
    /// The interval ended (Pause, Stop or a later Resume) while trying.
    Stale,
    /// A failed screenshot, but the resumed stream delivered a frame itself.
    StreamDelivered,
    /// Every try inside the budget failed and no frame arrived.
    Failed,
}

pub(super) fn capture_with_retry<T, E>(
    mut capture: impl FnMut() -> Result<T, E>,
    mut interval_alive: impl FnMut() -> bool,
    mut stream_delivered: impl FnMut() -> bool,
    budget: Duration,
    pause: Duration,
) -> Refresh<T> {
    let started = Instant::now();
    loop {
        let sample = capture();
        if !interval_alive() {
            return Refresh::Stale;
        }
        if let Ok(picture) = sample {
            return Refresh::Picture(picture);
        }
        if stream_delivered() {
            return Refresh::StreamDelivered;
        }
        if started.elapsed() + pause >= budget {
            return Refresh::Failed;
        }
        std::thread::sleep(pause);
        if !interval_alive() {
            return Refresh::Stale;
        }
        if stream_delivered() {
            return Refresh::StreamDelivered;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const BUDGET: Duration = Duration::from_millis(400);
    const PAUSE: Duration = Duration::from_millis(20);

    #[test]
    fn a_failed_screenshot_is_retried_until_one_succeeds() {
        let tries = Cell::new(0);
        let outcome = capture_with_retry(
            || {
                tries.set(tries.get() + 1);
                if tries.get() < 3 {
                    Err("sck")
                } else {
                    Ok(7)
                }
            },
            || true,
            || false,
            BUDGET,
            PAUSE,
        );
        assert_eq!(outcome, Refresh::Picture(7));
        assert_eq!(tries.get(), 3);
    }

    #[test]
    fn a_failed_screenshot_after_the_stream_delivered_a_frame_is_not_a_refusal() {
        let outcome = capture_with_retry(|| Err::<u8, _>("sck"), || true, || true, BUDGET, PAUSE);
        assert_eq!(outcome, Refresh::StreamDelivered);
    }

    #[test]
    fn a_frame_that_arrives_during_the_pauses_ends_the_tries() {
        let tries = Cell::new(0);
        let outcome = capture_with_retry(
            || {
                tries.set(tries.get() + 1);
                Err::<u8, _>("sck")
            },
            || true,
            || tries.get() >= 2,
            BUDGET,
            PAUSE,
        );
        assert_eq!(outcome, Refresh::StreamDelivered);
        assert_eq!(tries.get(), 2);
    }

    #[test]
    fn tries_stop_at_the_budget_and_the_refusal_stays() {
        let tries = Cell::new(0);
        let started = Instant::now();
        let outcome = capture_with_retry(
            || {
                tries.set(tries.get() + 1);
                Err::<u8, _>("sck")
            },
            || true,
            || false,
            BUDGET,
            PAUSE,
        );
        assert_eq!(outcome, Refresh::Failed);
        assert!(tries.get() > 1, "a failed screenshot must be retried");
        assert!(started.elapsed() < BUDGET + Duration::from_millis(300));
    }

    #[test]
    fn an_ended_interval_stops_the_tries_and_admits_nothing() {
        let tries = Cell::new(0);
        let outcome = capture_with_retry(
            || {
                tries.set(tries.get() + 1);
                Err::<u8, _>("sck")
            },
            || tries.get() < 2,
            || false,
            BUDGET,
            PAUSE,
        );
        assert_eq!(outcome, Refresh::Stale);
        assert_eq!(tries.get(), 2);
    }

    #[test]
    fn a_late_picture_of_an_ended_interval_is_stale() {
        let outcome = capture_with_retry(|| Ok::<_, &str>(1), || false, || false, BUDGET, PAUSE);
        assert_eq!(outcome, Refresh::Stale);
    }
}
