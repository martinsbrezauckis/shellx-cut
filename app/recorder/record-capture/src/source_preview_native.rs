//! In-process native source-preview session and latest-frame mailbox.

use record_core::{error_codes, RecordError, Result};
use serde::Serialize;

#[cfg(all(target_os = "linux", feature = "capture-linux"))]
pub use crate::linux_region_preview::start_linux_region_preview;
use crate::source_preview::{SourcePreviewFrame, SourcePreviewRequest};
use crate::CaptureRegion;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SourcePreviewCapability {
    Available {
        /// `exact` accepts only the current opaque monitor/window id; `portal`
        /// requires a fresh user choice in the Linux system picker.
        source_selection: SourcePreviewSelectionMode,
    },
    Unsupported {
        prerequisite: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourcePreviewSelectionMode {
    Exact,
    Portal,
}

#[path = "source_preview_native_mailbox.rs"]
mod mailbox;
#[cfg(all(target_os = "linux", feature = "capture-linux"))]
pub(crate) use mailbox::NativeSourcePreviewPixels;
pub use mailbox::{SourcePreviewMailbox, SourcePreviewMailboxTerminal};

pub struct NativeSourcePreviewSession {
    pub generation: u64,
    pub(super) mailbox: SourcePreviewMailbox,
    stop: Option<Box<dyn FnOnce() -> Result<()> + Send>>,
    #[cfg(all(target_os = "linux", feature = "capture-linux"))]
    pub(super) region: Option<crate::linux_region_preview::LinuxRegionPreviewOwner>,
}

impl NativeSourcePreviewSession {
    #[cfg(any(
        test,
        feature = "source-preview-test-support",
        all(windows, feature = "capture-windows"),
        all(unix, any(feature = "capture-macos", feature = "capture-linux"))
    ))]
    pub(crate) fn new(
        generation: u64,
        mailbox: SourcePreviewMailbox,
        stop: impl FnOnce() -> Result<()> + Send + 'static,
    ) -> Self {
        Self {
            generation,
            mailbox,
            stop: Some(Box::new(stop)),
            #[cfg(all(target_os = "linux", feature = "capture-linux"))]
            region: None,
        }
    }

    pub fn latest_frame(&self) -> Option<SourcePreviewFrame> {
        self.mailbox.latest()
    }

    pub fn source_lost(&self) -> bool {
        self.mailbox.source_lost()
    }

    pub fn unavailable(&self) -> bool {
        self.mailbox.unavailable()
    }

    pub fn terminal(&self) -> Option<SourcePreviewMailboxTerminal> {
        self.mailbox.terminal()
    }

    pub fn terminal_reason(&self) -> Option<String> {
        self.mailbox.terminal_reason()
    }

    pub fn permission_denied(&self) -> bool {
        self.mailbox.permission_denied()
    }

    pub fn stop(&mut self) -> Result<()> {
        self.mailbox.clear();
        self.stop
            .take()
            .map(|stop| stop())
            .transpose()?
            .unwrap_or(());
        Ok(())
    }
}

impl Drop for NativeSourcePreviewSession {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[cfg(feature = "source-preview-test-support")]
#[doc(hidden)]
pub mod test_support {
    use super::*;

    #[doc(hidden)]
    pub struct SourcePreviewTestMailbox {
        mailbox: SourcePreviewMailbox,
    }

    impl Default for SourcePreviewTestMailbox {
        fn default() -> Self {
            Self::new()
        }
    }

    impl SourcePreviewTestMailbox {
        pub fn new() -> Self {
            Self {
                mailbox: SourcePreviewMailbox::default(),
            }
        }

        pub fn session(&self, generation: u64) -> NativeSourcePreviewSession {
            NativeSourcePreviewSession::new(generation, self.mailbox.clone(), || Ok(()))
        }

        pub fn failing_stop_session(&self, generation: u64) -> NativeSourcePreviewSession {
            NativeSourcePreviewSession::new(generation, self.mailbox.clone(), || {
                Err(RecordError::new(
                    error_codes::CAPTURE,
                    "stop native source preview",
                    "test native close failure",
                ))
            })
        }

        pub fn publish_bgra(
            &self,
            captured_at_ms: u64,
            width: u32,
            height: u32,
            stride: usize,
            pixels: &[u8],
        ) -> Result<()> {
            self.mailbox
                .publish_bgra(captured_at_ms, width, height, stride, pixels, None)
        }

        pub fn mark_permission_denied(&self) {
            self.mailbox.mark_permission_denied();
        }
    }
}

pub fn capability() -> SourcePreviewCapability {
    #[cfg(all(windows, feature = "capture-windows"))]
    {
        return SourcePreviewCapability::Available {
            source_selection: SourcePreviewSelectionMode::Exact,
        };
    }
    #[cfg(all(target_os = "macos", feature = "capture-macos"))]
    {
        return SourcePreviewCapability::Available {
            source_selection: SourcePreviewSelectionMode::Exact,
        };
    }
    #[cfg(all(target_os = "linux", feature = "capture-linux"))]
    {
        return SourcePreviewCapability::Available {
            source_selection: SourcePreviewSelectionMode::Portal,
        };
    }
    #[allow(unreachable_code)]
    SourcePreviewCapability::Unsupported {
        prerequisite: "this build needs a reviewed in-process native preview adapter; Linux requires the capture-linux portal/PipeWire preview owner".into(),
    }
}

pub fn start(
    request: SourcePreviewRequest,
    generation: u64,
    region: Option<CaptureRegion>,
) -> Result<NativeSourcePreviewSession> {
    #[cfg(all(windows, feature = "capture-windows"))]
    {
        return crate::source_preview_windows::start(request, generation, region);
    }
    #[cfg(all(target_os = "macos", feature = "capture-macos"))]
    {
        return crate::source_preview_macos::start(request, generation, region);
    }
    #[cfg(all(target_os = "linux", feature = "capture-linux"))]
    {
        return crate::source_preview_linux::start(request, generation, region);
    }
    #[allow(unreachable_code)]
    {
        let _ = (request, generation, region);
        Err(RecordError::new(
            error_codes::UNIMPLEMENTED,
            "native source preview is unavailable in this recorder build",
            "no in-process native preview adapter is compiled for this platform",
        ))
    }
}
