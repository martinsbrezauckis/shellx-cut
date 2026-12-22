//! Selected OBS DirectShow graph. Listing never activates a capture filter.
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::{Arc, Mutex};

use record_core::Result;
use sha2::{Digest, Sha256};
use windows::core::HRESULT;
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG};
use windows::Win32::Media::MediaFoundation::{
    MFCreateMemoryBuffer, MFCreateSample, MFSampleExtension_DeviceTimestamp,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

use super::windows_camera_devices::CameraComApartment;
use super::windows_camera_gated::GatedRecord;
use super::windows_camera_signals::CaptureSignals;
use super::{camera_error, windows_error};
use crate::CameraDevice;

type SampleFn = unsafe extern "C" fn(*mut c_void, *const u8, usize, i64) -> i32;

unsafe extern "C" {
    fn cut_obs_present() -> i32;
    fn cut_obs_prepare(
        graph: *mut *mut c_void,
        width: *mut u32,
        height: *mut u32,
        duration: *mut i64,
    ) -> i32;
    fn cut_obs_start(graph: *mut c_void, callback: SampleFn, context: *mut c_void) -> i32;
    fn cut_obs_stop(graph: *mut c_void) -> i32;
    fn cut_obs_destroy(graph: *mut c_void);
}

pub(super) fn present() -> bool {
    // SAFETY: the owner initialized COM. Only a single matching registration qualifies.
    unsafe { cut_obs_present() == 1 }
}

pub(super) fn device() -> CameraDevice {
    // The bridge admits a single exact filter class and moniker, never an
    // index, friendly-name substring or a fallback physical camera.
    let key = Sha256::digest(b"shellx-cut/windows-camera/dshow-obs/v1");
    CameraDevice {
        id: format!("win_camera_{key:x}"),
        label: "OBS Virtual Camera".into(),
    }
}

pub(super) struct Graph {
    raw: NonNull<c_void>,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) duration: i64,
    callback: Option<Box<Callback>>,
}

impl Graph {
    pub(super) fn prepare() -> Result<Self> {
        let (mut width, mut height, mut duration) = (0, 0, 0);
        let mut raw = ptr::null_mut();
        // SAFETY: all out-pointers are valid and owned only by this call.
        let status = unsafe { cut_obs_prepare(&mut raw, &mut width, &mut height, &mut duration) };
        HRESULT(status)
            .ok()
            .map_err(|e| windows_error("open OBS Virtual Camera", e))?;
        let raw = NonNull::new(raw)
            .ok_or_else(|| camera_error("open OBS Virtual Camera", "no capture graph"))?;
        let graph = Self {
            raw,
            width,
            height,
            duration,
            callback: None,
        };
        if packed_bytes(width, height).is_none() || duration <= 0 {
            return Err(camera_error(
                "read OBS camera format",
                "expected packed NV12 video",
            ));
        }
        Ok(graph)
    }

    pub(super) fn start(
        &mut self,
        gated: Arc<GatedRecord>,
        signals: Arc<CaptureSignals>,
    ) -> Result<()> {
        let size = packed_bytes(self.width, self.height)
            .ok_or_else(|| camera_error("start OBS camera", "invalid frame size"))?;
        if self.callback.is_some() {
            return Err(camera_error("start OBS camera", "already running"));
        }
        let context = self.callback.insert(Box::new(Callback {
            size,
            duration: self.duration,
            signals,
            gated,
            clock: Mutex::new(GraphClock::default()),
        }));
        // SAFETY: the boxed context remains stable until destroy has drained
        // all callbacks, including on an unsuccessful graph start.
        let status = unsafe {
            cut_obs_start(
                self.raw.as_ptr(),
                deliver,
                ptr::from_ref(context.as_ref()).cast_mut().cast(),
            )
        };
        HRESULT(status)
            .ok()
            .map_err(|e| windows_error("start OBS camera", e))
    }

    pub(super) fn stop(&mut self) -> Result<()> {
        // SAFETY: this is the original owner MTA. Native stop closes admission
        // and drains every callback before it reports Stop or callback status.
        let status = unsafe { cut_obs_stop(self.raw.as_ptr()) };
        HRESULT(status)
            .ok()
            .map_err(|error| windows_error("stop OBS Virtual Camera", error))
    }
}

impl Drop for Graph {
    fn drop(&mut self) {
        // SAFETY: single owner on the original MTA. Revokes the callback
        // and waits for pending deliveries before Callback can be dropped.
        unsafe { cut_obs_destroy(self.raw.as_ptr()) };
    }
}

fn packed_bytes(w: u32, h: u32) -> Option<u32> {
    if w == 0 || h == 0 || !w.is_multiple_of(2) || !h.is_multiple_of(2) {
        return None;
    }
    w.checked_mul(h)?.checked_mul(3).map(|v| v / 2)
}

#[derive(Default)]
struct GraphClock {
    origin: Option<i64>,
    last: Option<i64>,
}

impl GraphClock {
    // OBS gives a timestamp in the graph's time domain, not a device QPC.
    // Use the smallest observed clock offset. A late callback must never
    // move a queued frame across a pause boundary into the resumed take.
    fn place(&mut self, pts: i64, now: i64) -> Option<u64> {
        if self.last.is_some_and(|last| pts <= last) {
            return None;
        }
        let offset = now.checked_sub(pts)?;
        let origin = self.origin.map_or(offset, |prev| prev.min(offset));
        let stamp = u64::try_from(origin.checked_add(pts)?).ok()?;
        self.origin = Some(origin);
        self.last = Some(pts);
        Some(stamp)
    }
}

fn counter_hns() -> windows::core::Result<i64> {
    let (mut frequency, mut ticks) = (0, 0);
    // SAFETY: each function writes one signed 64-bit counter.
    unsafe {
        QueryPerformanceFrequency(&mut frequency)?;
        QueryPerformanceCounter(&mut ticks)?;
    }
    if frequency <= 0 || ticks < 0 {
        return Err(E_FAIL.into());
    }
    i64::try_from(i128::from(ticks) * 10_000_000 / i128::from(frequency)).map_err(|_| E_FAIL.into())
}

struct Callback {
    size: u32,
    duration: i64,
    signals: Arc<CaptureSignals>,
    gated: Arc<GatedRecord>,
    clock: Mutex<GraphClock>,
}

unsafe extern "C" fn deliver(opaque: *mut c_void, bytes: *const u8, len: usize, pts: i64) -> i32 {
    if opaque.is_null() {
        return E_INVALIDARG.0;
    }
    // SAFETY: start supplied this stable pointer and destroy drains all
    // deliveries. Mutable clock state and writer access are serialized.
    let callback = unsafe { &*opaque.cast::<Callback>() };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if bytes.is_null() || len != callback.size as usize {
            return Err(E_INVALIDARG.into());
        }
        // SAFETY: the bridge holds this exact packed sample until return.
        callback.write(unsafe { std::slice::from_raw_parts(bytes, len) }, pts)
    }))
    .unwrap_or_else(|_| Err(E_FAIL.into()));
    match result {
        Ok(()) => 0,
        Err(error) => {
            callback.signals.note_gated_error(&error);
            error.code().0
        }
    }
}

impl Callback {
    fn write(&self, bytes: &[u8], pts: i64) -> windows::core::Result<()> {
        let now = counter_hns()?;
        let mut clock = self
            .clock
            .lock()
            .map_err(|_| windows::core::Error::from(E_FAIL))?;
        let device_time = clock.place(pts, now).ok_or(E_INVALIDARG)?;
        let _com =
            CameraComApartment::initialize().map_err(|_| windows::core::Error::from(E_FAIL))?;
        // SAFETY: the input is a verified NV12 frame of exactly size bytes.
        // Lock returns a distinct MF allocation. Unlock before handing it on.
        let sample = unsafe {
            let buffer = MFCreateMemoryBuffer(self.size)?;
            let mut dst = ptr::null_mut();
            buffer.Lock(&mut dst, None, None)?;
            ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(self.size)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleDuration(self.duration)?;
            sample.SetSampleTime(pts)?;
            sample.SetUINT64(&MFSampleExtension_DeviceTimestamp, device_time)?;
            sample
        };
        self.gated.on_sample(&sample)?;
        // Like MF Preview, a real buffer acknowledges startup even while
        // the shared gate is preparing. Only the writer counts saved frames.
        self.signals.on_sample(pts.max(0), self.duration);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn obs_camera_id_is_opaque_and_stable() {
        let id = device().id;
        assert_eq!(id, device().id);
        assert!(id.starts_with("win_camera_"));
        assert_eq!(id.len(), "win_camera_".len() + 64);
    }
    #[test]
    fn nv12_needs_even_dimensions_and_a_bounded_allocation() {
        assert_eq!(packed_bytes(1920, 1080), Some(3110400));
        for (w, h) in [(0, 2), (4, 3), (3, 4), (65536, 65536)] {
            assert_eq!(packed_bytes(w, h), None);
        }
    }
    #[test]
    fn queued_frame_keeps_graph_time_despite_delayed_delivery() {
        let mut clock = GraphClock::default();
        assert_eq!(clock.place(200, 1000), Some(1000));
        assert_eq!(clock.place(210, 1300), Some(1010));
        assert_eq!(clock.place(220, 1018), Some(1018));
        assert_eq!(clock.place(220, 2000), None);
        assert_eq!(clock.place(210, 2100), None);
        assert_eq!(clock.place(i64::MIN, 1000), None);
    }
}
