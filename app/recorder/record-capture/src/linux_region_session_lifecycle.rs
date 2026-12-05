//! Shared end-of-life checks for a pending Linux Region owner.

use crate::linux_portal;
use crate::linux_region_portal::unavailable;
use crate::linux_region_session::LinuxRegionSession;
use crate::linux_runtime::shared_runtime;
use record_core::Result;
use std::sync::atomic::Ordering;
use std::time::Instant;

impl LinuxRegionSession {
    pub(super) fn ensure_not_canceled(&self) -> Result<()> {
        if self.preview_stop.load(Ordering::Acquire) {
            return Err(unavailable(
                "Area selection was canceled or expired. Choose it again.",
                "the Region preview owner was stopped",
            ));
        }
        Ok(())
    }

    pub(super) fn ensure_live(&self) -> Result<()> {
        if Instant::now() >= self.expires_at {
            return Err(unavailable(
                "This area selection expired. Choose the area again.",
                "Region selection exceeded 90 seconds",
            ));
        }
        if self.geometry.invalidated() || self.mailbox.terminal().is_some() {
            return Err(unavailable(
                "The shared display changed or closed. Choose it again.",
                "Region PipeWire preview ended or changed size",
            ));
        }
        if self
            .session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_none()
        {
            return Err(unavailable(
                "The shared display is no longer available. Choose it again.",
                "Region portal session closed",
            ));
        }
        Ok(())
    }

    pub(super) fn stop_preview(&mut self) {
        self.preview_stop.store(true, Ordering::Release);
        if let Some(worker) = self.preview_worker.take() {
            if worker.join().is_err() {
                self.geometry.source_lost();
            }
        }
    }
}

impl Drop for LinuxRegionSession {
    fn drop(&mut self) {
        self.stop_preview();
        self.watcher.take();
        let owned = self
            .session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(owned) = owned {
            if let Ok(runtime) = shared_runtime() {
                runtime.spawn(async move {
                    linux_portal::close_session(&owned).await;
                });
            }
        }
    }
}
