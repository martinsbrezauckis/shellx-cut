//! Explicit-use Linux camera adapter. Passive paths use only the C1 sysfs inventory.

use std::ffi::{CStr, CString};
use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::time::Instant;

use crate::camera_finalization::{
    finalize_staged_camera_media, DeclaredCameraMediaFacts, StagedCameraMedia,
};
use crate::camera_finalization_owner::CameraCaptureDirectory;
use crate::camera_runtime::{CameraRuntime, CameraRuntimeAdapter};
use crate::camera_session::{CameraSessionBackend, CameraStopOutcome};
use crate::linux_camera_devices::{self, LinuxCameraNode};
use crate::{
    CameraDevice, CameraFrameObservation, CameraReadiness, CameraRequest, CameraUseIntent,
};
use record_core::{error_codes, CameraTerminalState, RecordError, Result};

const FIRST_FRAME_MS: u32 = 2_000;
const DRAIN_MS: u32 = 5_000;

#[path = "linux_camera_native.rs"]
mod native;
use native::*;

pub(crate) fn private_runtime(capture_directory: &Path) -> Result<CameraRuntime> {
    let capture = CameraCaptureDirectory::reserve(capture_directory)?;
    Ok(CameraRuntime::with_adapter(Box::new(LinuxCameraAdapter {
        capture_directory: capture_directory.to_owned(),
        capture,
        active: None,
        observations: Vec::new(),
        refusal: None,
        device_lost: false,
        pause_gate: None,
        run_offset: 0,
        replacement_start: false,
    })))
}

pub(crate) fn private_devices() -> Result<Vec<CameraDevice>> {
    Ok(linux_camera_devices::devices()?
        .into_iter()
        .map(|node| public_device(&node))
        .collect())
}

pub(crate) fn private_readiness(device_id: &str) -> CameraReadiness {
    match selected(device_id) {
        Ok(Some(node)) => CameraReadiness::PermissionRequired {
            device: public_device(&node),
            detail: "Start recording to open and check this camera.".into(),
        },
        Ok(None) => CameraReadiness::Missing {
            detail: "The selected Linux camera is disconnected or its identity changed.".into(),
        },
        Err(_) => CameraReadiness::Missing {
            detail: "Linux camera inventory metadata is unavailable.".into(),
        },
    }
}

struct LinuxCameraAdapter {
    capture_directory: PathBuf,
    capture: CameraCaptureDirectory,
    active: Option<NativeRun>,
    observations: Vec<CameraFrameObservation>,
    refusal: Option<(String, CameraReadiness)>,
    device_lost: bool,
    pause_gate: Option<crate::PauseGate>,
    run_offset: u32,
    replacement_start: bool,
}

impl CameraRuntimeAdapter for LinuxCameraAdapter {
    fn enumerate(&self) -> Result<Vec<CameraDevice>> {
        private_devices()
    }
}

impl CameraSessionBackend for LinuxCameraAdapter {
    fn replacement_readiness(&self, request: &CameraRequest) -> CameraReadiness {
        private_readiness(&request.device_id)
    }
    fn set_run_offset(&mut self, index: u32) -> Result<()> {
        if self.active.is_some() || index >= 16 {
            return Err(error(
                "replace Linux camera",
                "camera run is active or limit reached",
            ));
        }
        self.run_offset = index;
        // Even an empty old run uses index zero again. It is still a new
        // native writer starting inside the existing paused take.
        self.replacement_start = true;
        Ok(())
    }
    fn readiness(&self, request: &CameraRequest) -> CameraReadiness {
        if self.active.is_some() {
            return CameraReadiness::Busy {
                detail: "The previous Linux camera owner has not completed native shutdown.".into(),
            };
        }
        if let Some((id, refusal)) = &self.refusal {
            if id == &request.device_id {
                return refusal.clone();
            }
        }
        private_readiness(&request.device_id)
    }

    fn set_pause_gate(&mut self, gate: crate::PauseGate) -> Result<()> {
        if self.active.is_some() {
            return Err(error("set camera pause gate", "set the gate before Start"));
        }
        self.pause_gate = Some(gate);
        Ok(())
    }

    fn request_pause_boundary(
        &mut self,
        boundary: &crate::StreamBoundary,
        at: Instant,
    ) -> Result<crate::StreamAcknowledgement> {
        self.active
            .as_mut()
            .ok_or_else(|| error("pause Linux camera", "no active native camera"))?
            .request_boundary(boundary, at)
    }

    fn start(&mut self, intent: &CameraUseIntent, screen_origin: Instant) -> Result<()> {
        self.start_run(intent, screen_origin)
    }

    fn stop(&mut self, requested: CameraTerminalState) -> Result<CameraStopOutcome> {
        let closed_at = self
            .pause_gate
            .as_ref()
            .and_then(crate::PauseGate::closed_at);
        let run = self
            .active
            .as_mut()
            .ok_or_else(|| error("stop Linux camera", "no active native camera"))?;
        // A failed NULL transition retains the entire run and its stage writer
        // in this adapter. The session may fail, but it cannot free live
        // callback userdata or misreport a closed artifact.
        let terminal_mono = closed_at
            .map(|at| {
                run.pause_context
                    .as_ref()
                    .and_then(|context| context.monotonic(at))
                    .ok_or_else(|| {
                        error(
                            "stop Linux camera",
                            "shared terminal cut clock is unavailable",
                        )
                    })
            })
            .transpose()?;
        let drained = run.retire_at(terminal_mono)?;
        self.device_lost |= unsafe { sxc_linux_camera_stream_stale(run.ptr()) } != 0;
        if !drained {
            self.device_lost = true;
            let diagnosis = run.diagnosis();
            self.active.take(); // NULL succeeded; drop the unsealed nameless stage.
            if requested == CameraTerminalState::DeviceLost {
                // The camera is verifiably closed but has no checked movie.
                // The sidecar retains an explicit loss notice, never an artifact.
                return Ok(CameraStopOutcome::NoMedia);
            }
            return Err(error("stop Linux camera", reason_kind(&diagnosis).detail()));
        }
        let mut run = self.active.take().expect("retired run remains owned");
        let count = unsafe { sxc_linux_camera_count(run.ptr()) };
        if count == 0 {
            return Ok(CameraStopOutcome::NoMedia);
        }
        let (start_ns, end_ns) = interval_bounds(&run)?;
        let (width, height, fps_num, fps_den) = shape(&run)?;
        let start = clock_instant(&run, start_ns)?;
        let end = clock_instant(&run, end_ns)?;
        let origin = run.screen_origin;
        let paused = run.pause_generation != 0;
        let writer = run
            .writer
            .take()
            .expect("active camera retains its stage writer");
        let read_only = File::open(format!("/proc/self/fd/{}", writer.as_raw_fd()))
            .map_err(|cause| error("close Linux camera media", &cause.to_string()))?;
        drop(writer);
        drop(run);
        let (projected, duration_ms) = if paused {
            let header = mp4::read(&read_only)?;
            project_paused_interval(start, end, origin, header.duration_ms)?
        } else {
            project_interval(start, end, origin)?
        };
        let artifact_id = artifact_id(&self.capture_directory, self.run_offset);
        let staged = StagedCameraMedia {
            artifact_id: artifact_id.clone(),
            video: format!("camera/{artifact_id}.mp4"),
            declared: DeclaredCameraMediaFacts {
                width,
                height,
                fps_num,
                fps_den,
                frame_count: u64::from(count),
                duration_ms,
            },
        };
        let mut closer = ClosedStage(Some(read_only));
        let seal = if paused {
            finalize_staged_camera_media(
                &mut closer,
                &PausedLinuxMediaProbe,
                &self.capture,
                &staged,
            )?
        } else {
            finalize_staged_camera_media(&mut closer, &LinuxMediaProbe, &self.capture, &staged)?
        };
        self.observations.push(projected);
        Ok(CameraStopOutcome::Sealed(seal))
    }

    fn take_frame_observations(&mut self) -> Result<Vec<CameraFrameObservation>> {
        Ok(std::mem::take(&mut self.observations))
    }

    fn terminal_state(&self, requested: CameraTerminalState) -> CameraTerminalState {
        if self.device_lost {
            CameraTerminalState::DeviceLost
        } else {
            requested
        }
    }
}

fn selected(id: &str) -> Result<Option<LinuxCameraNode>> {
    Ok(linux_camera_devices::devices()?
        .into_iter()
        .find(|node| node.id == id))
}

fn public_device(node: &LinuxCameraNode) -> CameraDevice {
    CameraDevice {
        id: node.id.clone(),
        label: node.label.clone(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NativeReason {
    Permission,
    Busy,
    Disconnected,
    Other,
}

impl NativeReason {
    fn detail(self) -> &'static str {
        match self {
            Self::Permission => "selected V4L2 camera permission was denied",
            Self::Busy => "selected V4L2 camera is busy",
            Self::Disconnected => "selected V4L2 camera disconnected",
            Self::Other => "native V4L2 source, encoder, or muxer admission failed",
        }
    }
}

fn reason_kind(diagnosis: &str) -> NativeReason {
    let lower = diagnosis.to_ascii_lowercase();
    if lower.contains("permission") || lower.contains("access denied") {
        NativeReason::Permission
    } else if lower.contains("busy") {
        NativeReason::Busy
    } else if lower.contains("no such device") || lower.contains("disconnected") {
        NativeReason::Disconnected
    } else {
        NativeReason::Other
    }
}

fn refusal_for(node: &LinuxCameraNode, diagnosis: &str) -> Option<(String, CameraReadiness)> {
    let readiness = match reason_kind(diagnosis) {
        NativeReason::Permission => CameraReadiness::PermissionDenied {
            device: public_device(node),
            detail: "Linux denied access to the selected camera device.".into(),
        },
        NativeReason::Busy => CameraReadiness::Busy {
            detail: "The selected Linux camera is busy in another capture.".into(),
        },
        NativeReason::Disconnected | NativeReason::Other => return None,
    };
    Some((node.id.clone(), readiness))
}

#[path = "linux_camera_start.rs"]
mod start;

#[path = "linux_camera_pause.rs"]
mod pause;

#[path = "linux_camera_timing.rs"]
mod timing;
use timing::*;

#[path = "linux_camera_media.rs"]
mod media;
use media::*;

#[path = "linux_camera_mp4.rs"]
mod mp4;
#[path = "linux_camera_sps.rs"]
mod sps;

fn error(message: &str, cause: &str) -> RecordError {
    RecordError::new(error_codes::CAPTURE, message, cause).with_action(
        "Stop this take, keep its original files, and check the selected camera before recording again.",
    )
}

#[cfg(test)]
#[path = "linux_camera_tests.rs"]
mod tests;
