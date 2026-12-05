//! An owner-thread sink writer with a revocable callback borrow.

use std::{ffi::c_void, path::Path, ptr};
use windows::core::Interface;
use windows::Win32::Foundation::RPC_E_WRONG_THREAD;
use windows::Win32::Media::MediaFoundation::MFCreateSample;
use windows::Win32::System::Com::{CoGetApartmentType, APTTYPE, APTTYPEQUALIFIER, APTTYPE_MTA};

use super::*;

pub(in super::super) struct GatedRecordOwner {
    pub(in super::super) record: Arc<GatedRecord>,
    _writer: IMFSinkWriter,
}

impl GatedRecordOwner {
    pub(in super::super) fn new(
        writer: IMFSinkWriter,
        stream: u32,
        gate: PauseGate,
        signals: Arc<CaptureSignals>,
        capture_dir: &Path,
        capture_id: &str,
        run_leaf: &str,
    ) -> Result<Self> {
        require_mta()
            .map_err(|error| windows_error("verify Windows camera writer apartment", error))?;
        Ok(Self {
            record: Arc::new(GatedRecord {
                stream,
                gate,
                signals,
                serial: Mutex::new(WriterState {
                    writer: MtaSinkWriterRef(writer.as_raw()),
                    timing: GatedState::default(),
                }),
                accepting: AtomicBool::new(true),
                capture_dir: capture_dir.to_path_buf(),
                capture_id: capture_id.into(),
                run_leaf: run_leaf.into(),
                media_path: capture_dir.join("camera").join(run_leaf),
            }),
            _writer: writer,
        })
    }
}

impl Drop for GatedRecordOwner {
    fn drop(&mut self) {
        // Wait for any active callback and revoke the borrow before the owner
        // releases its COM reference. Even a late callback can safely drop its Arc.
        self.record
            .serial
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .writer
            .0 = ptr::null_mut();
    }
}

pub(super) struct WriterState {
    pub(super) writer: MtaSinkWriterRef,
    pub(super) timing: GatedState,
}

pub(super) struct MtaSinkWriterRef(*mut c_void);

// SAFETY: MF dispatches callbacks on MTA work-queue threads. The in-process
// IMFSinkWriter is created on the owner's MTA, and COM allows direct calls
// from other threads in that same apartment. borrow() enforces that constraint.
// The gate mutex serializes calls and the owner revokes the pointer under it
// before Release. The callback pointer carries no COM reference of its own.
// https://learn.microsoft.com/windows/win32/medfound/media-foundation-and-com
// https://learn.microsoft.com/windows/win32/com/multithreaded-apartments
unsafe impl Send for MtaSinkWriterRef {}

impl MtaSinkWriterRef {
    pub(super) fn borrow(&self) -> windows::core::Result<Option<&IMFSinkWriter>> {
        require_mta()?;
        // SAFETY: the owner holds the reference while this locked borrow lives.
        // A null pointer means the owner has already revoked it.
        Ok(unsafe { IMFSinkWriter::from_raw_borrowed(&self.0) })
    }
}

pub(super) fn write_timed_sample(
    writer: &IMFSinkWriter,
    stream: u32,
    state: &mut GatedState,
    sample: &IMFSample,
    compact_pts: i64,
) -> windows::core::Result<()> {
    use crate::windows_camera_gated_clock::check_raw_timestamp;

    check_raw_timestamp(compact_pts, state.last_written_pts).ok_or_else(invalid_clock)?;
    // The raw camera sample can also feed preview. Give the encoder its own
    // sample header while retaining the existing Media Foundation buffers.
    // The encoder assigns decode time to the pictures admitted by the gate.
    unsafe {
        let admitted = MFCreateSample()?;
        for index in 0..sample.GetBufferCount()? {
            admitted.AddBuffer(&sample.GetBufferByIndex(index)?)?;
        }
        admitted.SetSampleTime(compact_pts)?;
        admitted.SetSampleDuration(sample.GetSampleDuration()?)?;
        writer.WriteSample(stream, &admitted)?;
    }
    state.last_written_pts = Some(compact_pts);
    Ok(())
}

fn require_mta() -> windows::core::Result<()> {
    let mut apartment = APTTYPE::default();
    let mut qualifier = APTTYPEQUALIFIER::default();
    // SAFETY: both outputs remain writable for the duration of this call.
    unsafe { CoGetApartmentType(&mut apartment, &mut qualifier)? };
    if apartment != APTTYPE_MTA {
        return Err(windows::core::Error::from_hresult(RPC_E_WRONG_THREAD));
    }
    Ok(())
}
