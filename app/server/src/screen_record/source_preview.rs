//! Private server owner for the in-memory native source-preview session.

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use cut_core::{error_codes, CutError};
use record_capture::source_preview::{
    SourcePreviewCommand, SourcePreviewLifecycle, SourcePreviewPlatform, SourcePreviewRequest,
    SourcePreviewSource,
};
use record_capture::source_preview_native::{
    NativeSourcePreviewSession, SourcePreviewCapability, SourcePreviewMailboxTerminal,
};
use record_capture::CaptureRegion;

use super::{capture_registry, record_err, region_target::RegionRequest};

#[path = "source_preview_lease.rs"]
mod lease;
#[path = "source_preview_region.rs"]
mod region_preview;
#[path = "source_preview_region_timer.rs"]
mod region_timer;
pub(crate) use lease::{PreviewAction, UNRESOLVED_RELEASE_REASON};
use lease::{PreviewLease, PreviewSnapshot};
pub(crate) use region_preview::start_region_selection;
#[cfg(target_os = "linux")]
pub(crate) use region_preview::{
    current_region_facts, take_paused_region_grant, take_region_grant,
};

struct PreviewOwner {
    lifecycle: SourcePreviewLifecycle,
    native: Option<NativeSourcePreviewSession>,
    region: Option<CaptureRegion>,
    region_selection: bool,
    terminal_reason: Option<String>,
    region_request: Option<RegionRequest>,
    region_deadline: Option<Instant>,
    paused_capture_id: Option<String>,
    lease: PreviewLease,
    /// A native adapter returned a close failure after consuming its only
    /// teardown operation. Do not claim the devices again in this process.
    teardown_failed: bool,
}

impl PreviewOwner {
    fn new() -> Self {
        Self {
            lifecycle: SourcePreviewLifecycle::new(platform()),
            native: None,
            region: None,
            region_selection: false,
            terminal_reason: None,
            region_request: None,
            region_deadline: None,
            paused_capture_id: None,
            lease: PreviewLease::default(),
            teardown_failed: false,
        }
    }

    fn start(&mut self, request: SourcePreviewRequest) -> Result<PreviewAction, CutError> {
        self.start_with_region(request, None)
    }

    /// Coordinates are private native state, never a server argument or response.
    fn start_with_region(
        &mut self,
        request: SourcePreviewRequest,
        region: Option<CaptureRegion>,
    ) -> Result<PreviewAction, CutError> {
        self.start_admitted(request, region, None, None, None)
    }

    fn start_admitted(
        &mut self,
        request: SourcePreviewRequest,
        region: Option<CaptureRegion>,
        region_request: Option<RegionRequest>,
        region_deadline: Option<Instant>,
        paused_capture_id: Option<&str>,
    ) -> Result<PreviewAction, CutError> {
        if region_deadline.is_some_and(|deadline| deadline <= Instant::now()) {
            return Err(super::region_start_admission::stale_selection());
        }
        if region.is_some() && !matches!(&request.source, SourcePreviewSource::Monitor { .. }) {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "a region preview requires an exact selected display",
                "window and portal previews cannot safely apply desktop coordinates",
            )
            .with_suggested_action("Choose a display before selecting an area to preview."));
        }
        if cfg!(target_os = "linux") && region.is_some() {
            return Err(super::region_start_admission::live_region_required());
        }
        self.ensure_teardown_recovered()?;
        self.lease.ensure_minted()?;
        self.ensure_capture_scope(paused_capture_id)?;
        let commands = self.lifecycle.start(request).map_err(record_err)?;
        self.region = region;
        self.region_selection = false;
        self.terminal_reason = None;
        self.region_request = region_request;
        self.region_deadline = region_deadline;
        self.paused_capture_id = paused_capture_id.map(str::to_owned);
        if let Err(error) = self.apply(commands) {
            self.region = None;
            self.region_request = None;
            self.region_deadline = None;
            self.paused_capture_id = None;
            return Err(error);
        }
        if let Err(error) = self.ensure_capture_scope(paused_capture_id) {
            self.release_for_recording()?;
            return Err(error);
        }
        Ok(self.action())
    }

    fn ensure_capture_scope(&self, paused_capture_id: Option<&str>) -> Result<(), CutError> {
        let current = capture_registry::active_capture_snapshot();
        match (current, paused_capture_id) {
            (None, None) => Ok(()),
            (Some((active, _, control)), Some(requested))
                if active == requested && control.is_paused_for_settings() => Ok(()),
            (Some(_), None) => Err(CutError::new(
                error_codes::CONFLICT,
                "source preview is unavailable while a recording owns capture devices",
                "an active recording is using the capture devices",
            ).with_suggested_action("Call screen_record.stop for the active recording, then start the source preview again in Recorder.")),
            _ => Err(CutError::new(
                error_codes::CONFLICT,
                "The area preview cannot use this recording.",
                "the selected recording is no longer the active, paused capture",
            ).with_suggested_action("Pause the current recording, then choose its area again.")),
        }
    }

    fn apply(&mut self, commands: Vec<SourcePreviewCommand>) -> Result<(), CutError> {
        for command in commands {
            match command {
                SourcePreviewCommand::Stop => self.stop_native()?,
                SourcePreviewCommand::Start {
                    generation,
                    request,
                } => match region_preview::start_native(
                    request,
                    generation,
                    self.region,
                    self.region_selection,
                ) {
                    Ok(session) => self.native = Some(session),
                    Err(error) => {
                        self.lifecycle.unavailable();
                        return Err(record_err(error));
                    }
                },
            }
        }
        Ok(())
    }

    fn poll(&mut self) -> Result<(), CutError> {
        let Some(session) = self.native.as_ref() else {
            return Ok(());
        };
        if let Some(terminal) = session.terminal() {
            self.terminal_reason = session.terminal_reason();
            match terminal {
                SourcePreviewMailboxTerminal::SourceLost => {
                    self.lifecycle.source_lost();
                }
                SourcePreviewMailboxTerminal::Unavailable => {
                    self.lifecycle.unavailable();
                }
                SourcePreviewMailboxTerminal::PermissionDenied => {
                    self.lifecycle.permission_denied();
                }
            }
            self.stop_native()?;
            self.region = None;
            self.region_request = None;
            self.region_deadline = None;
            return Ok(());
        }
        if let Some(frame) = session.latest_frame() {
            self.lifecycle
                .accept_frame(session.generation, frame)
                .map_err(record_err)?;
        }
        Ok(())
    }

    /// The lifecycle owns the accepted frame: callers must not bypass its
    /// generation and 10 fps gates by reading the native mailbox directly.
    fn snapshot(&mut self) -> Result<PreviewSnapshot, CutError> {
        if let Some(capture_id) = self.paused_capture_id.clone() {
            if let Err(error) = self.ensure_capture_scope(Some(&capture_id)) {
                self.release_for_recording()?;
                return Err(error);
            }
        }
        self.expire_region_if_due(Instant::now())?;
        self.poll()?;
        Ok(PreviewSnapshot {
            status: self.lifecycle.status(),
            frame: self.lifecycle.latest_frame().cloned(),
            unavailable_reason: if self.teardown_failed {
                Some(UNRESOLVED_RELEASE_REASON.into())
            } else {
                self.terminal_reason.clone()
            },
            lease_nonce: self.lease.nonce_for(&self.lifecycle.status()),
            region_selection: region_preview::frame_facts(self)?,
        })
    }

    fn stop(
        &mut self,
        expected_generation: u64,
        expected_lease_nonce: &str,
    ) -> Result<PreviewAction, CutError> {
        self.ensure_lease(expected_generation, expected_lease_nonce)?;
        let commands = self.lifecycle.stop();
        self.apply(commands)?;
        self.region = None;
        self.region_request = None;
        self.region_deadline = None;
        self.paused_capture_id = None;
        Ok(self.action())
    }

    fn pause(
        &mut self,
        expected_generation: u64,
        expected_lease_nonce: &str,
    ) -> Result<PreviewAction, CutError> {
        self.ensure_lease(expected_generation, expected_lease_nonce)?;
        let commands = self.lifecycle.pause();
        self.apply(commands)?;
        Ok(self.action())
    }

    fn resume(
        &mut self,
        expected_generation: u64,
        expected_lease_nonce: &str,
    ) -> Result<PreviewAction, CutError> {
        self.expire_region_if_due(Instant::now())?;
        self.ensure_lease(expected_generation, expected_lease_nonce)?;
        let commands = self.lifecycle.resume().map_err(record_err)?;
        self.apply(commands)?;
        Ok(self.action())
    }

    fn hide(
        &mut self,
        expected_generation: u64,
        expected_lease_nonce: &str,
    ) -> Result<PreviewAction, CutError> {
        self.ensure_lease(expected_generation, expected_lease_nonce)?;
        let commands = self.lifecycle.hide();
        self.apply(commands)?;
        self.region = None;
        self.region_request = None;
        self.region_deadline = None;
        self.paused_capture_id = None;
        Ok(self.action())
    }

    fn release_for_recording(&mut self) -> Result<(), CutError> {
        self.ensure_teardown_recovered()?;
        let commands = self.lifecycle.release_for_recording();
        self.apply(commands)?;
        self.region = None;
        self.region_request = None;
        self.region_deadline = None;
        self.paused_capture_id = None;
        Ok(())
    }

    fn invalidate_if_request(&mut self, request: &RegionRequest) -> Result<(), CutError> {
        if self.region_request.as_ref() != Some(request) {
            return Ok(());
        }
        let commands = self.lifecycle.source_lost();
        self.apply(commands)?;
        self.region = None;
        self.region_request = None;
        self.region_deadline = None;
        self.paused_capture_id = None;
        Ok(())
    }

    fn expire_region_if_due(&mut self, now: Instant) -> Result<bool, CutError> {
        if !self.region_deadline.is_some_and(|deadline| deadline <= now) {
            return Ok(false);
        }
        let Some(request) = self.region_request.clone() else {
            self.region_deadline = None;
            return Ok(false);
        };
        // A failed native close latches teardown failure. Remove the deadline
        // before any fallible close so the watcher cannot spin on that error.
        self.region_deadline = None;
        self.invalidate_if_request(&request)?;
        Ok(true)
    }

    fn stop_native(&mut self) -> Result<(), CutError> {
        if let Some(mut session) = self.native.take() {
            if let Err(error) = session.stop() {
                // `NativeSourcePreviewSession::stop` consumes the one-shot
                // native stop callback. Its Drop path therefore cannot prove a
                // later retry succeeded. Keep the process fail-closed instead
                // of reporting a released preview or admitting a recording.
                self.teardown_failed = true;
                self.lifecycle.unavailable();
                self.region = None;
                self.region_request = None;
                self.region_deadline = None;
                return Err(record_err(error).with_suggested_action(
                    "restart ShellX Cut (or the Cut server) before starting another preview or recording",
                ));
            }
        }
        Ok(())
    }

    fn action(&self) -> PreviewAction {
        let status = self.lifecycle.status();
        PreviewAction {
            lease_nonce: self.lease.nonce_for(&status),
            status,
        }
    }

    fn ensure_lease(
        &self,
        expected_generation: u64,
        expected_lease_nonce: &str,
    ) -> Result<(), CutError> {
        self.ensure_teardown_recovered()?;
        if !self.lease.matches(expected_lease_nonce) {
            return Err(CutError::new(
                error_codes::CONFLICT,
                "source preview lease belongs to a different Cut server",
                "the supplied opaque preview lease nonce does not match this process owner",
            )
            .with_suggested_action(
                "read screen_record.preview_status and use its current lease_nonce before sending another lifecycle action",
            ));
        }
        let actual_generation = self.lifecycle.status().generation;
        if actual_generation == Some(expected_generation) {
            return Ok(());
        }
        Err(CutError::new(
            error_codes::CONFLICT,
            "source preview generation no longer owns the native session",
            format!(
                "expected generation {expected_generation}, current generation is {}",
                actual_generation
                    .map(|generation| generation.to_string())
                    .unwrap_or_else(|| "none".into())
            ),
        )
        .with_suggested_action(
            "read screen_record.preview_status before sending another lifecycle action",
        ))
    }

    fn ensure_teardown_recovered(&self) -> Result<(), CutError> {
        if !self.teardown_failed {
            return Ok(());
        }
        Err(CutError::new(
            error_codes::CONFLICT,
            "native source preview release is unresolved",
            "a native preview close failed after its teardown operation was consumed",
        )
        .with_suggested_action(
            "restart ShellX Cut (or the Cut server) before starting another preview or recording",
        ))
    }
}

static OWNER: OnceLock<Mutex<PreviewOwner>> = OnceLock::new();

fn owner() -> &'static Mutex<PreviewOwner> {
    OWNER.get_or_init(|| Mutex::new(PreviewOwner::new()))
}

fn with_owner<T>(
    action: impl FnOnce(&mut PreviewOwner) -> Result<T, CutError>,
) -> Result<T, CutError> {
    let mut owner = owner()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let result = action(&mut owner);
    region_timer::notify();
    result
}

pub(crate) fn capability() -> SourcePreviewCapability {
    record_capture::source_preview_native::capability()
}

pub(crate) fn start(request: SourcePreviewRequest) -> Result<PreviewAction, CutError> {
    // The gate must precede OWNER. Capture handoff takes the same order before
    // it reserves capture and locks OWNER to release preview; reversing these
    // two locks would deadlock competing preview and recording starts.
    let _admission_gate = capture_registry::preview_capture_gate();
    with_owner(|owner| owner.start(request))
}

pub(crate) fn start_region(
    request: SourcePreviewRequest,
    region: CaptureRegion,
    region_request: RegionRequest,
    region_deadline: Option<Instant>,
    paused_capture_id: Option<&str>,
) -> Result<PreviewAction, CutError> {
    if region_deadline.is_some() {
        region_timer::ensure_running()?;
    }
    let _admission_gate = capture_registry::preview_capture_gate();
    with_owner(|owner| {
        owner.start_admitted(
            request,
            Some(region),
            Some(region_request),
            region_deadline,
            paused_capture_id,
        )
    })
}

pub(crate) fn region_request() -> Option<RegionRequest> {
    owner()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .region_request
        .clone()
}

pub(crate) fn invalidate_if_request(request: &RegionRequest) -> Result<(), CutError> {
    with_owner(|owner| owner.invalidate_if_request(request))
}

/// Read the status and current bytes under one owner lock so a replacement
/// cannot pair a prior generation's status with a later source's pixels.
pub(crate) fn snapshot() -> Result<PreviewSnapshot, CutError> {
    with_owner(PreviewOwner::snapshot)
}

pub(crate) fn stop(
    expected_generation: u64,
    expected_lease_nonce: String,
) -> Result<PreviewAction, CutError> {
    with_owner(|owner| owner.stop(expected_generation, &expected_lease_nonce))
}

pub(crate) fn pause(
    expected_generation: u64,
    expected_lease_nonce: String,
) -> Result<PreviewAction, CutError> {
    with_owner(|owner| owner.pause(expected_generation, &expected_lease_nonce))
}

pub(crate) fn resume(
    expected_generation: u64,
    expected_lease_nonce: String,
) -> Result<PreviewAction, CutError> {
    with_owner(|owner| owner.resume(expected_generation, &expected_lease_nonce))
}

pub(crate) fn hide(
    expected_generation: u64,
    expected_lease_nonce: String,
) -> Result<PreviewAction, CutError> {
    with_owner(|owner| owner.hide(expected_generation, &expected_lease_nonce))
}

pub(crate) fn release_for_recording() -> Result<(), CutError> {
    with_owner(PreviewOwner::release_for_recording)
}

fn platform() -> SourcePreviewPlatform {
    #[cfg(windows)]
    return SourcePreviewPlatform::Windows;
    #[cfg(target_os = "macos")]
    return SourcePreviewPlatform::Macos;
    #[allow(unreachable_code)]
    SourcePreviewPlatform::Linux
}

#[cfg(test)]
#[path = "source_preview_tests.rs"]
mod tests;
