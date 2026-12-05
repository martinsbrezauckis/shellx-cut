//! Deadlines and typed failures of the two blocking GStreamer state changes.
//!
//! The capture runs inside the engine's process, and `gst_element_set_state`
//! can block without limit (a `pipewiresrc` whose portal stream never delivers
//! waits inside READY->PAUSED). Both transitions therefore run on a helper
//! thread under a deadline (see `linux_gst_capture_native.c`). What is left
//! behind when the deadline passes:
//!
//! - one thread named `cut-gst-state-change`, stuck inside GStreamer, named on
//!   stderr; when its call finally returns it takes the pipeline to NULL and
//!   frees it;
//! - the capture's callback context, deliberately leaked (a small allocation)
//!   because that thread's pipeline may still call into it;
//! - nothing else: the closed fragments that were already published stay in the
//!   take's manifest and are recovered at the next engine start, and the engine
//!   keeps serving every other request.

use std::time::Duration;

use record_core::RecordError;

use crate::linux_runtime::cap_err;

/// A portal stream that never delivers a picture must not hold Start forever.
pub(crate) const START_DEADLINE: Duration = Duration::from_secs(10);
/// Taking the pipeline to NULL normally takes milliseconds.
pub(crate) const STOP_DEADLINE: Duration = Duration::from_secs(10);

/// Stable `message` of the start-deadline error.
pub(crate) const START_TIMED_OUT: &str = "start GStreamer screen capture";
/// Stable `message` of the stop-deadline error.
pub(crate) const STOP_TIMED_OUT: &str = "stop GStreamer screen capture";

fn span(deadline: Duration) -> String {
    if deadline.as_secs() >= 1 {
        format!("{} seconds", deadline.as_secs())
    } else {
        format!("{} milliseconds", deadline.as_millis())
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct StateDeadlines {
    pub(crate) start: Duration,
    pub(crate) stop: Duration,
}

impl Default for StateDeadlines {
    fn default() -> Self {
        Self {
            start: START_DEADLINE,
            stop: STOP_DEADLINE,
        }
    }
}

/// How one bounded state change ended, when it did not simply succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StateFailure {
    /// GStreamer refused the change; the text is its own diagnosis.
    Refused(String),
    /// The deadline passed. The pipeline thread is stranded.
    TimedOut(Duration),
    /// Stop was requested while the pipeline was still starting.
    Cancelled,
}

impl StateFailure {
    pub(crate) fn from_code(code: libc::c_int, deadline: Duration, reason: String) -> Self {
        match code {
            -2 => Self::TimedOut(deadline),
            -3 => Self::Cancelled,
            _ => Self::Refused(reason),
        }
    }

    /// True when the helper thread owns the pipeline now.
    pub(crate) fn is_stranded(&self) -> bool {
        matches!(self, Self::TimedOut(_) | Self::Cancelled)
    }

    pub(crate) fn into_start_error(self) -> RecordError {
        match self {
            Self::Refused(reason) => cap_err(
                START_TIMED_OUT,
                if reason.is_empty() {
                    "failed to start the GStreamer capture pipeline".to_string()
                } else {
                    reason
                },
            ),
            Self::TimedOut(deadline) => cap_err(
                START_TIMED_OUT,
                format!(
                    "the screen was shared but no picture started within {}, so \
                     nothing was recorded. Stop sharing in the system's share control and \
                     start the recording again",
                    span(deadline)
                ),
            ),
            Self::Cancelled => cap_err(
                "capture screen",
                "capture stopped before the first video frame arrived",
            ),
        }
    }

    pub(crate) fn into_stop_error(self) -> RecordError {
        match self {
            Self::Refused(reason) => cap_err(
                STOP_TIMED_OUT,
                if reason.is_empty() {
                    "GStreamer pipeline failed to transition to NULL".to_string()
                } else {
                    reason
                },
            ),
            Self::TimedOut(deadline) => cap_err(
                STOP_TIMED_OUT,
                format!(
                    "the screen capture did not finish within {}. The pieces already \
                     saved stay safe and are recovered when the app starts again; the stuck \
                     capture thread is left behind and the app keeps working",
                    span(deadline)
                ),
            ),
            // Stop is never cancelled by the stop flag; kept total for the match.
            Self::Cancelled => cap_err(STOP_TIMED_OUT, "the screen capture stop was canceled"),
        }
    }
}
