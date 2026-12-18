//! Private native-camera adapter registry.
//!
//! This is deliberately not a Cut verb, UI surface, or device advertisement.
//! It gives a reviewed platform adapter one narrow path from permission-neutral
//! enumeration through an explicit Use camera intent to the screen owner's Stop
//! hand-off. The default registry has no adapter, so it cannot fabricate native
//! availability on any host.

use std::sync::atomic::AtomicBool;

use record_core::{error_codes, CameraTerminalState, RecordError, Result};

use crate::camera_session::{CameraSession, CameraSessionBackend, CameraSessionEvidence};
use crate::{
    CameraDevice, CameraFrameObservation, CameraReadiness, CameraRequest, CameraUseIntent,
    CaptureClock,
};

#[path = "camera_runtime_runs.rs"]
mod runs;

/// One future native adapter. Enumeration and readiness are permission-neutral;
/// `CameraSessionBackend::start` is the only method that receives a Use camera
/// intent and may therefore open a system permission prompt.
pub(crate) trait CameraRuntimeAdapter: CameraSessionBackend {
    fn enumerate(&self) -> Result<Vec<CameraDevice>>;
}

/// A missing adapter is intentionally distinct from an empty device list. The
/// latter can only be returned by a real adapter after a real enumeration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CameraEnumeration {
    Unavailable { detail: &'static str },
    Devices(Vec<CameraDevice>),
}

/// Result of an explicit Use camera request. Refusal preserves the adapter for
/// recovery and carries the adapter's truthful readiness classification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CameraUseOutcome {
    Unavailable { detail: &'static str },
    Refused(CameraReadiness),
    Started,
}

/// Terminal output owned by the screen recording's Stop action. `NoMedia` is a
/// valid zero-frame cancellation/device-loss result and never becomes a camera
/// artifact. A sealed value is already an independently editable artifact with
/// exact measured timing and complete-file hash facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CameraStopResult {
    NoMedia,
    Sealed(CameraSessionEvidence),
}

/// One per-screen-recording owner. There can be at most one active camera
/// session, and the caller must present the same capture id to observe frames or
/// Stop it. This prevents one recording from stopping or adopting another
/// recording's camera stream.
pub(crate) struct CameraRuntime {
    adapter: Option<Box<dyn CameraRuntimeAdapter>>,
    active: Option<ActiveCamera>,
    closed_runs: Vec<record_core::CameraArtifact>,
    unavailable_detail: &'static str,
}

struct ActiveCamera {
    request: CameraRequest,
    session: CameraSession<Box<dyn CameraRuntimeAdapter>>,
}

impl CameraRuntime {
    pub(crate) fn set_pause_gate(&mut self, gate: crate::PauseGate) -> Result<()> {
        if self.active.is_some() {
            return Err(invalid_runtime("set the camera pause gate before Start"));
        }
        self.adapter
            .as_mut()
            .ok_or_else(|| invalid_runtime("camera backend is unavailable"))?
            .set_pause_gate(gate)
    }

    pub(crate) fn request_pause_boundary(
        &mut self,
        capture_id: &str,
        boundary: &crate::StreamBoundary,
        at: std::time::Instant,
    ) -> Result<crate::StreamAcknowledgement> {
        let active = self.active.as_mut().ok_or_else(|| {
            invalid_runtime("camera pause arrived without an active camera session")
        })?;
        ensure_capture_owner(&active.request, capture_id)?;
        active
            .session
            .backend
            .as_mut()
            .expect("live camera backend")
            .request_pause_boundary(boundary, at)
    }

    #[cfg(all(windows, feature = "capture-windows"))]
    pub(crate) fn capture_failure(
        &mut self,
        now: std::time::Instant,
    ) -> Option<crate::private_camera_owner::CameraFailure> {
        self.active
            .as_mut()?
            .session
            .backend
            .as_mut()?
            .capture_failure(now)
    }

    pub(crate) fn prepare_end_at_cut(&self, capture_id: &str) -> Result<()> {
        if let Some(active) = self.active.as_ref() {
            return ensure_capture_owner(&active.request, capture_id);
        }
        if !self.closed_runs.is_empty()
            && self
                .closed_runs
                .iter()
                .all(|run| run.capture_id == capture_id)
        {
            return Ok(());
        }
        Err(invalid_runtime(
            "camera end arrived without an owned camera run",
        ))
    }

    pub(crate) fn active_device_id(&self, capture_id: &str) -> Result<&str> {
        let active = self.active.as_ref().ok_or_else(|| {
            invalid_runtime("camera selection arrived without an active camera session")
        })?;
        ensure_capture_owner(&active.request, capture_id)?;
        Ok(&active.request.device_id)
    }

    /// Construct the safe production default. It deliberately does not inspect
    /// devices or permission state: no platform adapter has been admitted yet.
    pub(crate) fn unavailable_for_build() -> Self {
        Self {
            adapter: None,
            active: None,
            closed_runs: Vec::new(),
            unavailable_detail: native_camera_blocker(),
        }
    }

    /// Register a platform adapter only after its native API, maintained source,
    /// and license have been reviewed. This constructor remains crate-private so
    /// it cannot become an accidental public camera surface before server wiring.
    pub(crate) fn with_adapter(adapter: Box<dyn CameraRuntimeAdapter>) -> Self {
        Self {
            adapter: Some(adapter),
            active: None,
            closed_runs: Vec::new(),
            unavailable_detail: native_camera_blocker(),
        }
    }

    /// Enumerate through a real registered adapter only. The adapter contract
    /// forbids permission-opening work here; an unavailable build returns its
    /// blocker rather than a misleading empty list.
    pub(crate) fn enumerate(&self) -> Result<CameraEnumeration> {
        match self.adapter.as_ref() {
            Some(adapter) => Ok(CameraEnumeration::Devices(adapter.enumerate()?)),
            None => Ok(CameraEnumeration::Unavailable {
                detail: self.unavailable_detail,
            }),
        }
    }

    /// Return a passive readiness state. A running session is always Busy and
    /// cannot be implicitly replaced by another device request.
    pub(crate) fn readiness(&self, request: &CameraRequest) -> CameraReadiness {
        if self.active.is_some() {
            return CameraReadiness::Busy {
                detail: "another camera session is owned by the active screen recording".into(),
            };
        }
        match self.adapter.as_ref() {
            Some(adapter) => adapter.readiness(request),
            None => CameraReadiness::Missing {
                detail: self.unavailable_detail.into(),
            },
        }
    }

    /// Start only with an explicit Use camera intent. `PermissionRequired` is
    /// admitted to the backend only here; Ready is also admitted. Denied, Busy,
    /// NoFrame, Missing, and merely Enumerated states return without invoking a
    /// permission-capable backend start.
    pub(crate) fn use_camera(
        &mut self,
        intent: CameraUseIntent,
        screen_clock: &CaptureClock,
        screen_stop: &AtomicBool,
    ) -> Result<CameraUseOutcome> {
        if self.active.is_some() {
            return Ok(CameraUseOutcome::Refused(CameraReadiness::Busy {
                detail: "another camera session is owned by the active screen recording".into(),
            }));
        }
        let Some(adapter) = self.adapter.take() else {
            return Ok(CameraUseOutcome::Unavailable {
                detail: self.unavailable_detail,
            });
        };
        let request = intent.request().clone();
        let readiness = adapter.readiness(&request);
        if !allows_explicit_start(&readiness, &request) {
            self.adapter = Some(adapter);
            return Ok(CameraUseOutcome::Refused(readiness));
        }

        match CameraSession::start_recoverable(adapter, intent, screen_clock, screen_stop) {
            Ok(session) => {
                self.active = Some(ActiveCamera { request, session });
                Ok(CameraUseOutcome::Started)
            }
            Err(failure) => {
                let (adapter, error) = failure.into_parts();
                // An adapter that prompted or probed during start must update
                // its passive state before returning. That yields a typed denial,
                // busy, or no-frame result instead of a generic retry loop.
                let recovered = adapter.readiness(&request);
                self.adapter = Some(adapter);
                if matches!(
                    recovered,
                    CameraReadiness::PermissionDenied { .. }
                        | CameraReadiness::Busy { .. }
                        | CameraReadiness::NoFrame { .. }
                ) {
                    Ok(CameraUseOutcome::Refused(recovered))
                } else {
                    Err(error)
                }
            }
        }
    }

    /// An explicit replacement on a closed Pause cut. The old native writer is
    /// sealed exactly once and its files remain owned by this take even if the
    /// selected new device refuses Start. A later explicit Resume can choose
    /// another device; no retry or fallback happens here.
    pub(crate) fn switch_camera_at_cut(
        &mut self,
        intent: CameraUseIntent,
        screen_clock: &CaptureClock,
        screen_stop: &AtomicBool,
    ) -> Result<CameraUseOutcome> {
        if let Some(active) = self.active.as_ref() {
            ensure_capture_owner(&active.request, &intent.request().capture_id)?;
            let readiness = active
                .session
                .backend
                .as_ref()
                .expect("live camera backend")
                .replacement_readiness(intent.request());
            if !allows_explicit_start(&readiness, intent.request()) {
                return Ok(CameraUseOutcome::Refused(readiness));
            }
        }
        if self.active.is_some() {
            let capture_id = intent.request().capture_id.clone();
            let (mut closed, final_run) =
                self.stop_with_completed_runs(&capture_id, CameraTerminalState::Complete)?;
            if let CameraStopResult::Sealed(evidence) = final_run {
                closed.push(evidence.artifact().clone());
            }
            self.closed_runs.append(&mut closed);
        }
        let index = u32::try_from(self.closed_runs.len())
            .map_err(|_| invalid_runtime("camera run count overflow"))?;
        if index >= 16 {
            return Err(invalid_runtime(
                "camera recording has reached its 16-run limit",
            ));
        }
        let adapter = self
            .adapter
            .as_mut()
            .ok_or_else(|| invalid_runtime("camera backend is unavailable"))?;
        adapter.set_run_offset(index)?;
        if let Some(gate) = screen_clock.pause_gate() {
            adapter.set_pause_gate(gate.clone())?;
        }
        self.use_camera(intent, screen_clock, screen_stop)
    }

    /// Record an actual delivered frame interval under the same screen owner.
    /// Browser, setup, or permission timestamps never enter the CameraArtifact
    /// clock, and a sample start never substitutes for its end boundary.
    pub(crate) fn observe_frame(
        &mut self,
        capture_id: &str,
        observation: CameraFrameObservation,
    ) -> Result<()> {
        let active = self.active.as_mut().ok_or_else(|| {
            invalid_runtime("camera frame arrived without an active camera session")
        })?;
        ensure_capture_owner(&active.request, capture_id)?;
        active.session.observe_frame(observation)
    }
}

fn allows_explicit_start(readiness: &CameraReadiness, request: &CameraRequest) -> bool {
    match readiness {
        CameraReadiness::Ready { device, .. }
        | CameraReadiness::PermissionRequired { device, .. } => device.id == request.device_id,
        CameraReadiness::Missing { .. }
        | CameraReadiness::Enumerated { .. }
        | CameraReadiness::PermissionDenied { .. }
        | CameraReadiness::Busy { .. }
        | CameraReadiness::NoFrame { .. } => false,
    }
}

fn ensure_capture_owner(request: &CameraRequest, capture_id: &str) -> Result<()> {
    if request.capture_id == capture_id {
        return Ok(());
    }
    Err(invalid_runtime(
        "camera operation capture id does not match the active screen owner",
    ))
}

fn invalid_runtime(message: &str) -> RecordError {
    RecordError::new(
        error_codes::INVALID_ARGS,
        message,
        "invalid private camera runtime ownership",
    )
}

/// Specific admission blocker for the fallback registry. These are not
/// installation instructions: supported platforms construct their private
/// adapters through their camera owner; this fallback never advertises one.
pub(crate) fn native_camera_blocker() -> &'static str {
    if cfg!(all(windows, feature = "capture-windows")) {
        "Windows camera capture is unavailable through the fallback runtime; the private Media Foundation owner supplies the supported path"
    } else if cfg!(all(target_os = "macos", feature = "capture-macos")) {
        "macOS camera capture is unavailable through the fallback runtime; the private AVFoundation owner supplies the supported path"
    } else if cfg!(all(target_os = "linux", feature = "capture-linux")) {
        "Linux camera capture is not registered: the reviewed ashpd/PipeWire path is ScreenCast capture, not a Camera portal or V4L2 adapter"
    } else {
        "camera capture adapter is not compiled for this build"
    }
}
