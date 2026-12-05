//! Keep the reason for an unexpected region stream stop with its saved prefix.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use screencapturekit::error::{SCError, SCStreamErrorCode};

pub(crate) struct RegionTerminalNote {
    out_dir: PathBuf,
    note: Arc<Mutex<Option<String>>>,
    published: bool,
}

#[derive(Clone)]
pub(crate) struct RegionTerminalSink(Arc<Mutex<Option<String>>>);

impl RegionTerminalSink {
    pub(crate) fn has_failure(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }

    pub(crate) fn record_display_changed(&self) {
        let mut stored = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if stored.is_none() {
            *stored = Some("The selected area stopped recording early because its display changed mode or scale. Any saved part is kept. Restore the display, then choose the area again.".into());
        }
    }

    pub(crate) fn record_if_unexpected(&self, error: &SCError, stop: &AtomicBool) {
        if stop.load(Ordering::Acquire) {
            return;
        }
        let mut stored = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if stored.is_none() {
            // This happens before the caller releases its stop flag. Keep the
            // callback free of file I/O so the screen writer can stop promptly.
            *stored = Some(region_terminal_note(error));
        }
    }
}

impl RegionTerminalNote {
    pub(crate) fn new(out_dir: &str) -> Self {
        Self {
            out_dir: PathBuf::from(out_dir),
            note: Arc::new(Mutex::new(None)),
            published: false,
        }
    }

    pub(crate) fn sink(&self) -> RegionTerminalSink {
        RegionTerminalSink(self.note.clone())
    }

    pub(crate) fn note(&self) -> Option<String> {
        self.note
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn published_with_take(&mut self) {
        self.published = true;
    }

    pub(crate) fn discard_without_take(&mut self) {
        // A pre-start refusal has no saved prefix to accompany a stop note.
        self.published = true;
    }
}

impl Drop for RegionTerminalNote {
    fn drop(&mut self) {
        if !self.published {
            if let Some(note) = self.note() {
                // Only the capture owner writes notes. This path retains the
                // reason when finalization returns before normal publication.
                crate::capture_notes::publish(&self.out_dir, &[note]);
            }
        }
    }
}

/// No raw native diagnostics or display identifiers enter a take note.
fn region_terminal_note(error: &SCError) -> String {
    let reason = match error {
        SCError::PermissionDenied(_)
        | SCError::SCStreamError { code: SCStreamErrorCode::UserDeclined, .. } =>
            "Screen Recording permission was denied or revoked. Allow it for ShellX Cut in macOS Privacy settings, then choose the area again.",
        SCError::DisplayNotFound(_)
        | SCError::SCStreamError { code: SCStreamErrorCode::NoDisplayList | SCStreamErrorCode::NoCaptureSource, .. } =>
            "The selected display became unavailable. Reconnect it or restore its display mode, then choose the area again.",
        _ => "The selected area could no longer be recorded. Check Screen Recording permission and choose the area again.",
    };
    format!("The selected area stopped recording early. Any saved part is kept. {reason}")
}
