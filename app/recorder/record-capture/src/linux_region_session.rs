//! One consented Linux Monitor stream, previewed and then consumed for Region.
//!

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ashpd::desktop::screencast::Screencast;
use ashpd::desktop::Session;
use record_core::Result;

use crate::linux_portal;
use crate::linux_region_portal::unavailable;
use crate::linux_region_session_geometry::{bmp_size, RegionFrameGeometry};
use crate::linux_region_session_grant::LinuxRegionCaptureGrant;
use crate::linux_region_session_watch::SessionClosedWatcher;
use crate::linux_runtime::{cap_err, shared_runtime};
use crate::source_preview::SourcePreviewFrame;
use crate::source_preview_linux_pipewire::{preview_region, PipewirePreviewRequest};
use crate::source_preview_native::SourcePreviewMailbox;

const SELECTION_LIFETIME: Duration = Duration::from_secs(90);

pub(super) type OwnedPortalSession = Arc<Mutex<Option<Arc<Session<Screencast>>>>>;

pub struct LinuxRegionFrame {
    pub frame: SourcePreviewFrame,
    pub stream_width: u32,
    pub stream_height: u32,
    pub preview_width: u32,
    pub preview_height: u32,
    pub monitor_id: String,
    pub geometry_id: String,
}

pub struct LinuxRegionSession {
    pub(super) session: OwnedPortalSession,
    node: u32,
    position: Option<(i32, i32)>,
    logical_size: Option<(i32, i32)>,
    monitor_id: String,
    geometry_id: String,
    pub(super) expires_at: Instant,
    pub(super) geometry: RegionFrameGeometry,
    pub(super) mailbox: SourcePreviewMailbox,
    pub(super) preview_stop: Arc<AtomicBool>,
    pub(super) preview_worker: Option<JoinHandle<()>>,
    pub(super) watcher: Option<SessionClosedWatcher>,
}

impl LinuxRegionSession {
    pub fn select() -> Result<Self> {
        Self::select_with_stop(Arc::new(AtomicBool::new(false)))
    }

    pub fn select_with_stop(stop: Arc<AtomicBool>) -> Result<Self> {
        Self::select_with_stop_and_mailbox(stop, SourcePreviewMailbox::default())
    }

    pub(crate) fn select_with_stop_and_mailbox(
        stop: Arc<AtomicBool>,
        mailbox: SourcePreviewMailbox,
    ) -> Result<Self> {
        let runtime = shared_runtime()?;
        let (session, node, position, logical_size, remote) =
            super::linux_region_portal::open_monitor_session(runtime, stop.as_ref())?;
        if stop.load(Ordering::Acquire) {
            runtime.spawn(async move {
                linux_portal::close_session(&session).await;
            });
            return Err(unavailable(
                "Area selection was canceled.",
                "the Region sharing request was canceled after consent",
            ));
        }
        let (monitor_id, geometry_id) = match super::linux_region_portal::new_id_pair() {
            Ok(ids) => ids,
            Err(error) => {
                runtime.spawn(async move {
                    linux_portal::close_session(&session).await;
                });
                return Err(error);
            }
        };
        let session = Arc::new(session);
        let geometry = RegionFrameGeometry::default();
        let watcher = SessionClosedWatcher::start(
            runtime,
            session.clone(),
            geometry.clone(),
            mailbox.clone(),
        );
        let watcher = match watcher {
            Ok(watcher) => watcher,
            Err(error) => {
                let doomed = session.clone();
                runtime.spawn(async move {
                    linux_portal::close_session(&doomed).await;
                });
                return Err(error);
            }
        };
        let session = Arc::new(Mutex::new(Some(session)));
        let worker_geometry = geometry.clone();
        let worker_mailbox = mailbox.clone();
        let worker_stop = stop.clone();
        let worker_session = session.clone();
        let preview_worker = std::thread::Builder::new()
            .name("cut-linux-region-preview".into())
            .spawn(move || {
                let result = preview_region(
                    PipewirePreviewRequest {
                        pw_fd: remote,
                        node,
                        stop: worker_stop.clone(),
                        mailbox: worker_mailbox.clone(),
                    },
                    worker_geometry.clone(),
                );
                if !worker_stop.load(Ordering::Acquire)
                    && (result.is_err()
                        || worker_geometry.invalidated()
                        || worker_mailbox.terminal().is_some())
                {
                    worker_geometry.source_lost();
                    worker_mailbox.mark_source_lost();
                    let owned = worker_session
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
            });
        let preview_worker = match preview_worker {
            Ok(worker) => worker,
            Err(error) => {
                let owned = session
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take();
                if let Some(owned) = owned {
                    runtime.spawn(async move {
                        linux_portal::close_session(&owned).await;
                    });
                }
                return Err(cap_err("start Region preview", error));
            }
        };
        let expiry_session = session.clone();
        let expiry_stop = stop.clone();
        runtime.spawn(async move {
            tokio::time::sleep(SELECTION_LIFETIME).await;
            expiry_stop.store(true, Ordering::Release);
            let owned = expiry_session
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(owned) = owned {
                linux_portal::close_session(&owned).await;
            }
        });
        Ok(Self {
            session,
            node,
            position,
            logical_size,
            monitor_id,
            geometry_id,
            expires_at: Instant::now() + SELECTION_LIFETIME,
            geometry,
            mailbox,
            preview_stop: stop,
            preview_worker: Some(preview_worker),
            watcher: Some(watcher),
        })
    }

    pub fn latest(&self) -> Result<Option<LinuxRegionFrame>> {
        self.ensure_not_canceled()?;
        self.ensure_live()?;
        let Some((stream_width, stream_height)) = self.geometry.current() else {
            return Ok(None);
        };
        let Some(frame) = self.mailbox.latest() else {
            return Ok(None);
        };
        self.ensure_live()?;
        let (preview_width, preview_height) = bmp_size(frame.encoded()).ok_or_else(|| {
            unavailable(
                "The area preview is unavailable. Choose it again.",
                "the bounded portal preview is not a valid bitmap",
            )
        })?;
        Ok(Some(LinuxRegionFrame {
            frame,
            stream_width,
            stream_height,
            preview_width,
            preview_height,
            monitor_id: self.monitor_id.clone(),
            geometry_id: self.geometry_id.clone(),
        }))
    }

    /// Cancel or replace the selection and await the portal's bounded Close.
    pub async fn cancel(mut self) {
        self.stop_preview();
        self.watcher.take();
        let session = self
            .session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(session) = session {
            linux_portal::close_session(&session).await;
        }
    }

    pub fn monitor_id(&self) -> &str {
        &self.monitor_id
    }
    pub fn geometry_id(&self) -> &str {
        &self.geometry_id
    }

    /// Burns this owner and transfers its exact portal session to capture.
    /// The caller still checks the requested crop against `stream_size`.
    pub fn into_capture(
        mut self,
        expected_geometry_id: &str,
        expected_size: (u32, u32),
    ) -> Result<LinuxRegionCaptureGrant> {
        self.ensure_not_canceled()?;
        self.ensure_live()?;
        if self.geometry_id != expected_geometry_id
            || self.geometry.current() != Some(expected_size)
        {
            return Err(unavailable(
                "The shared display changed. Choose the area again.",
                "Region geometry or negotiated frame size no longer matches",
            ));
        }
        self.stop_preview();
        self.ensure_live()?;
        let source_serial = self.geometry.source_serial().ok_or_else(|| {
            unavailable(
                "The shared display identity changed. Choose it again.",
                "Region PipeWire source serial is unavailable",
            )
        })?;
        let session = self
            .session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .ok_or_else(|| {
                unavailable(
                    "The shared display is gone. Choose it again.",
                    "Region portal session closed",
                )
            })?;
        // Start may be an async server handler. No portal I/O or nested Tokio
        // block_on is allowed while it owns the preview/capture gate. Capture
        // reopens this same session's remote asynchronously on its own thread.
        Ok(LinuxRegionCaptureGrant {
            session: Some(session),
            initial_remote: None,
            node: self.node,
            source_serial,
            position: self.position,
            logical_size: self.logical_size,
            stream_size: expected_size,
            geometry: self.geometry.clone(),
            watcher: self.watcher.take(),
        })
    }
}
