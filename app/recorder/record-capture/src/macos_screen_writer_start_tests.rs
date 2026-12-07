use super::*;
use std::sync::mpsc;
use std::time::Instant;

/// Start with a writer that never comes back: Start refuses within the limit
/// with Cut's fixed sentence and a next step, and carries no outside text.
#[test]
fn start_refuses_with_a_fixed_sentence_when_the_writer_never_comes_back() {
    let (release, wait) = mpsc::channel::<()>();
    let started = Instant::now();
    let refused = NativeSegment::start_within(Duration::from_millis(100), move || {
        let _ = wait.recv(); // stalled stand-in for AVAssetWriter construction
        Err("AVFoundation says /private/var/secret/path failed".to_string())
    })
    .err()
    .expect("a stalled writer must refuse Start");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "Start waits a bounded time"
    );
    assert_eq!(refused.code, error_codes::CAPTURE);
    assert_eq!(refused.message, writer_start_error().message);
    assert_eq!(refused.cause, writer_start_error().cause);
    assert!(refused
        .suggested_action
        .as_deref()
        .is_some_and(|step| step.contains("press Record again")));
    for text in [
        &refused.message,
        &refused.cause,
        refused.suggested_action.as_deref().unwrap(),
    ] {
        assert!(
            !text.contains("AVFoundation") && !text.contains("/private"),
            "no outside text: {text}"
        );
    }
    drop(release);
}

/// A writer the system refuses gives the same fixed sentence, not its text.
#[test]
fn start_hides_native_error_text_when_the_writer_is_refused() {
    let refused = NativeSegment::start_within(Duration::from_secs(5), || {
        Err("AVAssetWriter error -11800 at /Users/someone/take.mov".to_string())
    })
    .err()
    .expect("a refused writer must refuse Start");
    assert_eq!(refused, writer_start_error());
}

/// A real native writer is built through the bounded wait on this machine,
/// well inside the limit, and released again.
#[test]
fn start_builds_a_real_writer_inside_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let began = Instant::now();
    let segment = NativeSegment::start(&dir.path().join("start.mp4"), 256, 144, 30)
        .expect("a real writer starts");
    assert!(began.elapsed() < WRITER_START_LIMIT);
    drop(segment);
}
