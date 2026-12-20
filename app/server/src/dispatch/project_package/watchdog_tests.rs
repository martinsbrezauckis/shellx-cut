use super::*;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

fn poll_once<T: Send + 'static>(
    future: Pin<&mut impl Future<Output = Result<T, CutError>>>,
) -> Poll<Result<T, CutError>> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

#[tokio::test(start_paused = true)]
async fn progress_sent_before_inactivity_deadline_survives_late_watchdog_poll() {
    let (activity, rx) = PackageActivity::channel();
    let (finish_tx, finish_rx) = tokio::sync::oneshot::channel();
    let work = async move {
        finish_rx.await.unwrap();
        Ok(())
    };
    let bounded = await_bounded_package_work(
        Duration::from_millis(100),
        Duration::from_millis(500),
        rx,
        work,
    );
    tokio::pin!(bounded);
    assert!(poll_once(bounded.as_mut()).is_pending());

    tokio::time::advance(Duration::from_millis(80)).await;
    activity.mark();
    tokio::time::advance(Duration::from_millis(50)).await;
    assert!(
        poll_once(bounded.as_mut()).is_pending(),
        "progress at 80 ms must not time out when the watchdog next polls at 130 ms"
    );

    let mut current_ms = 130;
    for (mark_at, poll_at) in [(160, 210), (240, 290)] {
        tokio::time::advance(Duration::from_millis(mark_at - current_ms)).await;
        activity.mark();
        tokio::time::advance(Duration::from_millis(poll_at - mark_at)).await;
        assert!(
            poll_once(bounded.as_mut()).is_pending(),
            "valid progress across multiple inactivity windows must remain active at {poll_at} ms"
        );
        current_ms = poll_at;
    }

    finish_tx.send(()).unwrap();
    assert!(matches!(poll_once(bounded.as_mut()), Poll::Ready(Ok(()))));
}

#[tokio::test(start_paused = true)]
async fn coalesced_progress_cannot_hide_a_real_inactivity_gap() {
    let (activity, rx) = PackageActivity::channel();
    let bounded = await_bounded_package_work(
        Duration::from_millis(100),
        Duration::from_millis(500),
        rx,
        std::future::pending::<Result<(), CutError>>(),
    );
    tokio::pin!(bounded);
    assert!(poll_once(bounded.as_mut()).is_pending());

    tokio::time::advance(Duration::from_millis(80)).await;
    activity.mark();
    tokio::time::advance(Duration::from_millis(120)).await;
    activity.mark();
    let Poll::Ready(Err(error)) = poll_once(bounded.as_mut()) else {
        panic!("a 120 ms gap must fail even when the latest mark is fresh");
    };
    assert_eq!(error.cause, "The package stopped making progress.");
}

#[tokio::test(start_paused = true)]
async fn progress_at_the_inactivity_deadline_is_too_late() {
    let (activity, rx) = PackageActivity::channel();
    let bounded = await_bounded_package_work(
        Duration::from_millis(100),
        Duration::from_millis(500),
        rx,
        std::future::pending::<Result<(), CutError>>(),
    );
    tokio::pin!(bounded);
    assert!(poll_once(bounded.as_mut()).is_pending());

    tokio::time::advance(Duration::from_millis(100)).await;
    activity.mark();
    let Poll::Ready(Err(error)) = poll_once(bounded.as_mut()) else {
        panic!("a mark at the exact deadline must not revive the job");
    };
    assert_eq!(error.cause, "The package stopped making progress.");
}

#[tokio::test(start_paused = true)]
async fn coalesced_valid_progress_still_obeys_absolute_maximum() {
    let (activity, rx) = PackageActivity::channel();
    let bounded = await_bounded_package_work(
        Duration::from_millis(100),
        Duration::from_millis(250),
        rx,
        std::future::pending::<Result<(), CutError>>(),
    );
    tokio::pin!(bounded);
    assert!(poll_once(bounded.as_mut()).is_pending());

    for _ in 0..3 {
        tokio::time::advance(Duration::from_millis(80)).await;
        activity.mark();
    }
    assert!(poll_once(bounded.as_mut()).is_pending());
    tokio::time::advance(Duration::from_millis(20)).await;
    let Poll::Ready(Err(error)) = poll_once(bounded.as_mut()) else {
        panic!("maximum must still fire after continuous progress");
    };
    assert_eq!(
        error.cause,
        "The package took longer than the maximum allowed time."
    );
}
