//! Region selection inside Cut through the existing native preview owner.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use record_core::{error_codes, RecordError, Result};

use crate::linux_region_session::{LinuxRegionFrame, LinuxRegionSession};
use crate::linux_region_session_grant::LinuxRegionCaptureGrant;
use crate::source_preview_native::{NativeSourcePreviewSession, SourcePreviewMailbox};
use crate::CaptureRegion;

#[derive(Clone)]
pub(super) struct LinuxRegionPreviewOwner(Arc<Mutex<RegionPreviewState>>);

#[derive(Default)]
struct RegionPreviewState {
    session: Option<LinuxRegionSession>,
    error: Option<RecordError>,
}

impl LinuxRegionPreviewOwner {
    fn frame(&self) -> Result<Option<LinuxRegionFrame>> {
        let state = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(error) = state.error.as_ref() {
            return Err(error.clone());
        }
        state
            .session
            .as_ref()
            .map(LinuxRegionSession::latest)
            .transpose()
            .map(Option::flatten)
    }

    fn take(
        &self,
        monitor_id: &str,
        geometry_id: &str,
        crop: CaptureRegion,
    ) -> Result<LinuxRegionCaptureGrant> {
        let mut state = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(error) = state.error.as_ref() {
            return Err(error.clone());
        }
        let session = state.session.as_ref().ok_or_else(|| {
            refusal(
                "Choose an area after the shared screen appears.",
                "Region portal consent or first frame is still pending",
            )
        })?;
        if session.monitor_id() != monitor_id || session.geometry_id() != geometry_id {
            return Err(refusal(
                "The shared display changed. Choose the area again.",
                "Region monitor or geometry ID does not match the live portal owner",
            ));
        }
        let frame = session.latest()?.ok_or_else(|| {
            refusal(
                "Wait for the shared screen preview, then choose the area.",
                "Region portal has not delivered a physical frame",
            )
        })?;
        let (left, top, width, height, parent_width, parent_height) = crop.native_parts();
        if width < 32
            || height < 32
            || left % 2 != 0
            || top % 2 != 0
            || width % 2 != 0
            || height % 2 != 0
            || parent_width != frame.stream_width
            || parent_height != frame.stream_height
        {
            return Err(refusal(
                "The area must be even, at least 32 by 32 pixels, and inside the shared display.",
                "Region crop is too small, unaligned, or bound to other stream dimensions",
            ));
        }
        // CaptureRegion already checked integer overflow and containment. Its
        // private geometry never came from a browser fallback or new display.
        state
            .session
            .take()
            .expect("checked live Region owner")
            .into_capture(geometry_id, (parent_width, parent_height))
    }
}

/// Starts consent on an owned blocking thread. The ordinary preview adapter
/// remains separate and keeps its existing uncropped portal lifetime.
pub fn start_linux_region_preview(generation: u64) -> Result<NativeSourcePreviewSession> {
    let mailbox = SourcePreviewMailbox::default();
    let owner = LinuxRegionPreviewOwner(Arc::new(Mutex::new(RegionPreviewState::default())));
    let stop = Arc::new(AtomicBool::new(false));
    let worker_mailbox = mailbox.clone();
    let worker_owner = owner.clone();
    let worker_stop = stop.clone();
    let worker = std::thread::Builder::new()
        .name("cut-linux-region-consent".into())
        .spawn(move || {
            let result = LinuxRegionSession::select_with_stop_and_mailbox(
                worker_stop.clone(),
                worker_mailbox.clone(),
            );
            let mut state = worker_owner
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match result {
                Ok(session) if !worker_stop.load(Ordering::Acquire) => {
                    state.session = Some(session)
                }
                Ok(session) => drop(session),
                Err(error) if !worker_stop.load(Ordering::Acquire) => {
                    match error.code.as_str() {
                        "screen_share_denied" => {
                            worker_mailbox.mark_permission_denied_with_reason(error.message.clone())
                        }
                        _ => worker_mailbox.mark_unavailable_with_reason(error.message.clone()),
                    }
                    state.error = Some(error);
                }
                Err(_) => {}
            }
        })
        .map_err(|_| {
            refusal(
                "Could not open the area chooser.",
                "The area preview could not start.",
            )
        })?;
    let stop_owner = owner.clone();
    let mut native = NativeSourcePreviewSession::new(generation, mailbox, move || {
        stop.store(true, Ordering::Release);
        worker.join().map_err(|_| {
            refusal(
                "The area chooser stopped unexpectedly.",
                "Region consent worker panicked",
            )
        })?;
        stop_owner
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .session
            .take();
        Ok(())
    });
    native.region = Some(owner);
    Ok(native)
}

impl NativeSourcePreviewSession {
    pub fn region_frame(&self) -> Result<Option<LinuxRegionFrame>> {
        self.region
            .as_ref()
            .ok_or_else(|| {
                refusal(
                    "Choose a shared display for Region first.",
                    "native preview does not own a Linux Region selection",
                )
            })?
            .frame()
    }

    pub fn take_region(
        &mut self,
        monitor_id: &str,
        geometry_id: &str,
        crop: CaptureRegion,
    ) -> Result<LinuxRegionCaptureGrant> {
        let grant = self
            .region
            .as_ref()
            .ok_or_else(|| {
                refusal(
                    "Choose a shared display for Region first.",
                    "native preview does not own a Linux Region selection",
                )
            })?
            .take(monitor_id, geometry_id, crop)?;
        self.mailbox.clear();
        Ok(grant)
    }
}

fn refusal(message: &str, cause: &str) -> RecordError {
    RecordError::new(error_codes::CAPTURE, message, cause)
        .with_action("choose the area again in Record, then press Start")
}
