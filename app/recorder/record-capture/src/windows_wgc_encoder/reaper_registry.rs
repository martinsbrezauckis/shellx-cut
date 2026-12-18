//! One capture slot and a bounded pool of encoder slots. Reserve each encoder's
//! slot before startup, then convert it in place on timeout. A stalled worker
//! blocks both new captures and new writers until its cleanup completes.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

/// The publisher may be closing a writer and have one more queued while
/// capture owns an active writer and a prepared successor. This is a hard
/// admission limit, independent of the rotation and pause timing.
const MAX_WGC_WORKERS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TimedOutWgcWorker {
    pub(crate) id: u64,
    pub(crate) stage_leaf: Option<PathBuf>,
}

#[derive(Default)]
struct RegistryState {
    next_id: u64,
    workers: usize,
    entries: Vec<TimedOutWgcWorker>,
    /// Id of the capture that holds the active-capture slot, if any.
    active: Option<u64>,
}

static REGISTRY: OnceLock<Mutex<RegistryState>> = OnceLock::new();

fn registry() -> &'static Mutex<RegistryState> {
    REGISTRY.get_or_init(|| Mutex::new(RegistryState::default()))
}

pub(crate) struct WorkerSlot {
    id: u64,
}

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        let mut state = registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.workers -= 1;
        state.entries.retain(|entry| entry.id != self.id);
    }
}

/// The single active-capture slot; released on drop (normal close or early error).
pub(crate) struct CaptureSlot {
    id: u64,
}

impl Drop for CaptureSlot {
    fn drop(&mut self) {
        let mut state = registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.active == Some(self.id) {
            state.active = None;
        }
    }
}

/// Atomically admit one capture: `None` when a stalled worker is registered or
/// another capture holds the slot.
pub(crate) fn reserve_capture_slot() -> Option<CaptureSlot> {
    let mut state = registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !state.entries.is_empty() || state.active.is_some() {
        return None;
    }
    let id = state.next_id;
    state.next_id = state.next_id.saturating_add(1);
    state.active = Some(id);
    Some(CaptureSlot { id })
}

pub(super) fn reserve_worker_slot() -> Option<WorkerSlot> {
    let mut state = registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !state.entries.is_empty() || state.workers >= MAX_WGC_WORKERS {
        return None;
    }
    let id = state.next_id;
    state.next_id = state.next_id.checked_add(1)?;
    state.workers += 1;
    Some(WorkerSlot { id })
}

impl WorkerSlot {
    pub(super) fn register_timeout(self, stage_leaf: Option<PathBuf>) -> Self {
        let mut state = registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.entries.push(TimedOutWgcWorker {
            id: self.id,
            stage_leaf,
        });
        self
    }
}

/// Serialize the final writer swap with timeout registration. Acquire only
/// inside the callback lock, and never close or drop a writer under this guard.
pub(crate) fn writer_swap_guard() -> Option<impl Drop> {
    let state = registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    state.entries.is_empty().then_some(state)
}

pub(crate) fn is_busy() -> bool {
    !registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entries
        .is_empty()
}

#[cfg(test)]
pub(crate) fn snapshot() -> Vec<TimedOutWgcWorker> {
    registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entries
        .clone()
}

#[cfg(test)]
pub(crate) fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    TEST_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Barrier};

    /// Other encoder tests may leave a fake worker's reaper winding down for a few
    /// seconds; start each test from an idle registry.
    fn idle_lock() -> std::sync::MutexGuard<'static, ()> {
        let guard = test_lock();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while is_busy() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(!is_busy(), "registry did not become idle");
        guard
    }

    #[test]
    fn concurrent_reservations_admit_exactly_one() {
        let _guard = idle_lock();
        let barrier = Arc::new(Barrier::new(8));
        let done = Arc::new(Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let (barrier, done) = (barrier.clone(), done.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    let slot = reserve_capture_slot();
                    // Nobody releases before every thread has tried.
                    done.wait();
                    slot.is_some()
                })
            })
            .collect();
        let admitted = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|ok| *ok)
            .count();
        assert_eq!(admitted, 1);
        assert!(reserve_capture_slot().is_some(), "slot freed after drop");
    }

    #[test]
    fn capacity_is_reserved_before_start_and_every_reservation_can_stall() {
        let _guard = idle_lock();
        let workers: Vec<_> = (0..4).map(|_| reserve_worker_slot().unwrap()).collect();
        assert!(reserve_worker_slot().is_none());
        assert!(writer_swap_guard().is_some());
        let stalled: Vec<_> = workers
            .into_iter()
            .map(|slot| slot.register_timeout(None))
            .collect();
        assert_eq!(snapshot().len(), 4);
        assert!(writer_swap_guard().is_none());
        drop(stalled);
        assert!(reserve_worker_slot().is_some());
    }

    #[test]
    fn normal_close_releases_slot() {
        let _guard = idle_lock();
        let slot = reserve_capture_slot().expect("first");
        assert!(reserve_capture_slot().is_none());
        drop(slot);
        let again = reserve_capture_slot().expect("released slot admits again");
        drop(again);
        assert!(!is_busy());
    }

    #[test]
    fn timeout_converts_slot_into_registry_entry_with_no_gap() {
        let _guard = idle_lock();
        let slot = reserve_capture_slot().expect("admitted");
        let entry = reserve_worker_slot().unwrap().register_timeout(None);
        assert!(reserve_capture_slot().is_none(), "both held");
        drop(slot); // capture function returns
        assert!(
            reserve_capture_slot().is_none(),
            "entry alone must keep refusing"
        );
        assert!(is_busy());
        drop(entry); // reaper ended
        assert!(reserve_capture_slot().is_some());
    }

    #[test]
    fn direct_capture_refused_before_native_creation_while_slot_held() {
        let _guard = idle_lock();
        let slot = reserve_capture_slot().expect("admitted");
        let root = tempfile::tempdir().unwrap();
        let out = root.path().join("never-created");
        let cfg = crate::CaptureConfig {
            window: Some("nonexistent-test-window".into()),
            out_dir: out.display().to_string(),
            ..Default::default()
        };
        let refused = crate::live_capture()
            .unwrap()
            .capture(&cfg, Arc::new(AtomicBool::new(false)))
            .expect_err("second capture must be refused while a slot is held");
        assert_eq!(refused.code, record_core::error_codes::CONFLICT);
        assert_eq!(refused.message, crate::WGC_REAPER_ACTIVE_MESSAGE);
        assert!(!out.exists());
        drop(slot);
        // Admitted again; the bogus window then fails AFTER admission, and the
        // early error must release the slot.
        let after = crate::live_capture()
            .unwrap()
            .capture(&cfg, Arc::new(AtomicBool::new(false)))
            .expect_err("bogus window fails source resolution");
        assert_ne!(after.code, record_core::error_codes::CONFLICT, "{after:?}");
        assert!(reserve_capture_slot().is_some(), "error path released slot");
    }
}
