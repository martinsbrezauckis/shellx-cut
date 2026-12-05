//! Encoder ownership exchanged under the existing serialized frame callback.

#[cfg(all(windows, feature = "capture-windows"))]
use std::time::Instant;

#[cfg(all(windows, feature = "capture-windows"))]
use record_core::Result;

#[cfg(all(windows, feature = "capture-windows"))]
use crate::windows_wgc_encoder::WgcVideoEncoder;
#[cfg(all(windows, feature = "capture-windows"))]
use crate::windows_wgc_timing::WgcTimingRecorder;

pub(crate) mod control;
pub(crate) mod frame_clock;

#[cfg(all(windows, feature = "capture-windows"))]
pub(crate) struct WriterSwap {
    pub(crate) encoder: WgcVideoEncoder,
    pub(crate) timing: WgcTimingRecorder,
}

#[cfg(all(windows, feature = "capture-windows"))]
pub(crate) struct RetiredWriter {
    pub(crate) encoder: WgcVideoEncoder,
    pub(crate) timing: WgcTimingRecorder,
    pub(crate) boundary_at: Instant,
}

#[cfg(all(windows, feature = "capture-windows"))]
pub(crate) enum WriterRotation {
    Rotated(RetiredWriter),
    Paused(WriterSwap),
    Refused(record_core::RecordError, WriterSwap),
}
#[cfg(all(windows, feature = "capture-windows"))]
pub(crate) type RotateWriter = Box<dyn FnMut(WriterSwap) -> Result<WriterRotation> + Send>;
#[cfg(all(windows, feature = "capture-windows"))]
pub(crate) type CloseCapture = Box<dyn FnOnce(Option<Instant>) -> Result<()> + Send>;
#[cfg(all(windows, feature = "capture-windows"))]
pub(crate) type TakeWriter = Box<dyn FnMut(Instant) -> Result<RetiredWriter> + Send>;
#[cfg(all(windows, feature = "capture-windows"))]
pub(crate) type TakeEmptyWriter = Box<dyn FnMut(Instant) -> Result<Option<RetiredWriter>> + Send>;
#[cfg(all(windows, feature = "capture-windows"))]
pub(crate) type WriterInsertionResult =
    std::result::Result<(), Box<(record_core::RecordError, WriterSwap)>>;
#[cfg(all(windows, feature = "capture-windows"))]
pub(crate) type InsertWriter = Box<dyn FnMut(WriterSwap) -> WriterInsertionResult + Send>;
