//! Latest bounded native preview frame and terminal reason mailbox.

use std::sync::{Arc, Mutex};

use record_core::Result;

use crate::source_preview::SourcePreviewFrame;
#[cfg(all(target_os = "linux", feature = "capture-linux"))]
use crate::source_preview_bitmap::SourcePreviewPixelFormat;
use crate::CaptureRegion;

#[derive(Clone, Debug, Default)]
pub struct SourcePreviewMailbox(Arc<Mutex<SourcePreviewMailboxState>>);

#[derive(Clone, Debug, Default)]
struct SourcePreviewMailboxState {
    frame: Option<SourcePreviewFrame>,
    terminal: Option<SourcePreviewMailboxTerminal>,
    terminal_reason: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourcePreviewMailboxTerminal {
    SourceLost,
    Unavailable,
    PermissionDenied,
}

#[cfg(all(target_os = "linux", feature = "capture-linux"))]
pub(crate) struct NativeSourcePreviewPixels<'a> {
    pub captured_at_ms: u64,
    pub width: u32,
    pub height: u32,
    pub format: SourcePreviewPixelFormat,
    pub stride: usize,
    pub pixels: &'a [u8],
    pub offset: usize,
}

impl SourcePreviewMailbox {
    #[cfg_attr(
        all(target_os = "linux", not(feature = "source-preview-test-support")),
        allow(
            dead_code,
            reason = "PipeWire uses the generic pixel path; BGRA callbacks belong to Windows/macOS adapters"
        )
    )]
    pub(crate) fn publish_bgra(
        &self,
        captured_at_ms: u64,
        width: u32,
        height: u32,
        stride: usize,
        pixels: &[u8],
        region: Option<CaptureRegion>,
    ) -> Result<()> {
        let frame = SourcePreviewFrame::new(
            captured_at_ms,
            crate::source_preview_bitmap::bgra_bmp(width, height, stride, pixels, region)?,
        )?;
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.terminal.is_none() {
            state.frame = Some(frame);
        }
        Ok(())
    }

    #[cfg(all(target_os = "linux", feature = "capture-linux"))]
    pub(crate) fn publish_native_pixels(
        &self,
        pixels: NativeSourcePreviewPixels<'_>,
    ) -> Result<()> {
        let frame = SourcePreviewFrame::new(
            pixels.captured_at_ms,
            crate::source_preview_bitmap::native_bmp(
                pixels.width,
                pixels.height,
                pixels.format,
                pixels.stride,
                pixels.pixels,
                pixels.offset,
                None,
            )?,
        )?;
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.terminal.is_none() {
            state.frame = Some(frame);
        }
        Ok(())
    }

    pub fn latest(&self) -> Option<SourcePreviewFrame> {
        let state = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state
            .terminal
            .is_none()
            .then(|| state.frame.clone())
            .flatten()
    }

    #[cfg_attr(
        target_os = "linux",
        allow(
            dead_code,
            reason = "only Windows/macOS adapters report a formerly admitted source closing"
        )
    )]
    pub(crate) fn mark_source_lost(&self) {
        self.mark_terminal(SourcePreviewMailboxTerminal::SourceLost);
    }

    #[cfg(any(
        test,
        all(windows, feature = "capture-windows"),
        all(unix, any(feature = "capture-macos", feature = "capture-linux"))
    ))]
    pub(crate) fn mark_unavailable(&self) {
        self.mark_terminal(SourcePreviewMailboxTerminal::Unavailable);
    }

    #[cfg(all(target_os = "linux", feature = "capture-linux"))]
    pub(crate) fn mark_unavailable_with_reason(&self, reason: impl Into<String>) {
        self.mark_terminal_with_reason(SourcePreviewMailboxTerminal::Unavailable, reason.into());
    }

    #[cfg(all(target_os = "linux", feature = "capture-linux"))]
    pub(crate) fn mark_permission_denied_with_reason(&self, reason: impl Into<String>) {
        self.mark_terminal_with_reason(
            SourcePreviewMailboxTerminal::PermissionDenied,
            reason.into(),
        );
    }

    #[cfg(any(
        test,
        feature = "source-preview-test-support",
        all(target_os = "macos", feature = "capture-macos")
    ))]
    pub(crate) fn mark_permission_denied(&self) {
        self.mark_terminal(SourcePreviewMailboxTerminal::PermissionDenied);
    }

    fn mark_terminal(&self, terminal: SourcePreviewMailboxTerminal) {
        self.mark_terminal_with_reason(terminal, String::new());
    }

    fn mark_terminal_with_reason(&self, terminal: SourcePreviewMailboxTerminal, reason: String) {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.terminal.is_none() {
            state.terminal = Some(terminal);
            state.terminal_reason = (!reason.is_empty()).then_some(reason);
        }
        state.frame = None;
    }

    pub fn terminal(&self) -> Option<SourcePreviewMailboxTerminal> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .terminal
    }

    pub fn terminal_reason(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .terminal_reason
            .clone()
    }

    pub fn source_lost(&self) -> bool {
        self.terminal() == Some(SourcePreviewMailboxTerminal::SourceLost)
    }

    pub fn unavailable(&self) -> bool {
        self.terminal() == Some(SourcePreviewMailboxTerminal::Unavailable)
    }

    pub fn permission_denied(&self) -> bool {
        self.terminal() == Some(SourcePreviewMailboxTerminal::PermissionDenied)
    }

    pub(crate) fn clear(&self) {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .frame = None;
    }
}
