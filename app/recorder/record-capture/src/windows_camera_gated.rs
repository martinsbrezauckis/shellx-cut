//! Windows camera record-sample admission into an anchored MP4 sink writer.
//!
//! Capture Engine's record callback replaces SetOutputByteStream. A second
//! Media Foundation sink writer owns that exact reserved byte stream; the
//! callback forwards only samples admitted by the shared take gate.

use std::fs::OpenOptions;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use record_core::Result;
use record_recovery::camera_timing::{
    camera_resume_marker, clear_camera_resume_marker, CameraTimingPin,
};
use windows::core::implement;
use windows::Win32::Media::MediaFoundation::{
    IMFCaptureEngineOnSampleCallback, IMFCaptureEngineOnSampleCallback_Impl, IMFSample,
    IMFSinkWriter, MFSampleExtension_DeviceTimestamp,
};
use windows::Win32::System::Com::{IAgileObject, IAgileObject_Impl};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

use super::windows_camera_signals::CaptureSignals;
use super::windows_error;
use crate::windows_camera_gated_clock::{
    camera_device_instant, camera_only_first_pts, compact_native_time, recording_sample,
    CameraDeviceBracket, CameraOnlySample, GatedState,
};
use crate::PauseGate;

#[path = "windows_camera_gated_writer.rs"]
mod writer;
pub(super) use writer::GatedRecordOwner;
use writer::{write_timed_sample, WriterState};

pub(super) struct GatedRecord {
    stream: u32,
    gate: PauseGate,
    signals: Arc<CaptureSignals>,
    serial: Mutex<WriterState>,
    accepting: AtomicBool,
    capture_dir: PathBuf,
    capture_id: String,
    run_leaf: String,
    media_path: PathBuf,
}

impl GatedRecord {
    pub(super) fn on_sample(&self, sample: &IMFSample) -> windows::core::Result<()> {
        let mut serial = self
            .serial
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !self.accepting.load(Ordering::Acquire) {
            return Ok(());
        }
        let WriterState { writer, timing } = &mut *serial;
        let result = writer.borrow().and_then(|writer| {
            writer.map_or(Ok(()), |writer| self.record_sample(timing, sample, writer))
        });
        result.inspect_err(|error| {
            self.accepting.store(false, Ordering::Release);
            self.signals.note_gated_error(error);
        })
    }

    fn record_sample(
        &self,
        serial: &mut GatedState,
        sample: &IMFSample,
        writer: &IMFSinkWriter,
    ) -> windows::core::Result<()> {
        self.finish_pending_resume(serial)?;
        if serial.resume_pending.is_some() {
            return Ok(());
        }
        let generation = self.gate.camera_only_activation_generation();
        if generation.is_none() && self.gate.is_paused() {
            return Ok(());
        }
        let duration_hns = unsafe { sample.GetSampleDuration()? };
        if duration_hns <= 0 {
            return Ok(());
        }
        let native_hns = unsafe { sample.GetSampleTime()? };
        let placement = self.sample_placement(sample, generation.is_some());
        if let Some(generation) = generation {
            let Some(admission) = CameraOnlySample::admit(&self.gate, generation, placement?)
            else {
                return Ok(()); // queued pre-probe frame; still paused
            };
            return self.write_camera_only_sample(
                serial,
                sample,
                writer,
                admission,
                native_hns,
                duration_hns,
            );
        }
        let Some((captured_at, compact)) = recording_sample(&self.gate, placement.ok()) else {
            return Ok(());
        };
        let compact_hns = compact_native_time(serial, native_hns, captured_at, compact)
            .ok_or_else(invalid_clock)?;
        write_timed_sample(writer, self.stream, serial, sample, compact_hns)?;
        self.signals
            .on_gated_sample(compact_hns, duration_hns, captured_at);
        if self.signals.stop_snapshot().fatal_error {
            return Err(invalid_clock());
        }
        self.publish_first_timing(serial, compact, compact_hns, native_hns)?;
        serial.last_written_end_hns = Some(
            compact_hns
                .checked_add(duration_hns)
                .ok_or_else(invalid_clock)?,
        );
        Ok(())
    }

    fn sample_placement(
        &self,
        sample: &IMFSample,
        activation_pending: bool,
    ) -> windows::core::Result<CameraDeviceBracket> {
        let note_refusal = |reason: &str| {
            if activation_pending {
                self.signals.note_gated_refusal(reason);
            }
        };
        // Media Foundation can deliver a sample that was captured before
        // ResumeReady after its callback queue drains. Its driver QPC
        // timestamp, not callback arrival, determines freshness.
        let driver_hns =
            unsafe { sample.GetUINT64(&MFSampleExtension_DeviceTimestamp) }.map_err(|_| {
                note_refusal("The selected camera did not supply a capture timestamp.");
                invalid_clock()
            })?;
        let mut frequency = 0_i64;
        unsafe { QueryPerformanceFrequency(&mut frequency) }.map_err(|_| {
            note_refusal("The camera capture clock is unavailable.");
            invalid_clock()
        })?;
        for _ in 0..3 {
            let mut ticks = 0_i64;
            let before = Instant::now();
            unsafe { QueryPerformanceCounter(&mut ticks) }.map_err(|_| {
                note_refusal("The camera capture clock could not be read.");
                invalid_clock()
            })?;
            let after = Instant::now();
            if let Some(bracket) =
                camera_device_instant(before, after, ticks, frequency, driver_hns)
            {
                return Ok(bracket);
            }
        }
        note_refusal(
            "Windows camera driver timestamp cannot be placed in a bounded capture-clock sample",
        );
        Err(invalid_clock())
    }

    fn write_camera_only_sample(
        &self,
        serial: &mut GatedState,
        sample: &IMFSample,
        writer: &IMFSinkWriter,
        admission: CameraOnlySample,
        native_hns: i64,
        duration_hns: i64,
    ) -> windows::core::Result<()> {
        let first_hns = camera_only_first_pts(serial);
        let native_origin = native_hns
            .checked_sub(first_hns)
            .ok_or_else(invalid_clock)?;
        let end_hns = first_hns
            .checked_add(duration_hns)
            .ok_or_else(invalid_clock)?;

        // Mark the whole run before a provisional sample can reach the sink.
        // An interrupted or refused activation leaves this run outside recovery.
        let marker = camera_resume_marker(&self.media_path);
        let pending = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)
            .map_err(|_| invalid_clock())?;
        serial.resume_pending = Some(admission.captured_at);
        pending.sync_all().map_err(|_| invalid_clock())?;
        drop(pending);
        admission
            .write(&self.gate, || {
                write_timed_sample(writer, self.stream, serial, sample, first_hns)
            })
            .ok_or_else(invalid_clock)??;
        self.signals
            .on_gated_sample(first_hns, duration_hns, admission.captured_at);
        if self.signals.stop_snapshot().fatal_error {
            return Err(invalid_clock());
        }
        self.publish_first_timing(serial, admission.compact, first_hns, native_hns)?;
        self.gate
            .note_camera_only_picture(admission.generation, admission.captured_at)
            .map_err(|reason| {
                self.signals.note_gated_refusal(&reason);
                invalid_clock()
            })?;

        serial.first = Some((native_origin, admission.captured_at, admission.compact));
        serial.last_written_end_hns = Some(end_hns);
        Ok(())
    }

    fn publish_first_timing(
        &self,
        state: &mut GatedState,
        compact: Duration,
        writer_pts_hns: i64,
        native_pts_hns: i64,
    ) -> windows::core::Result<()> {
        if state.timing_published {
            return Ok(());
        }
        let compact_ns = u64::try_from(compact.as_nanos()).map_err(|_| invalid_clock())?;
        let media_ns = u64::try_from(writer_pts_hns)
            .ok()
            .and_then(|value| value.checked_mul(100))
            .ok_or_else(invalid_clock)?;
        let native_ns = u64::try_from(native_pts_hns)
            .ok()
            .and_then(|value| value.checked_mul(100))
            .ok_or_else(invalid_clock)?;
        CameraTimingPin::publish_first(
            &self.capture_dir,
            &self.capture_id,
            &self.run_leaf,
            &self.media_path,
            compact_ns,
            media_ns,
            native_ns,
        )
        .map_err(|_| {
            self.signals
                .note_gated_refusal("The camera's first-frame timing could not be saved.");
            invalid_clock()
        })?;
        state.timing_published = true;
        Ok(())
    }

    /// The camera callback proposes the frame. Only the screen journal owner
    /// opens that exact instant, after its durable PauseEnd. Until then the
    /// marker keeps the whole provisional run out of recovery.
    fn finish_pending_resume(&self, serial: &mut GatedState) -> windows::core::Result<()> {
        if serial.resume_pending.is_some()
            && serial.resume_pending == self.gate.last_recording_started_at()
        {
            clear_camera_resume_marker(&self.media_path).map_err(|_| invalid_clock())?;
            serial.resume_pending = None;
        }
        Ok(())
    }

    pub(super) fn can_resume(&self) -> bool {
        let serial = self
            .serial
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        serial.timing.resume_pending.is_none()
            || serial.timing.resume_pending == self.gate.last_recording_started_at()
    }

    /// PauseSealed must follow every callback already writing at the edge.
    pub(super) fn seal_pause(&self) {
        let _serial = self
            .serial
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
    }

    pub(super) fn finalize(&self) -> Result<bool> {
        self.accepting.store(false, Ordering::Release);
        let mut serial = self
            .serial
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.finish_pending_resume(&mut serial.timing)
            .map_err(|error| windows_error("close Windows camera Resume reservation", error))?;
        if serial.timing.resume_pending.is_some() {
            return Ok(false);
        }
        let Some(writer) = serial
            .writer
            .borrow()
            .map_err(|error| windows_error("access Windows gated camera writer", error))?
        else {
            return Ok(false);
        };
        unsafe { writer.Finalize() }
            .map_err(|error| windows_error("finalize Windows gated camera writer", error))?;
        Ok(true)
    }
}

fn invalid_clock() -> windows::core::Error {
    windows::core::Error::from_hresult(windows::core::HRESULT(0x80070057_u32 as i32))
}

#[implement(IMFCaptureEngineOnSampleCallback, IAgileObject)]
pub(super) struct RecordSampleCallback {
    pub(super) gated: Arc<GatedRecord>,
}

impl IMFCaptureEngineOnSampleCallback_Impl for RecordSampleCallback_Impl {
    fn OnSample(&self, sample: windows::core::Ref<IMFSample>) -> windows::core::Result<()> {
        let sample = sample.ok()?;
        self.gated.on_sample(sample)
    }
}

impl IAgileObject_Impl for RecordSampleCallback_Impl {}
