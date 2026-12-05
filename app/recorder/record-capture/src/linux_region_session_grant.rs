//! The consumed Linux Region portal grant used by capture and checkpoint rotation.

use crate::linux_portal;
use crate::linux_region_portal::{unavailable, PortalGeometry};
use crate::linux_region_session_geometry::{LinuxRegionValidity, RegionFrameGeometry};
use crate::linux_region_session_watch::SessionClosedWatcher;
use crate::linux_runtime::{cap_err, shared_runtime};
use ashpd::desktop::screencast::Screencast;
use ashpd::desktop::Session;
use record_core::Result;
use std::os::fd::OwnedFd;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

/// Capture owns the original session. Checkpoint rotations reopen only its
/// remote, never a new sharing request or an unrelated desktop node.
pub struct LinuxRegionCaptureGrant {
    pub(super) session: Option<Arc<Session<Screencast>>>,
    pub(super) initial_remote: Option<OwnedFd>,
    pub(super) node: u32,
    pub(super) source_serial: u64,
    pub(super) position: Option<(i32, i32)>,
    pub(super) logical_size: Option<(i32, i32)>,
    pub(super) stream_size: (u32, u32),
    pub(super) geometry: RegionFrameGeometry,
    pub(super) watcher: Option<SessionClosedWatcher>,
}

impl LinuxRegionCaptureGrant {
    pub fn node(&self) -> u32 {
        self.node
    }
    pub fn source_serial(&self) -> u64 {
        self.source_serial
    }
    pub(crate) fn portal_geometry(&self) -> PortalGeometry {
        (self.position, self.logical_size)
    }
    pub fn stream_size(&self) -> (u32, u32) {
        self.stream_size
    }
    pub fn validity(&self) -> LinuxRegionValidity {
        self.geometry.validity()
    }
    pub fn take_initial_remote(&mut self) -> Option<OwnedFd> {
        self.initial_remote.take()
    }
    pub fn validate_stream_size(&self, observed: (u32, u32)) -> Result<()> {
        if self.geometry.invalidated() || self.stream_size != observed {
            return Err(unavailable(
                "The shared display changed. Stop and save what was recorded.",
                "Region PipeWire frame dimensions changed",
            ));
        }
        Ok(())
    }
    /// Finish the take and await portal cleanup after the last encoder closes.
    pub async fn close(&mut self) {
        self.geometry.source_lost();
        self.watcher.take();
        if let Some(session) = self.session.take() {
            linux_portal::close_session(&session).await;
        }
    }

    pub async fn reopen_remote(&self, stop: &AtomicBool) -> Result<OwnedFd> {
        if self.geometry.invalidated() {
            return Err(unavailable(
                "The shared display closed. Stop and save what was recorded.",
                "ScreenCast session closed before checkpoint rotation",
            ));
        }
        let session = self.session.as_ref().ok_or_else(|| {
            unavailable(
                "The shared display closed. Stop and save what was recorded.",
                "Region portal session closed",
            )
        })?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let proxy = linux_portal::await_pre_first_frame(
            "reconnect same Region portal",
            stop,
            deadline,
            async {
                Screencast::new()
                    .await
                    .map_err(|e| cap_err("reconnect Region portal", e))
            },
        )
        .await?;
        linux_portal::await_pre_first_frame(
            "reopen same Region PipeWire session",
            stop,
            deadline,
            async {
                proxy
                    .open_pipe_wire_remote(session, Default::default())
                    .await
                    .map_err(|e| cap_err("reopen same Region PipeWire session", e))
            },
        )
        .await
    }
}

impl Drop for LinuxRegionCaptureGrant {
    fn drop(&mut self) {
        self.geometry.source_lost();
        self.watcher.take();
        if let Some(session) = self.session.take() {
            if let Ok(runtime) = shared_runtime() {
                runtime.spawn(async move {
                    linux_portal::close_session(&session).await;
                });
            }
        }
    }
}
