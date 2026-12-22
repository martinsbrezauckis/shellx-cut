//! Capture Engine start/stop and handle-anchored output finalization.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use record_core::Result;
use windows::core::{IUnknown, Interface};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFCaptureEngine, CLSID_MFCaptureEngineClassFactory, IMFAttributes, IMFByteStream,
    IMFCaptureEngine, IMFCaptureEngineClassFactory, IMFCaptureEngineOnEventCallback,
    IMFCaptureEngineOnSampleCallback, IMFCapturePreviewSink, MFCreateAttributes,
    MF_CAPTURE_ENGINE_PREFERRED_SOURCE_STREAM_FOR_VIDEO_PREVIEW,
    MF_CAPTURE_ENGINE_SINK_TYPE_PREVIEW, MF_CAPTURE_ENGINE_USE_VIDEO_DEVICE_ONLY,
};
use windows::Win32::System::Com::{CoCreateInstance, IStream, CLSCTX_INPROC_SERVER};

use super::windows_camera_devices::{find_device, CameraComApartment, MediaFoundationLease};
use super::windows_camera_gated::GatedRecordOwner;
use super::windows_camera_record::{configure_record, PreparedRecord};
use super::windows_camera_signals::{CaptureSignals, EventCallback, EventKind, SampleCallback};
use super::{camera_error, windows_error};
use crate::camera_finalization::{
    finalize_windows_no_replace, CameraMediaSeal, WindowsNoReplaceCameraStage,
};
use crate::{
    CameraFrameObservation, PauseGate, RecordingStream, StreamAcknowledgement, StreamBoundary,
    StreamBoundaryKind,
};

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(5);
const CAPTURE_EVENT_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) struct NativeCameraRun {
    // Keep all engine-owned objects before the MF/COM leases. `release_native`
    // takes them explicitly on every terminal path, including Close failure.
    obs: Option<super::windows_obs::Graph>,
    engine: Option<IMFCaptureEngine>,
    events: Option<IMFCaptureEngineOnEventCallback>,
    samples: Option<IMFCaptureEngineOnSampleCallback>,
    record_samples: Option<IMFCaptureEngineOnSampleCallback>,
    gated: Option<GatedRecordOwner>,
    gate: Option<PauseGate>,
    last_generation: u64,
    output: Option<IMFByteStream>,
    writer_stream: Option<IStream>,
    signals: Arc<CaptureSignals>,
    capture_id: String,
    picture_deadline_origin: Instant,
    stage: Option<WindowsNoReplaceCameraStage>,
    _mf: MediaFoundationLease,
    _com: CameraComApartment,
}

pub(super) struct StoppedCameraRun {
    pub(super) device_lost: bool,
    pub(super) observations: Vec<CameraFrameObservation>,
    pub(super) seal: Option<CameraMediaSeal>,
}

impl NativeCameraRun {
    pub(super) fn start(
        capture_directory: &Path,
        capture_id: &str,
        device_id: &str,
        screen_origin: Instant,
        run_offset: u32,
        gate: Option<PauseGate>,
    ) -> Result<Self> {
        let com = CameraComApartment::initialize()?;
        let mf = MediaFoundationLease::start()?;
        if device_id == super::windows_obs::device().id {
            return Self::start_obs(
                capture_directory,
                capture_id,
                screen_origin,
                run_offset,
                gate,
                com,
                mf,
            );
        }
        // Keep this encompassing lease live from enumeration through engine
        // release: the selected IMFActivate must never outlive MFStartup.
        let selected = find_device(device_id)?.ok_or_else(|| {
            camera_error(
                "start Windows camera capture",
                "selected Windows camera is no longer enumerated",
            )
        })?;
        let signals = Arc::new(CaptureSignals::new(screen_origin));
        let event_callback: IMFCaptureEngineOnEventCallback = EventCallback {
            signals: signals.clone(),
        }
        .into();
        let sample_callback: IMFCaptureEngineOnSampleCallback = SampleCallback {
            signals: signals.clone(),
        }
        .into();
        // SAFETY: this run owns the selected activation, engine, callbacks, and
        // output stream until a terminal teardown releases them in that order.
        unsafe {
            let factory: IMFCaptureEngineClassFactory = CoCreateInstance(
                &CLSID_MFCaptureEngineClassFactory,
                None,
                CLSCTX_INPROC_SERVER,
            )
            .map_err(|error| {
                windows_error("create Windows Camera Capture Engine factory", error)
            })?;
            let engine: IMFCaptureEngine = factory
                .CreateInstance(&CLSID_MFCaptureEngine)
                .map_err(|error| windows_error("create Windows Camera Capture Engine", error))?;
            let video_source: IUnknown = selected
                .activation
                .cast()
                .map_err(|error| windows_error("bind selected Windows camera", error))?;
            // Camera artifacts are video-only. Microphone and system audio
            // have separate owners; NULL attributes would also select and
            // initialize an unrelated default audio capture device.
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 1)
                .map_err(|error| windows_error("create Windows camera engine attributes", error))?;
            let attributes = attributes.ok_or_else(|| {
                camera_error(
                    "configure Windows camera engine",
                    "attribute store is unavailable",
                )
            })?;
            attributes
                .SetUINT32(&MF_CAPTURE_ENGINE_USE_VIDEO_DEVICE_ONLY, 1)
                .map_err(|error| {
                    windows_error("select video-only Windows camera capture", error)
                })?;
            engine
                .Initialize(
                    &event_callback,
                    &attributes,
                    None::<&IUnknown>,
                    &video_source,
                )
                .map_err(|error| {
                    windows_error("initialize Windows Camera Capture Engine", error)
                })?;
            if let Err(error) = signals.wait_for(EventKind::Initialized, CAPTURE_EVENT_TIMEOUT) {
                release_start_failure(
                    engine,
                    event_callback,
                    sample_callback,
                    signals,
                    None,
                    false,
                );
                return Err(error);
            }
            configure_preview(&engine, &sample_callback)?;
            if let Err(error) = engine.StartPreview() {
                release_start_failure(
                    engine,
                    event_callback,
                    sample_callback,
                    signals,
                    None,
                    false,
                );
                return Err(windows_error(
                    "start Windows camera preview sample delivery",
                    error,
                ));
            }
            if let Err(error) = signals.wait_for(EventKind::PreviewStarted, CAPTURE_EVENT_TIMEOUT) {
                release_start_failure(
                    engine,
                    event_callback,
                    sample_callback,
                    signals,
                    None,
                    false,
                );
                return Err(error);
            }
            let prepared = configure_record(
                capture_directory,
                capture_id,
                run_offset,
                &engine,
                gate.clone(),
                signals.clone(),
            )?;
            if let Err(error) = engine.StartRecord() {
                release_start_failure(
                    engine,
                    event_callback,
                    sample_callback,
                    signals,
                    Some(prepared),
                    false,
                );
                return Err(windows_error("start Windows camera recording", error));
            }
            if let Err(error) = signals.wait_for(EventKind::RecordStarted, CAPTURE_EVENT_TIMEOUT) {
                release_start_failure(
                    engine,
                    event_callback,
                    sample_callback,
                    signals,
                    Some(prepared),
                    true,
                );
                return Err(error);
            }
            if gate.is_none() {
                signals.admit_record_samples();
            }
            let first_frame = if gate.is_some() {
                signals.wait_for_first_preview_frame(FIRST_FRAME_TIMEOUT)
            } else {
                signals.wait_for_first_frame(FIRST_FRAME_TIMEOUT)
            };
            if let Err(error) = first_frame {
                // Do not leave a deterministic CREATE_NEW stage behind. Wait
                // for RecordStopped/terminal loss, then release every engine
                // alias before stage Drop requests deletion of that exact leaf.
                release_start_failure(
                    engine,
                    event_callback,
                    sample_callback,
                    signals,
                    Some(prepared),
                    true,
                );
                return Err(error);
            }
            let mut stage = prepared.stage;
            stage.retain_unfinalized();
            Ok(Self {
                obs: None,
                engine: Some(engine),
                events: Some(event_callback),
                samples: Some(sample_callback),
                record_samples: prepared.record_callback,
                gated: prepared.gated,
                gate,
                last_generation: 0,
                output: Some(prepared.output),
                writer_stream: Some(prepared.writer_stream),
                signals,
                capture_id: capture_id.to_owned(),
                picture_deadline_origin: Instant::now(),
                stage: Some(stage),
                _mf: mf,
                _com: com,
            })
        }
    }

    pub(super) fn capture_failure(
        &mut self,
        now: Instant,
    ) -> Option<crate::private_camera_owner::CameraFailure> {
        let paused = self.gate.as_ref().is_some_and(crate::PauseGate::is_paused);
        if paused {
            self.picture_deadline_origin = now;
        }
        self.signals
            .capture_failure(now, (!paused).then_some(self.picture_deadline_origin))
    }

    pub(super) fn request_boundary(
        &mut self,
        boundary: &StreamBoundary,
    ) -> Result<StreamAcknowledgement> {
        let gate = self.gate.as_ref().ok_or_else(|| {
            camera_error("command Windows camera", "shared pause gate is unavailable")
        })?;
        let gated = self.gated.as_ref().ok_or_else(|| {
            camera_error(
                "command Windows camera",
                "gated camera writer is unavailable",
            )
        })?;
        if !gate.is_paused()
            || !boundary.streams().contains(&RecordingStream::CameraVideo)
            || boundary.generation <= self.last_generation
        {
            return Err(camera_error(
                "command Windows camera",
                "camera boundary is stale or shared gate is open",
            ));
        }
        let native = self.signals.stop_snapshot();
        if native.fatal_error {
            return Err(camera_error(
                "command Windows camera",
                native
                    .first_failure
                    .unwrap_or_else(|| "Media Foundation camera writer failed".into()),
            ));
        }
        if boundary.kind == StreamBoundaryKind::Resume && !gated.record.can_resume() {
            return Ok(StreamAcknowledgement::ResumeRefused {
                stream: RecordingStream::CameraVideo,
                generation: boundary.generation,
            });
        }
        if boundary.kind == StreamBoundaryKind::Pause {
            gated.record.seal_pause();
        }
        self.last_generation = boundary.generation;
        Ok(match boundary.kind {
            StreamBoundaryKind::Pause => StreamAcknowledgement::PauseSealed {
                stream: RecordingStream::CameraVideo,
                generation: boundary.generation,
            },
            StreamBoundaryKind::Resume => StreamAcknowledgement::ResumeReady {
                stream: RecordingStream::CameraVideo,
                generation: boundary.generation,
            },
        })
    }
}

#[path = "windows_camera_stop.rs"]
mod stop;

#[path = "windows_camera_run_start_helpers.rs"]
mod start_helpers;
use start_helpers::{configure_preview, release_start_failure};

#[path = "windows_obs_run.rs"]
mod obs_run;
