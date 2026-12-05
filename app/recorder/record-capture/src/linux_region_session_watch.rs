//! Bounded watcher for the one portal session shared by preview and capture.

use std::sync::{mpsc, Arc};
use std::time::Duration;

use ashpd::desktop::screencast::Screencast;
use ashpd::desktop::Session;
use futures_util::StreamExt;
use record_core::Result;

use crate::linux_region_portal::unavailable;
use crate::linux_region_session_geometry::RegionFrameGeometry;
use crate::source_preview_native::SourcePreviewMailbox;

pub(crate) struct SessionClosedWatcher(tokio::task::JoinHandle<()>);

impl SessionClosedWatcher {
    /// Register the D-Bus Closed signal before the owner can expose a frame.
    /// A failed or delayed subscription refuses this selection; it cannot be
    /// treated as proof that the portal session will stay live.
    pub(crate) fn start(
        runtime: &tokio::runtime::Runtime,
        session: Arc<Session<Screencast>>,
        geometry: RegionFrameGeometry,
        mailbox: SourcePreviewMailbox,
    ) -> Result<Self> {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let handle = runtime.spawn(async move {
            match session.receive_closed().await {
                Ok(stream) => {
                    let _ = ready_tx.send(Ok(()));
                    tokio::pin!(stream);
                    let _ = stream.next().await;
                }
                Err(error) => {
                    let _ = ready_tx.send(Err(error.to_string()));
                }
            }
            geometry.source_lost();
            mailbox.mark_source_lost();
        });
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Self(handle)),
            Ok(Err(_)) => {
                handle.abort();
                Err(unavailable(
                    "The shared display could not be watched. Choose it again.",
                    "ScreenCast session Closed subscription failed",
                ))
            }
            Err(_) => {
                handle.abort();
                Err(unavailable(
                    "The shared display did not become ready. Choose it again.",
                    "ScreenCast session Closed subscription timed out",
                ))
            }
        }
    }
}

impl Drop for SessionClosedWatcher {
    fn drop(&mut self) {
        self.0.abort();
    }
}
