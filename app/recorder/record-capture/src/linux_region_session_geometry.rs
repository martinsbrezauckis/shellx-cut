//! Negotiated physical frame size for one consented Linux portal stream.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub(crate) struct RegionFrameGeometry {
    state: Arc<Mutex<GeometryState>>,
    live: LinuxRegionValidity,
}

/// Shared one-way source latch. False means no new pixels or cursor metadata may
/// enter any recorder writer, even if a node ID is reused at the same size.
#[derive(Clone)]
pub struct LinuxRegionValidity(Arc<AtomicBool>);

impl LinuxRegionValidity {
    pub fn is_live(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

impl Default for RegionFrameGeometry {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(GeometryState::default())),
            live: LinuxRegionValidity(Arc::new(AtomicBool::new(true))),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct GeometryState {
    first: Option<(u32, u32)>,
    source_serial: Option<u64>,
    changed: bool,
    source_lost: bool,
}

impl RegionFrameGeometry {
    pub(crate) fn observe_serial(&self, serial: u64) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if serial == 0 || state.source_serial.is_some_and(|first| first != serial) {
            state.source_lost = true;
            self.live.0.store(false, Ordering::Release);
        } else {
            state.source_serial = Some(serial);
        }
    }

    pub(crate) fn source_serial(&self) -> Option<u64> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        (!state.changed && !state.source_lost && self.live.is_live())
            .then_some(state.source_serial)
            .flatten()
    }

    /// Called only from the PipeWire format callback. A new size invalidates the
    /// selection even if a later negotiation returns to the first size.
    pub(crate) fn observe(&self, width: u32, height: u32) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if width == 0 || height == 0 {
            state.changed = true;
            self.live.0.store(false, Ordering::Release);
            return;
        }
        if let Some(first) = state.first {
            if first != (width, height) {
                state.changed = true;
                self.live.0.store(false, Ordering::Release);
            }
        } else {
            state.first = Some((width, height));
        }
    }

    pub(crate) fn source_lost(&self) {
        self.live.0.store(false, Ordering::Release);
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .source_lost = true;
    }

    pub(crate) fn current(&self) -> Option<(u32, u32)> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (!state.changed && !state.source_lost)
            .then_some(state.first)
            .flatten()
    }

    pub(crate) fn invalidated(&self) -> bool {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.changed || state.source_lost || !self.live.is_live()
    }

    pub(crate) fn validity(&self) -> LinuxRegionValidity {
        self.live.clone()
    }
}

pub(crate) fn bmp_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(..2)? != b"BM" {
        return None;
    }
    let width = u32::from_le_bytes(bytes.get(18..22)?.try_into().ok()?);
    let height = i32::from_le_bytes(bytes.get(22..26)?.try_into().ok()?).unsigned_abs();
    (width > 0 && height > 0).then_some((width, height))
}
