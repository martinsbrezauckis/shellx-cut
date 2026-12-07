//! Start-time construction of the native H.264 writer, with a bounded wait.

use std::path::Path;
use std::time::Duration;

use record_core::{error_codes, RecordError};

use super::NativeSegment;

/// How long Start waits for AVFoundation to build the H.264 writer. Measured on
/// a macOS virtual machine (2026-12-06): the first writer of a process takes about 30
/// seconds there and later ones about 1 ms, so the limit stays well above that
/// slow-but-working case; only a construction that never returns is refused.
const WRITER_START_LIMIT: Duration = Duration::from_secs(90);

/// The one error Start gives when the writer cannot be made. Its sentence and
/// next step are chosen by Cut and never carry native framework text or a path.
fn writer_start_error() -> RecordError {
    RecordError::new(
        error_codes::CAPTURE,
        "Cut could not start the screen recording because the macOS video writer did not start.",
        "macOS video writer start timed out or was refused",
    )
    .with_action(
        "Close other apps that record the screen or use the camera, then press Record again. \
         If it keeps happening, restart ShellX Cut or your Mac.",
    )
}

impl NativeSegment {
    /// Builds the native writer for Start with a bounded wait. A writer that
    /// cannot be made, or does not come back in time, refuses Start with the
    /// fixed Cut error; a writer that arrives late is released by its drop.
    pub(crate) fn start(
        path: &Path,
        width: u32,
        height: u32,
        fps: u32,
    ) -> Result<Self, RecordError> {
        let path = path.to_path_buf();
        Self::start_within(WRITER_START_LIMIT, move || {
            Self::new(&path, width, height, fps)
        })
    }

    fn start_within(
        limit: Duration,
        create: impl FnOnce() -> Result<Self, String> + Send + 'static,
    ) -> Result<Self, RecordError> {
        match crate::bounded_start::run_bounded(limit, create) {
            Some(Ok(segment)) => Ok(segment),
            _ => Err(writer_start_error()),
        }
    }
}

#[cfg(test)]
#[path = "../macos_screen_writer_start_tests.rs"]
mod tests;
