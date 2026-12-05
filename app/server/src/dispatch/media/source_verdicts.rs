//! Per-project in-memory table of remembered source-file verification verdicts.
//!
//! Keyed in memory by `(asset_id, recorded_path, recorded_hash)` for the open
//! project and backed by one installation-local index file under
//! `private_work::work_root()` (`cut_media::source_verdict`). Never stores
//! anything inside `.cutproj`.

use cut_media::source_verdict::{
    load_project_index, save_project_index, FileStat, LocalSourceVerdict, LocalVerdictIndex,
    LocalVerdictKind,
};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const SAVE_INTERVAL: Duration = Duration::from_secs(1);

// Use the verbatim/plain fast path only for ordinary absolute names. Win32
// normalizes some names (e.g. trailing dots, spaces and device names) that a
// verbatim path can instead refer to literally. Those and all other ambiguous
// forms must be canonicalized on a blocking worker. Do not fold case.
#[cfg(any(windows, test))]
pub(super) fn windows_plain_path(path: &str) -> String {
    if path.starts_with("\\\\?\\") && path.contains('/') {
        return path.to_owned();
    }
    let path = path.replace('/', "\\");
    let plain = if let Some(rest) = path.strip_prefix("\\\\?\\UNC\\") {
        format!("\\\\{rest}")
    } else if let Some(rest) = path.strip_prefix("\\\\?\\") {
        rest.to_owned()
    } else {
        path.clone()
    };
    if safe_windows_plain_path(&plain) {
        plain
    } else {
        path
    }
}

#[cfg(any(windows, test))]
fn safe_windows_plain_path(path: &str) -> bool {
    // Long, non-ASCII and unusual names are resolved by the filesystem rather
    // than guessing about Windows namespace and per-directory policies.
    if path.len() >= 240 || !path.is_ascii() {
        return false;
    }
    let rest = if let Some(rest) = path.strip_prefix("\\\\") {
        if rest.split('\\').filter(|part| !part.is_empty()).count() < 2 {
            return false;
        }
        rest
    } else if path.as_bytes().get(1..3) == Some(&b":\\"[..])
        && path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
    {
        &path[3..]
    } else {
        return false;
    };
    rest.split('\\')
        .filter(|part| !part.is_empty())
        .all(|part| {
            if part.ends_with(' ')
                || part.ends_with('.')
                || !part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b' '))
            {
                return false;
            }
            let stem = part
                .split('.')
                .next()
                .unwrap_or_default()
                .trim_end_matches(' ')
                .to_ascii_uppercase();
            if matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            ) {
                return false;
            }
            !(stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && matches!(stem.as_bytes()[3], b'1'..=b'9'))
        })
}

fn project_paths_match(active: Option<&Path>, candidate: &Path) -> bool {
    let Some(active) = active else { return false };
    #[cfg(windows)]
    {
        active == candidate
            || matches!((active.to_str(), candidate.to_str()), (Some(a), Some(b))
                if windows_plain_path(a) == windows_plain_path(b))
    }
    #[cfg(not(windows))]
    {
        active == candidate
    }
}

/// Verdict for a project asset source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VerdictKind {
    Unchanged,
    Changed,
    Missing,
    UnverifiedRecord,
    NotChecked,
}

/// Key in the per-open-project memory table.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct VerdictKey {
    pub(crate) asset_id: String,
    pub(crate) recorded_path: String,
    pub(crate) recorded_hash: String,
}

/// In-memory verdict paired with the observed file stat and canonical path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MemoryVerdict {
    pub(crate) kind: VerdictKind,
    pub(crate) stat: Option<FileStat>,
    pub(crate) canonical_path: Option<PathBuf>,
}

#[cfg(test)]
#[derive(Debug, Clone)]
pub(crate) struct SaveRecord {
    pub(crate) thread_id: std::thread::ThreadId,
}

#[derive(Default)]
struct SourceVerdictsInner {
    project_dir: Option<PathBuf>,
    generation: u64,
    entries: HashMap<VerdictKey, MemoryVerdict>,
    // Mutations that arrive after a project was closed/switched are held by
    // project identity until it is next opened; they must not leak to another.
    inactive_entries: HashMap<PathBuf, HashMap<VerdictKey, MemoryVerdict>>,
    local_index: LocalVerdictIndex,
    local_index_dirty: bool,
    last_save_at: Option<Instant>,
    save_scheduled: bool,
    open_pass_cancel: Option<Arc<AtomicBool>>,
    open_pass_running: bool,
}

type InflightSignal = Arc<(Mutex<bool>, Condvar)>;
type DeferredWork = Box<dyn FnOnce(&SourceVerdicts) + Send>;

#[derive(Default)]
struct DeferredState {
    running: bool,
    work: VecDeque<DeferredWork>,
}

#[cfg(test)]
pub(crate) struct OpenPassTestGate {
    pub(crate) target_asset: String,
    pub(crate) reached: Arc<tokio::sync::Notify>,
    pub(crate) resume: Arc<(Mutex<bool>, Condvar)>,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy)]
struct TestCtimeOverride {
    expected_real_ctime: Option<i128>,
    override_ctime: i128,
}

#[derive(Default)]
struct SourceVerdictsCore {
    inner: Mutex<SourceVerdictsInner>,
    io_lock: Mutex<()>,
    inflight: Mutex<HashMap<(PathBuf, String), InflightSignal>>,
    deferred: Mutex<DeferredState>,
    deferred_done: Condvar,
    #[cfg(test)]
    fail_path_worker: AtomicBool,
    hash_reads: AtomicU64,
    #[cfg(test)]
    save_count: AtomicU64,
    #[cfg(test)]
    save_records: Mutex<Vec<SaveRecord>>,
    #[cfg(test)]
    open_pass_gate: Mutex<Option<OpenPassTestGate>>,
    #[cfg(test)]
    test_ctime_overrides: Mutex<HashMap<PathBuf, TestCtimeOverride>>,
    #[cfg(test)]
    before_write_hook: Mutex<Option<SaveHook>>,
    #[cfg(test)]
    inactive_record_hook: Mutex<Option<SaveHook>>,
    #[cfg(test)]
    inactive_forget_hook: Mutex<Option<SaveHook>>,
    open_pass_done: tokio::sync::Notify,
}

/// Per-`AppState` source verification cache and full-hash read counter.
///
/// Lock order (never violated, never held across `.await`):
/// - `inflight` is acquired alone to reserve/release a `(canonical, hash)` slot.
/// - `deferred` -> `inner` for mutation admission; the queue worker releases
///   `deferred` before executing work. Waiters release it while waiting.
/// - `io_lock` -> `inner`: any snapshot taken for persistence is cloned from
///   `inner` while holding `io_lock`, then written to disk after releasing `inner`.
/// - Waiting for deferred work happens before taking `io_lock` or `inner`.
#[derive(Default)]
pub(crate) struct SourceVerdicts {
    core: Arc<SourceVerdictsCore>,
}

/// Serializes Tier-2 hashing for one `(canonical_path, recorded_hash)` pair.
pub(crate) struct InflightGuard<'a> {
    owner: &'a SourceVerdicts,
    key: (PathBuf, String),
    signal: InflightSignal,
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        {
            let mut inflight = self
                .owner
                .core
                .inflight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inflight.remove(&self.key);
        }
        let (lock, condvar) = &*self.signal;
        let mut done = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *done = true;
        condvar.notify_all();
    }
}

#[cfg(test)]
type SaveHook = Box<dyn FnOnce() + Send>;

#[cfg(test)]
fn before_io_lock_hooks() -> &'static Mutex<Vec<SaveHook>> {
    static HOOKS: std::sync::OnceLock<Mutex<Vec<SaveHook>>> = std::sync::OnceLock::new();
    HOOKS.get_or_init(|| Mutex::new(Vec::new()))
}

#[cfg(test)]
pub(super) fn install_before_io_lock_hook(hook: SaveHook) {
    before_io_lock_hooks()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(hook);
}

#[cfg(test)]
fn run_before_io_lock_hook() {
    let hook = {
        let mut guard = before_io_lock_hooks()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.is_empty() {
            None
        } else {
            Some(guard.remove(0))
        }
    };
    if let Some(hook) = hook {
        hook();
    }
}

impl SourceVerdictsCore {
    // The queue preserves mutation order when an async caller supplies an
    // unfamiliar project spelling. Resolution and any index I/O happen on a
    // dedicated blocking worker, never while the runtime is executing it.
    fn enqueue_locked(
        self: &Arc<Self>,
        mut deferred: std::sync::MutexGuard<'_, DeferredState>,
        work: DeferredWork,
    ) {
        deferred.work.push_back(work);
        if deferred.running {
            return;
        }
        deferred.running = true;
        drop(deferred);
        let core = self.clone();
        #[cfg(test)]
        let fail_start = self.fail_path_worker.swap(false, Ordering::AcqRel);
        #[cfg(not(test))]
        let fail_start = false;
        if fail_start
            || std::thread::Builder::new()
                .name("source-verdict-paths".into())
                .spawn(move || {
                    let owner = SourceVerdicts { core: core.clone() };
                    loop {
                        let work = {
                            let mut deferred = core
                                .deferred
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            match deferred.work.pop_front() {
                                Some(work) => work,
                                None => {
                                    deferred.running = false;
                                    core.deferred_done.notify_all();
                                    return;
                                }
                            }
                        };
                        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&owner)))
                            .is_err()
                        {
                            core.discard_cached_verdicts();
                            tracing::warn!(
                            "source verdict path resolution failed; the verdict will be rechecked"
                        );
                        }
                    }
                })
                .is_err()
        {
            let mut deferred = self
                .deferred
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            deferred.work.clear();
            self.discard_cached_verdicts();
            deferred.running = false;
            self.deferred_done.notify_all();
            tracing::warn!(
                "source verdict path worker could not start; verdicts will be rechecked"
            );
        }
    }

    // A lost invalidation must never leave a trusted cached answer behind.
    // Mark the empty index dirty for the next save/flush; do no I/O here.
    fn discard_cached_verdicts(&self) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.entries.clear();
        guard.inactive_entries.clear();
        guard.local_index = LocalVerdictIndex::default();
        guard.local_index_dirty = guard.project_dir.is_some();
    }

    fn wait_for_deferred(&self) {
        let mut deferred = self
            .deferred
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while deferred.running {
            deferred = self
                .deferred_done
                .wait(deferred)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    fn write_index_under_io_lock(&self, project_dir: &Path, snapshot: &LocalVerdictIndex) {
        #[cfg(test)]
        {
            let hook = self
                .before_write_hook
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(hook) = hook {
                hook();
            }
            self.save_count.fetch_add(1, Ordering::AcqRel);
            self.save_records
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(SaveRecord {
                    thread_id: std::thread::current().id(),
                });
        }
        let _ = save_project_index(project_dir, snapshot);
    }

    fn persist_dirty_snapshot(&self, expected_project_dir: Option<&Path>) {
        self.wait_for_deferred();
        #[cfg(test)]
        run_before_io_lock_hook();
        loop {
            // Do not hold io_lock while waiting: a deferred mutation may need it.
            self.wait_for_deferred();
            let _io = self
                .io_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let to_save = {
                let mut guard = self
                    .inner
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(expected) = expected_project_dir {
                    if !project_paths_match(guard.project_dir.as_deref(), expected) {
                        return;
                    }
                }
                if !guard.local_index_dirty {
                    return;
                }
                let Some(dir) = guard.project_dir.clone() else {
                    return;
                };
                guard.local_index_dirty = false;
                (dir, guard.local_index.clone())
            };
            self.write_index_under_io_lock(&to_save.0, &to_save.1);
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.last_save_at = Some(Instant::now());
            // The next iteration drains any mutations admitted during the write.
        }
    }

    fn spawn_save_task(self: &Arc<Self>, delay: Duration) {
        let core = self.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                let blocking_core = core.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    blocking_core.run_scheduled_save();
                })
                .await;
            });
        } else {
            std::thread::spawn(move || {
                if !delay.is_zero() {
                    std::thread::sleep(delay);
                }
                core.run_scheduled_save();
            });
        }
    }

    fn run_scheduled_save(self: &Arc<Self>) {
        #[cfg(test)]
        run_before_io_lock_hook();
        let reschedule_delay = {
            let _io = self
                .io_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let decision = {
                let mut guard = self
                    .inner
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard.save_scheduled = false;
                if !guard.local_index_dirty {
                    return;
                }
                let Some(dir) = guard.project_dir.clone() else {
                    return;
                };
                let remaining = guard.last_save_at.map_or(Duration::ZERO, |last| {
                    SAVE_INTERVAL.saturating_sub(last.elapsed())
                });
                if !remaining.is_zero() {
                    guard.save_scheduled = true;
                    Err(remaining)
                } else {
                    guard.local_index_dirty = false;
                    Ok((dir, guard.local_index.clone()))
                }
            };
            match decision {
                Err(remaining) => Some(remaining),
                Ok((dir, snapshot)) => {
                    self.write_index_under_io_lock(&dir, &snapshot);
                    let mut guard = self
                        .inner
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    guard.last_save_at = Some(Instant::now());
                    if guard.local_index_dirty && !guard.save_scheduled {
                        guard.save_scheduled = true;
                        Some(SAVE_INTERVAL)
                    } else {
                        None
                    }
                }
            }
        };
        if let Some(delay) = reschedule_delay {
            self.spawn_save_task(delay);
        }
    }

    fn persist_inactive_entry(
        self: &Arc<Self>,
        project_dir: &Path,
        key: Option<VerdictKey>,
        recorded_hash: &str,
        verdict: MemoryVerdict,
        local: Option<(PathBuf, LocalSourceVerdict)>,
        persist_now: bool,
    ) {
        let schedule = {
            let _io = self
                .io_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // The project may have become active while waiting for the switch.
            if project_paths_match(guard.project_dir.as_deref(), project_dir) {
                if let Some((canonical, local_verdict)) = &local {
                    guard
                        .local_index
                        .record(canonical, recorded_hash, *local_verdict);
                    guard.local_index_dirty = true;
                }
                if let Some(key) = key {
                    guard.entries.insert(key, verdict);
                }
                if persist_now && guard.local_index_dirty && !guard.save_scheduled {
                    guard.save_scheduled = true;
                    true
                } else {
                    false
                }
            } else {
                if let Some(key) = key {
                    guard
                        .inactive_entries
                        .entry(project_dir.to_path_buf())
                        .or_default()
                        .insert(key, verdict);
                }
                // No active table can hold the update. Save stable local hints
                // even when the normal active-project save would be deferred.
                drop(guard);
                if let Some((canonical, local_verdict)) = local {
                    let mut idx = load_project_index(project_dir);
                    idx.record(&canonical, recorded_hash, local_verdict);
                    self.write_index_under_io_lock(project_dir, &idx);
                }
                false
            }
        };
        if schedule {
            self.spawn_save_task(SAVE_INTERVAL);
        }
    }

    fn flush_and_clear_blocking(&self) {
        self.wait_for_deferred();
        let _io = self
            .io_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let to_save = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(cancel) = guard.open_pass_cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            let dirty = if guard.local_index_dirty {
                guard
                    .project_dir
                    .clone()
                    .map(|dir| (dir, guard.local_index.clone()))
            } else {
                None
            };
            guard.generation = guard.generation.saturating_add(1);
            guard.project_dir = None;
            guard.entries.clear();
            guard.local_index = LocalVerdictIndex::default();
            guard.local_index_dirty = false;
            guard.last_save_at = None;
            guard.save_scheduled = false;
            guard.open_pass_running = false;
            dirty
        };
        if let Some((dir, snapshot)) = to_save {
            self.write_index_under_io_lock(&dir, &snapshot);
        }
        self.open_pass_done.notify_waiters();
    }

    fn switch_project_blocking(&self, next_dir: &Path) -> u64 {
        self.wait_for_deferred();
        let canonical = next_dir
            .canonicalize()
            .unwrap_or_else(|_| next_dir.to_path_buf());
        let next_dir = canonical.as_path();
        let _io = self
            .io_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let to_save = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(cancel) = guard.open_pass_cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            let dirty = if guard.local_index_dirty {
                guard
                    .project_dir
                    .clone()
                    .map(|dir| (dir, guard.local_index.clone()))
            } else {
                None
            };
            guard.generation = guard.generation.saturating_add(1);
            guard.project_dir = None;
            guard.entries.clear();
            guard.local_index = LocalVerdictIndex::default();
            guard.local_index_dirty = false;
            guard.last_save_at = None;
            guard.save_scheduled = false;
            guard.open_pass_running = false;
            dirty
        };
        if let Some((dir, snapshot)) = to_save {
            self.write_index_under_io_lock(&dir, &snapshot);
        }
        let loaded = load_project_index(next_dir);
        let generation = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.generation = guard.generation.saturating_add(1);
            guard.project_dir = Some(next_dir.to_path_buf());
            guard.entries = guard.inactive_entries.remove(next_dir).unwrap_or_default();
            guard.local_index = loaded;
            guard.local_index_dirty = false;
            guard.last_save_at = None;
            guard.save_scheduled = false;
            guard.open_pass_running = false;
            guard.generation
        };
        self.open_pass_done.notify_waiters();
        generation
    }
}

impl SourceVerdicts {
    /// A blocking reader waits for earlier deferred alias mutations in order.
    pub(crate) fn wait_for_deferred_blocking(&self) {
        self.core.wait_for_deferred();
    }

    /// Use only from blocking workers. The common store.dir spelling is free;
    /// an alternate spelling costs one project-directory canonicalization.
    pub(crate) fn project_dir_for_blocking(&self, project_dir: &Path) -> PathBuf {
        {
            let guard = self
                .core
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if project_paths_match(guard.project_dir.as_deref(), project_dir) {
                return guard
                    .project_dir
                    .clone()
                    .unwrap_or_else(|| project_dir.to_path_buf());
            }
        }
        project_dir
            .canonicalize()
            .unwrap_or_else(|_| project_dir.to_path_buf())
    }

    /// Total full-content hash checks executed through this `AppState`.
    #[cfg(test)]
    pub(crate) fn hash_reads(&self) -> u64 {
        self.core.hash_reads.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn save_count(&self) -> u64 {
        self.core.save_count.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn save_records(&self) -> Vec<SaveRecord> {
        self.core
            .save_records
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    #[cfg(test)]
    pub(crate) fn install_before_write_hook(&self, hook: SaveHook) {
        *self
            .core
            .before_write_hook
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(hook);
    }

    #[cfg(test)]
    pub(crate) fn install_inactive_record_hook(&self, hook: SaveHook) {
        *self.core.inactive_record_hook.lock().unwrap() = Some(hook);
    }

    #[cfg(test)]
    pub(crate) fn install_inactive_forget_hook(&self, hook: SaveHook) {
        *self.core.inactive_forget_hook.lock().unwrap() = Some(hook);
    }

    #[cfg(all(test, unix))]
    pub(crate) fn fail_next_path_worker_for_test(&self) {
        self.core.fail_path_worker.store(true, Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) fn force_recent_save_for_test(&self) {
        let mut guard = self
            .core
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.last_save_at = Some(Instant::now());
    }

    #[cfg(test)]
    pub(crate) fn install_open_pass_gate(
        &self,
        target_asset: String,
    ) -> (Arc<tokio::sync::Notify>, Arc<(Mutex<bool>, Condvar)>) {
        let reached = Arc::new(tokio::sync::Notify::new());
        let resume = Arc::new((Mutex::new(false), Condvar::new()));
        *self
            .core
            .open_pass_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(OpenPassTestGate {
            target_asset,
            reached: reached.clone(),
            resume: resume.clone(),
        });
        (reached, resume)
    }

    #[cfg(test)]
    pub(crate) fn notify_open_pass_before_tier2(&self, asset_id: &str) {
        let gate = {
            let mut guard = self
                .core
                .open_pass_gate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.as_ref().is_some_and(|g| g.target_asset == asset_id) {
                guard.take()
            } else {
                None
            }
        };
        if let Some(gate) = gate {
            gate.reached.notify_one();
            let (lock, condvar) = &*gate.resume;
            let mut go = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while !*go {
                go = condvar
                    .wait(go)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        }
    }

    pub(crate) fn record_hash_read(&self) {
        self.core.hash_reads.fetch_add(1, Ordering::AcqRel);
    }

    /// Import and relink collect their verdict metadata on a blocking worker.
    pub(crate) async fn capture_regular_file_stat_async(&self, path: &Path) -> Option<FileStat> {
        let owner = SourceVerdicts {
            core: self.core.clone(),
        };
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || owner.capture_regular_file_stat(&path))
            .await
            .ok()
            .flatten()
    }

    /// Capture regular-file stat, applying any test-only `ctime` seam override.
    pub(crate) fn capture_regular_file_stat(&self, path: &Path) -> Option<FileStat> {
        let stat = cut_media::source_verdict::capture_regular_file_stat(path)?;
        #[cfg(test)]
        let stat = self.apply_test_ctime_override(path, stat);
        Some(stat)
    }

    #[cfg(test)]
    fn apply_test_ctime_override(&self, path: &Path, mut stat: FileStat) -> FileStat {
        let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let guard = self
            .core
            .test_ctime_overrides
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(ov) = guard.get(&key) {
            if stat.ctime_nanos.is_some()
                && (ov.expected_real_ctime.is_none() || stat.ctime_nanos == ov.expected_real_ctime)
            {
                stat.ctime_nanos = Some(ov.override_ctime);
            }
        }
        stat
    }

    #[cfg(test)]
    pub(crate) fn set_test_ctime_override(
        &self,
        path: &Path,
        expected_real_ctime: Option<i128>,
        override_ctime: i128,
    ) {
        let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        self.core
            .test_ctime_overrides
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                key,
                TestCtimeOverride {
                    expected_real_ctime,
                    override_ctime,
                },
            );
    }

    #[cfg(test)]
    pub(crate) fn age_test_ctime_to(&self, path: &Path, override_ctime: i128) {
        let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let expected_real_ctime = cut_media::source_verdict::capture_regular_file_stat(&key)
            .and_then(|stat| stat.ctime_nanos);
        self.set_test_ctime_override(&key, expected_real_ctime, override_ctime);
    }

    /// Acquire exclusive Tier-2 hashing ownership for `(canonical_path, recorded_hash)`.
    /// Concurrent callers wait until the active check finishes so each unique
    /// file is hashed at most once.
    pub(crate) fn acquire_inflight(
        &self,
        canonical: &Path,
        recorded_hash: &str,
    ) -> InflightGuard<'_> {
        let key = (canonical.to_path_buf(), recorded_hash.to_owned());
        loop {
            let existing = {
                let mut inflight = self
                    .core
                    .inflight
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(signal) = inflight.get(&key) {
                    Some(signal.clone())
                } else {
                    let signal = Arc::new((Mutex::new(false), Condvar::new()));
                    inflight.insert(key.clone(), signal.clone());
                    return InflightGuard {
                        owner: self,
                        key,
                        signal,
                    };
                }
            };
            if let Some(signal) = existing {
                let (lock, condvar) = &*signal;
                let mut done = lock
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                while !*done {
                    done = condvar
                        .wait(done)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
            }
        }
    }

    /// Flush any pending index writes to disk, clear all in-memory verdicts,
    /// and cancel any open-time pass (`project.close`), running I/O off the runtime thread.
    pub(crate) async fn flush_and_clear_async(&self) {
        let core = self.core.clone();
        let _ = tokio::task::spawn_blocking(move || core.flush_and_clear_blocking()).await;
    }

    /// Flush any pending index writes on normal engine shutdown, off the runtime thread.
    pub(crate) async fn flush_async(&self) {
        {
            let mut guard = self
                .core
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(cancel) = guard.open_pass_cancel.take() {
                cancel.store(true, Ordering::Release);
            }
        }
        let core = self.core.clone();
        let _ = tokio::task::spawn_blocking(move || core.persist_dirty_snapshot(None)).await;
    }

    /// Flush any pending index for the outgoing project and load the incoming project's
    /// local index off the async runtime thread.
    pub(crate) async fn switch_project_async(&self, project_dir: &Path) -> u64 {
        let core = self.core.clone();
        let next_dir = project_dir.to_path_buf();
        tokio::task::spawn_blocking(move || core.switch_project_blocking(&next_dir))
            .await
            .unwrap_or(0)
    }

    pub(crate) fn mark_open_pass_started(
        &self,
        project_dir: &Path,
        generation: u64,
    ) -> Option<Arc<AtomicBool>> {
        let mut guard = self
            .core
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !project_paths_match(guard.project_dir.as_deref(), project_dir)
            || guard.generation != generation
        {
            return None;
        }
        if let Some(prev) = guard.open_pass_cancel.take() {
            prev.store(true, Ordering::Release);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        guard.open_pass_cancel = Some(cancel.clone());
        guard.open_pass_running = true;
        Some(cancel)
    }

    pub(crate) fn mark_open_pass_finished(&self, project_dir: &Path, generation: u64) {
        let finished = {
            let mut guard = self
                .core
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if project_paths_match(guard.project_dir.as_deref(), project_dir)
                && guard.generation == generation
            {
                guard.open_pass_running = false;
                guard.open_pass_cancel = None;
                true
            } else {
                false
            }
        };
        if finished {
            self.core.open_pass_done.notify_waiters();
        }
    }

    pub(crate) fn open_pass_running(&self) -> bool {
        self.core
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .open_pass_running
    }

    /// Keep a project-open refresh pending until its own source pass settles.
    /// A switch releases the old waiter without observing the new project's pass.
    pub(crate) async fn wait_for_pinned_open_pass(&self, project_dir: &Path, generation: u64) {
        loop {
            let notified = self.core.open_pass_done.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let pending = {
                let guard = self
                    .core
                    .inner
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard.generation == generation
                    && project_paths_match(guard.project_dir.as_deref(), project_dir)
                    && guard.open_pass_running
            };
            if !pending {
                return;
            }
            notified.await;
        }
    }

    #[cfg(test)]
    pub(crate) async fn wait_for_open_pass(&self) {
        loop {
            let notified = self.core.open_pass_done.notified();
            {
                let guard = self
                    .core
                    .inner
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !guard.open_pass_running {
                    return;
                }
            }
            notified.await;
        }
    }

    pub(crate) fn get_entry(&self, project_dir: &Path, key: &VerdictKey) -> Option<MemoryVerdict> {
        let guard = self
            .core
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !project_paths_match(guard.project_dir.as_deref(), project_dir) {
            return None;
        }
        guard.entries.get(key).cloned()
    }

    #[cfg(test)]
    pub(crate) fn entry_count(&self) -> usize {
        self.core
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entries
            .len()
    }

    #[cfg(test)]
    pub(crate) fn get_by_asset_id(&self, asset_id: &str) -> Option<(VerdictKey, MemoryVerdict)> {
        let guard = self
            .core
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .entries
            .iter()
            .find(|(k, _)| k.asset_id == asset_id)
            .map(|(k, v)| (k.clone(), v.clone()))
    }

    pub(crate) fn lookup_local(
        &self,
        project_dir: &Path,
        canonical_path: &Path,
        recorded_hash: &str,
    ) -> Option<LocalSourceVerdict> {
        {
            let guard = self
                .core
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if project_paths_match(guard.project_dir.as_deref(), project_dir) {
                return guard.local_index.get(canonical_path, recorded_hash);
            }
        }
        let resolved = self.project_dir_for_blocking(project_dir);
        let project_dir = resolved.as_path();
        let _io = self
            .core
            .io_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        {
            let guard = self
                .core
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if project_paths_match(guard.project_dir.as_deref(), project_dir) {
                return guard.local_index.get(canonical_path, recorded_hash);
            }
        }
        load_project_index(project_dir).get(canonical_path, recorded_hash)
    }

    pub(crate) fn record_entry(
        &self,
        project_dir: &Path,
        key: Option<VerdictKey>,
        recorded_hash: &str,
        verdict: MemoryVerdict,
        local: Option<(PathBuf, LocalSourceVerdict)>,
        persist_now: bool,
    ) {
        self.record_entry_impl(
            project_dir,
            key,
            recorded_hash,
            verdict,
            local,
            persist_now,
            false,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn record_entry_impl(
        &self,
        project_dir: &Path,
        key: Option<VerdictKey>,
        recorded_hash: &str,
        verdict: MemoryVerdict,
        local: Option<(PathBuf, LocalSourceVerdict)>,
        persist_now: bool,
        resolved: bool,
    ) {
        let deferred = if resolved {
            None
        } else {
            Some(
                self.core
                    .deferred
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            )
        };
        let schedule_delay = {
            let mut guard = self
                .core
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(deferred) = deferred {
                if deferred.running
                    || !project_paths_match(guard.project_dir.as_deref(), project_dir)
                {
                    drop(guard);
                    let dir = project_dir.to_path_buf();
                    let hash = recorded_hash.to_owned();
                    self.core.enqueue_locked(
                        deferred,
                        Box::new(move |owner| {
                            let dir = owner.project_dir_for_blocking(&dir);
                            owner.record_entry_impl(
                                &dir,
                                key,
                                &hash,
                                verdict,
                                local,
                                persist_now,
                                true,
                            );
                        }),
                    );
                    return;
                }
                drop(deferred);
            }
            if project_paths_match(guard.project_dir.as_deref(), project_dir) {
                if let Some((canonical, local_verdict)) = &local {
                    guard
                        .local_index
                        .record(canonical, recorded_hash, *local_verdict);
                    guard.local_index_dirty = true;
                }
                if let Some(key) = key {
                    guard.entries.insert(key, verdict);
                }
                if persist_now && guard.local_index_dirty && !guard.save_scheduled {
                    guard.save_scheduled = true;
                    let delay = guard.last_save_at.map_or(Duration::ZERO, |last| {
                        SAVE_INTERVAL.saturating_sub(last.elapsed())
                    });
                    Some(delay)
                } else {
                    None
                }
            } else {
                drop(guard);
                #[cfg(test)]
                {
                    let hook = self.core.inactive_record_hook.lock().unwrap().take();
                    if let Some(hook) = hook {
                        hook();
                    }
                }
                self.core.persist_inactive_entry(
                    project_dir,
                    key,
                    recorded_hash,
                    verdict,
                    local,
                    persist_now,
                );
                return;
            }
        };
        if let Some(delay) = schedule_delay {
            self.core.spawn_save_task(delay);
        }
    }

    pub(crate) fn flush_local_index(&self, project_dir: &Path) {
        let project_dir = self.project_dir_for_blocking(project_dir);
        self.core.persist_dirty_snapshot(Some(&project_dir));
    }

    pub(crate) fn remember_unchanged(
        &self,
        project_dir: &Path,
        asset_id: &str,
        recorded_path: &str,
        canonical_path: &Path,
        recorded_hash: &str,
        stat: FileStat,
    ) {
        let key = VerdictKey {
            asset_id: asset_id.to_owned(),
            recorded_path: recorded_path.to_owned(),
            recorded_hash: recorded_hash.to_owned(),
        };
        let memory = MemoryVerdict {
            kind: VerdictKind::Unchanged,
            stat: Some(stat),
            canonical_path: Some(canonical_path.to_path_buf()),
        };
        let local = LocalSourceVerdict {
            stat,
            verdict: LocalVerdictKind::Unchanged,
        };
        self.record_entry(
            project_dir,
            Some(key),
            recorded_hash,
            memory,
            Some((canonical_path.to_path_buf(), local)),
            true,
        );
    }

    pub(crate) fn forget_asset_ids(&self, project_dir: &Path, asset_ids: &[&str]) {
        self.forget_asset_ids_impl(project_dir, asset_ids, false);
    }

    fn forget_asset_ids_impl(&self, project_dir: &Path, asset_ids: &[&str], resolved: bool) {
        let deferred = if resolved {
            None
        } else {
            Some(
                self.core
                    .deferred
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            )
        };
        let schedule_delay = {
            let mut guard = self
                .core
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(deferred) = deferred {
                if deferred.running
                    || !project_paths_match(guard.project_dir.as_deref(), project_dir)
                {
                    drop(guard);
                    let dir = project_dir.to_path_buf();
                    let ids: Vec<String> = asset_ids.iter().map(|id| (*id).to_owned()).collect();
                    self.core.enqueue_locked(
                        deferred,
                        Box::new(move |owner| {
                            let dir = owner.project_dir_for_blocking(&dir);
                            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
                            owner.forget_asset_ids_impl(&dir, &ids, true);
                        }),
                    );
                    return;
                }
                drop(deferred);
            }
            if !project_paths_match(guard.project_dir.as_deref(), project_dir) {
                drop(guard);
                #[cfg(test)]
                {
                    let hook = self.core.inactive_forget_hook.lock().unwrap().take();
                    if let Some(hook) = hook {
                        hook();
                    }
                }
                // Deferred work runs on a blocking worker. Recheck after any
                // switch/close holding the I/O lock has completed.
                let _io = self
                    .core
                    .io_lock
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let active = {
                    let guard = self
                        .core
                        .inner
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    project_paths_match(guard.project_dir.as_deref(), project_dir)
                };
                if active {
                    self.forget_asset_ids_impl(project_dir, asset_ids, true);
                } else {
                    // Asset IDs are not in the persisted index: conservatively
                    // invalidate the entire inactive project's hints.
                    {
                        let mut guard = self
                            .core
                            .inner
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        if let Some(entries) = guard.inactive_entries.get_mut(project_dir) {
                            entries.retain(|key, _| !asset_ids.contains(&key.asset_id.as_str()));
                        }
                    }
                    self.core
                        .write_index_under_io_lock(project_dir, &LocalVerdictIndex::default());
                }
                return;
            }
            let mut removed_locals = Vec::new();
            let mut known_assets = Vec::new();
            guard.entries.retain(|key, val| {
                if asset_ids.contains(&key.asset_id.as_str()) {
                    if let Some(canonical) = &val.canonical_path {
                        known_assets.push(key.asset_id.clone());
                        removed_locals.push((canonical.clone(), key.recorded_hash.clone()));
                    }
                    false
                } else {
                    true
                }
            });
            for (canonical, hash) in removed_locals {
                if guard.local_index.remove(&canonical, &hash) {
                    guard.local_index_dirty = true;
                }
            }
            // The index is keyed by path/hash, not asset ID. If no remembered
            // path exists for an ID, conservatively invalidate the whole index.
            if asset_ids
                .iter()
                .any(|id| !known_assets.iter().any(|known| known.as_str() == *id))
                && !guard.local_index.is_empty()
            {
                guard.local_index = LocalVerdictIndex::default();
                guard.local_index_dirty = true;
            }
            if guard.local_index_dirty && !guard.save_scheduled {
                guard.save_scheduled = true;
                let delay = guard.last_save_at.map_or(Duration::ZERO, |last| {
                    SAVE_INTERVAL.saturating_sub(last.elapsed())
                });
                Some(delay)
            } else {
                None
            }
        };
        if let Some(delay) = schedule_delay {
            self.core.spawn_save_task(delay);
        }
    }
}
