//! Publish Wayland capture-clock output on the compact take timeline.

use crate::cursor_correlation::PipewireCursorCapture;
use record_recovery::PauseSpans;

pub(crate) fn compact_output(
    last_end_ms: u64,
    mut cursor: Option<PipewireCursorCapture>,
    pauses: &PauseSpans,
    shared_stop_ms: u64,
    screen_ended: bool,
) -> (u64, Option<PipewireCursorCapture>) {
    // Converting each native journal endpoint to milliseconds can place the
    // compact prefix a millisecond beyond the shared, exact monotonic Stop.
    // The verified screen may also have ended earlier than the whole take.
    let screen_end_ms = pauses.compact(last_end_ms).min(shared_stop_ms);
    if let Some(cursor) = cursor.as_mut() {
        compact_cursor(cursor, pauses);
        cursor.capture_end_ms = cursor.capture_end_ms.min(screen_end_ms);
        cursor.metadata.retain(|sample| sample.t_ms < screen_end_ms);
        cursor.invalidations.retain(|&at| at < screen_end_ms);
        cursor.segments.retain_mut(|segment| {
            segment.end_ms = segment.end_ms.min(screen_end_ms);
            segment.start_ms < segment.end_ms
        });
    }
    let take_end_ms = if screen_ended {
        shared_stop_ms
    } else {
        screen_end_ms
    };
    (take_end_ms, cursor)
}

pub(crate) fn compact_cursor(cursor: &mut PipewireCursorCapture, pauses: &PauseSpans) {
    for sample in &mut cursor.metadata {
        sample.t_ms = pauses.compact(sample.t_ms);
    }
    for at in &mut cursor.invalidations {
        *at = pauses.compact(*at);
    }
    for segment in &mut cursor.segments {
        segment.start_ms = pauses.compact(segment.start_ms);
        segment.end_ms = pauses.compact(segment.end_ms);
    }
    cursor.capture_start_ms = pauses.compact(cursor.capture_start_ms);
    cursor.capture_end_ms = pauses.compact(cursor.capture_end_ms);
}
