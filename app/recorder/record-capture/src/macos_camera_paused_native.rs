//! Native ownership for camera files that share P1's pause gate.

use std::ffi::{c_char, c_void};
use std::path::Path;
use std::ptr::NonNull;
use std::time::Instant;

use record_core::{CameraArtifact, Result};

use crate::macos_camera_admission::{accepted_camera_sample, admit_camera_sample, CameraAdmission};
use crate::macos_camera_finalization::MacCameraStage;
use crate::macos_camera_run_finalizer::CameraRunFinalizer;
use crate::{
    PauseGate, RecordingStream, StreamAcknowledgement, StreamBoundary, StreamBoundaryKind,
};

#[path = "macos_camera_paused_ffi.rs"]
mod ffi;
use ffi::*;
#[path = "macos_camera_paused_seal.rs"]
mod seal;
const MAX_RUNS: u32 = 16;
const CAMERA: RecordingStream = RecordingStream::CameraVideo;

pub(super) struct StoppedPausedCamera {
    pub(super) artifacts: Vec<CameraArtifact>,
    pub(super) device_lost: bool,
}

pub(super) struct NativePausedCameraRun {
    handle: Option<NonNull<c_void>>,
    admission: Box<CameraAdmission>,
    stage: Option<MacCameraStage>,
    finalizer: Option<CameraRunFinalizer>,
    capture_dir: std::path::PathBuf,
    capture_id: String,
    gate: PauseGate,
    next_index: u32,
    total_bytes: u64,
    last_generation: Option<u64>,
    device_lost: bool,
}

// The native session serializes its callback and drains it before consuming
// the handle. This owner is moved only between control threads, never shared.
unsafe impl Send for NativePausedCameraRun {}

impl NativePausedCameraRun {
    pub(super) fn start_at(
        capture_dir: &Path,
        capture_id: &str,
        device_uid: &str,
        gate: PauseGate,
        run_offset: u32,
    ) -> Result<Self> {
        let stage = MacCameraStage::prepare_run(capture_dir, capture_id, run_offset)?;
        let uid = cstring(device_uid.as_bytes(), "camera identity")?;
        let path = stage_path(&stage)?;
        let finalizer = CameraRunFinalizer::start_at(run_offset)?;
        // Native preview primes the epoch even before writer preparation.
        let mut admission = CameraAdmission::new(gate.clone());
        admission.set_run_timing(capture_dir, capture_id, stage.stage_path());
        let mut message = [0; ERROR_CAPACITY];
        let handle = unsafe {
            sxc_macos_camera_paused_start(
                uid.as_ptr(),
                path.as_ptr(),
                admit_camera_sample,
                accepted_camera_sample,
                admission.as_mut() as *mut CameraAdmission as *mut c_void,
                message.as_mut_ptr(),
                message.len(),
            )
        };
        let handle =
            NonNull::new(handle).ok_or_else(|| native_error("start macOS camera", &message))?;
        Ok(Self {
            handle: Some(handle),
            admission,
            stage: Some(stage),
            finalizer: Some(finalizer),
            capture_dir: capture_dir.to_path_buf(),
            capture_id: capture_id.to_owned(),
            gate,
            next_index: run_offset,
            total_bytes: 0,
            last_generation: None,
            device_lost: false,
        })
    }

    /// Called only after P1 has closed the exact Pause edge. Completion of the
    /// native writer, not expensive ffprobe work, authorizes PauseSealed.
    pub(super) fn pause(
        &mut self,
        boundary: &StreamBoundary,
        at: Instant,
    ) -> Result<StreamAcknowledgement> {
        self.validate_boundary(boundary, StreamBoundaryKind::Pause)?;
        if self.gate.closed_at() != Some(at) {
            return Err(error(
                "pause macOS camera",
                "camera gate has no matching closed Pause edge",
            ));
        }
        let handle = self.native()?;
        let mut message = [0; ERROR_CAPACITY];
        let now = unsafe {
            sxc_macos_camera_paused_clock_now(handle, message.as_mut_ptr(), message.len())
        };
        if now == 0 {
            return Err(native_error("sample macOS camera Pause clock", &message));
        }
        let mut closed = NativeClosedFile::default();
        let status = unsafe {
            sxc_macos_camera_pause_file(
                handle,
                now,
                &mut closed,
                message.as_mut_ptr(),
                message.len(),
            )
        };
        self.accept_closed(status, closed, "pause macOS camera", &message)?;
        if self.device_lost {
            return Err(error(
                "pause macOS camera",
                "the selected camera stopped before Pause completed",
            ));
        }
        self.last_generation = Some(boundary.generation);
        Ok(StreamAcknowledgement::PauseSealed {
            stream: CAMERA,
            generation: boundary.generation,
        })
    }

    /// P1 is still closed here. The prepared writer must actually be ready
    /// before this acknowledgement lets the coordinator reopen all streams.
    pub(super) fn resume(&mut self, boundary: &StreamBoundary) -> Result<StreamAcknowledgement> {
        self.validate_boundary(boundary, StreamBoundaryKind::Resume)?;
        if !self.gate.is_paused() {
            return Err(error(
                "resume macOS camera",
                "camera gate opened before writer readiness",
            ));
        }
        if self.device_lost {
            return Err(error(
                "resume macOS camera",
                "the selected camera stopped before Resume",
            ));
        }
        if self.next_index >= MAX_RUNS {
            return Err(limit_error());
        }
        if self.total_bytes >= seal::MAX_TAKE_BYTES {
            return Err(error(
                "resume macOS camera",
                "camera take reached its 64 GiB limit; stop this take",
            ));
        }
        if self.stage.is_none() {
            self.stage = Some(
                MacCameraStage::prepare_run(&self.capture_dir, &self.capture_id, self.next_index)
                    .map_err(stage_reservation_error)?,
            );
        }
        self.admission
            .reset_run()
            .map_err(|why| error("resume macOS camera", why))?;
        self.admission.set_run_timing(
            &self.capture_dir,
            &self.capture_id,
            self.stage
                .as_ref()
                .expect("stage was prepared")
                .stage_path(),
        );
        let path = stage_path(self.stage.as_ref().expect("stage was prepared"))?;
        let mut message = [0; ERROR_CAPACITY];
        let status = unsafe {
            sxc_macos_camera_resume_file(
                self.native()?,
                path.as_ptr(),
                boundary.generation,
                message.as_mut_ptr(),
                message.len(),
            )
        };
        if status != 0 {
            return Err(native_error("resume macOS camera", &message));
        }
        self.last_generation = Some(boundary.generation);
        Ok(StreamAcknowledgement::ResumeReady {
            stream: CAMERA,
            generation: boundary.generation,
        })
    }

    /// A terminal Stop first closes P1. Native shutdown drains the callback;
    /// only then may its stable Box be released and finalizer files joined.
    pub(super) fn stop(mut self) -> Result<StoppedPausedCamera> {
        if !self.gate.is_paused() {
            return Err(error(
                "stop macOS camera",
                "camera gate must close before native shutdown",
            ));
        }
        let handle = self.native()?;
        let mut closed = NativeClosedFile::default();
        let mut lost = 0;
        let mut message = [0; ERROR_CAPACITY];
        let status = unsafe {
            sxc_macos_camera_paused_shutdown(
                handle,
                &mut closed,
                &mut lost,
                message.as_mut_ptr(),
                message.len(),
            )
        };
        if status < 0 {
            return Err(native_error("stop macOS camera", &message));
        }
        // Shutdown consumed the handle, including all callback lifetimes.
        self.handle.take();
        self.device_lost |= lost != 0 || status == 2;
        self.accept_closed(status, closed, "stop macOS camera", &message)?;
        let artifacts = self
            .finalizer
            .take()
            .ok_or_else(|| error("stop macOS camera", "camera finalizer is missing"))?
            .finish()?;
        Ok(StoppedPausedCamera {
            artifacts,
            device_lost: self.device_lost,
        })
    }

    fn accept_closed(
        &mut self,
        status: i32,
        closed: NativeClosedFile,
        action: &str,
        message: &[c_char; ERROR_CAPACITY],
    ) -> Result<()> {
        if status < 0 {
            self.retain_stage();
            return Err(native_error(action, message));
        }
        if status == 2 {
            self.device_lost = true;
        }
        match closed.accepted_count {
            0 => {
                // Native promises cancelWriting only when no image append
                // succeeded. Check the exact file before stage Drop removes it.
                let empty = match self.stage.as_ref().map(empty_prepared_stage) {
                    None => true, // A prior Pause already retired this writer.
                    Some(Ok(empty)) => empty,
                    Some(Err(cause)) => {
                        self.retain_stage();
                        return Err(cause);
                    }
                };
                if status == 1 || !empty {
                    self.retain_stage();
                    return Err(error(
                        action,
                        "native camera returned NoMedia with a nonempty or unsafe stage",
                    ));
                }
                self.stage.take();
            }
            _ => {
                if status == 0 || self.next_index >= MAX_RUNS {
                    self.retain_stage();
                    return Err(error(
                        action,
                        "native camera returned an unsealed or excess nonempty file",
                    ));
                }
                let stage = self
                    .stage
                    .take()
                    .ok_or_else(|| error(action, "camera stage is missing"))?;
                let (run, total_bytes) = seal::prepare_closed_run(
                    stage,
                    closed,
                    &self.capture_id,
                    self.next_index,
                    self.total_bytes,
                )?;
                self.finalizer
                    .as_mut()
                    .ok_or_else(|| error(action, "camera finalizer is missing"))?
                    .submit(run)?;
                self.total_bytes = total_bytes;
                self.next_index += 1;
            }
        }
        Ok(())
    }

    fn validate_boundary(&self, boundary: &StreamBoundary, kind: StreamBoundaryKind) -> Result<()> {
        if boundary.kind != kind
            || boundary.generation == 0
            || !boundary.streams().contains(&CAMERA)
            || self
                .last_generation
                .is_some_and(|last| boundary.generation <= last)
        {
            return Err(error(
                "command macOS camera",
                "wrong camera boundary kind, stream, or generation",
            ));
        }
        Ok(())
    }

    fn native(&self) -> Result<*mut c_void> {
        self.handle
            .map(NonNull::as_ptr)
            .ok_or_else(|| error("command macOS camera", "native camera handle is closed"))
    }

    fn retain_stage(&mut self) {
        if let Some(stage) = self.stage.as_mut() {
            stage.retain_on_failure();
        }
    }

    fn abort(&mut self) {
        self.retain_stage();
        if let Some(handle) = self.handle.take() {
            let mut settled = 0;
            let mut message = [0; ERROR_CAPACITY];
            // The ABI consumes the handle even if the bounded writer or
            // stopRunning wait fails. It always detaches and drains callbacks.
            unsafe {
                sxc_macos_camera_paused_abort(
                    handle.as_ptr(),
                    &mut settled,
                    message.as_mut_ptr(),
                    message.len(),
                );
            }
        }
    }
}

impl Drop for NativePausedCameraRun {
    fn drop(&mut self) {
        self.abort();
    }
}
