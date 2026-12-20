use super::*;
use std::sync::atomic::Ordering;

fn setup_error() -> record_core::RecordError {
    record_core::RecordError::new(
        record_core::error_codes::CAPTURE,
        "choose paused portal source",
        "This recording is ending. The new shared source was released.",
    )
}

#[cfg(target_os = "linux")]
#[test]
fn stop_while_choosing_explains_that_the_recording_ended() {
    let stop = AtomicBool::new(true);
    let error = paused_portal_error(setup_error(), &stop);
    assert_eq!(error.code, cut_core::error_codes::CONFLICT);
    assert_eq!(
        error.message,
        "The recording ended while choosing a screen."
    );
    assert_eq!(
        error.cause,
        "The recording ended before a new source was chosen."
    );
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("Start a new recording to share a screen.")
    );
}

#[cfg(target_os = "linux")]
#[test]
fn picker_cancel_keeps_the_take_paused_with_a_retry_action() {
    let stop = AtomicBool::new(false);
    let cancelled = record_core::RecordError::new(
        "screen_share_cancelled",
        "screen sharing question was closed without a choice",
        "screen sharing question was closed without a choice",
    );
    let error = paused_portal_error(cancelled, &stop);
    assert_eq!(error.code, "screen_share_cancelled");
    assert_eq!(error.message, "No new screen was chosen.");
    assert_eq!(
        error.cause,
        "The sharing dialog closed. This recording is still paused."
    );
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("Choose a screen or window again, or Stop and save the recorded part.")
    );
}

#[cfg(target_os = "linux")]
#[test]
fn other_portal_errors_keep_the_existing_safe_mapping() {
    let stop = AtomicBool::new(false);
    let error = paused_portal_error(setup_error(), &stop);
    let original = super::super::record_err(setup_error());
    assert_eq!(error.code, original.code);
    assert_eq!(error.message, original.message);
    assert_eq!(error.cause, original.cause);
    assert_eq!(error.suggested_action, original.suggested_action);
    stop.store(true, Ordering::Release);
    let denied = record_core::RecordError::new("screen_share_denied", "denied", "native secret");
    let error = paused_portal_error(denied, &stop);
    assert_eq!(error.code, "screen_share_denied");
    assert!(!error.cause.contains("native secret"));
}

#[cfg(target_os = "linux")]
#[test]
fn stop_wait_and_concurrent_cancel_have_terminal_precedence() {
    let stop = AtomicBool::new(true);
    let wait = record_core::RecordError::new(
        record_core::error_codes::CAPTURE,
        "screen capture stopped before the first frame",
        "screen_record.stop interrupted portal setup at confirm paused portal source",
    );
    assert_eq!(
        paused_portal_error(wait, &stop).code,
        cut_core::error_codes::CONFLICT
    );
    let cancel = record_core::RecordError::new(
        "screen_share_cancelled",
        "screen sharing question was closed without a choice",
        "screen sharing question was closed without a choice",
    );
    assert_eq!(
        paused_portal_error(cancel, &stop).code,
        cut_core::error_codes::CONFLICT
    );
    let other = record_core::RecordError::new(
        record_core::error_codes::CAPTURE,
        "portal setup failed",
        "internal native detail",
    );
    let mapped = paused_portal_error(other, &stop);
    assert_eq!(mapped.code, record_core::error_codes::CAPTURE);
    assert!(!mapped.cause.contains("internal native detail"));
}
