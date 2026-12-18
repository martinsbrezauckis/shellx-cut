//! state.rs — cutd shared application state (server contract).
//!
//! Role: the one Arc<AppState> handed to every surface (REST handlers, WS,
//! MCP loop, CLI verb). Owns the open project, the job manager, the event
//! bus, the verb registry, and the UI-client channel.
//! Dependencies: cut-core, registry/jobs/events. Primary callers: main.rs
//! (construction), http.rs, dispatch.rs, mcp.rs.

use crate::doctor::{cache::DoctorCache, DoctorReport};
use crate::events::EventBus;
use crate::framecache::FrameCache;
use crate::jobs::JobManager;
use crate::registry::VerbRegistry;
use crate::startup_tasks::UiMountReadiness;
use crate::ui_bridge::UiBridge;
use cut_core::ProjectStore;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use tokio::sync::watch;
use tokio::sync::{Mutex, RwLock, Semaphore};

/// How many recent scrub frames the in-memory LRU holds. 64 JPEGs
/// at ≈10–200 KB each is a few MB — cheap insurance against re-encoding a frame
/// the human just scrubbed past or the agent just looked at.
const FRAME_CACHE_CAP: usize = 64;
/// JPEG bytes retained across the frame LRU. A count-only cap is not enough
/// once callers may request 4K previews.
const FRAME_CACHE_BYTE_CAP: usize = 32 * 1024 * 1024;
/// Uncached frames each own an ffmpeg process and decoded image buffers. Keep
/// interactive scrubbing responsive without admitting an unbounded queue.
const FRAME_RENDER_CONCURRENCY: usize = 2;
pub(crate) const SOURCE_STREAM_CONCURRENCY: usize = 16;

/// Shared server state. Clone = cheap (Arc fields).
#[derive(Clone)]
pub struct AppState {
    /// Independent, process-local editor and per-turn Chat sessions.
    pub(crate) connections: crate::connection::ConnectionSessions,
    /// The open project, if any. RwLock: verbs mutate, readers snapshot.
    pub project: Arc<RwLock<Option<ProjectStore>>>,
    /// Serializes create/open/close/delete ownership changes and project-bound
    /// provider-import admission. A project switch temporarily removes the
    /// current store while its background jobs drain; only one ownership change
    /// may run, and a fetch cannot resolve for one project then record in another.
    pub project_transition: Arc<Mutex<()>>,
    /// Serializes caller-controlled idempotency preflight through durable
    /// response-receipt publication. Legacy calls keep their existing locks.
    pub request_gate: Arc<Mutex<()>>,
    /// The latest server-issued Caption Find & Replace preview. It is volatile
    /// on purpose: an apply may only materialize the exact preview issued by
    /// this running engine, so a restart, a newer preview, or a stale revision
    /// cannot turn a caller-supplied list of caption ids into an edit.
    pub caption_bulk_preview: Arc<Mutex<Option<serde_json::Value>>>,
    /// Private ownership for one native Timeline voiceover session. Its public
    /// coordinator can expose only capability-gated lifecycle projections.
    pub voiceover_timeline: Arc<Mutex<crate::voiceover_timeline_owner::VoiceoverTimelineOwner>>,
    /// At most one server-to-Preview voiceover progression can await an
    /// acknowledgement. Stop/Cancel remain independent so a stalled Preview
    /// relay never prevents a person from terminating the native take.
    pub voiceover_tick_gate: Arc<Mutex<()>>,
    /// The recorder-owned append-only Studio journal. Marker hotkeys and Studio
    /// style changes can overlap, so this owner assigns their durable logical
    /// timestamps in one server acceptance order.
    pub studio_journal: Arc<Mutex<crate::screen_record_studio_journal::StudioJournalOwner>>,
    /// Cooperating cache producers take a shared lease while publishing a
    /// proxy/filmstrip and its ownership ledger record. Purge and committed
    /// proxy/filmstrip retirement take the exclusive lease; they wait rather
    /// than racing an active writer or another ledger mutation.
    pub cache_lifecycle_lease: Arc<RwLock<()>>,
    /// Orders first-import auto-placement by the order imports were requested.
    pub(crate) placement_turns: crate::dispatch::PlacementTurns,
    /// The one opaque, server-issued cleanup plan that may be confirmed. A
    /// plan is consumed before its background job starts, preventing replay.
    pub cache_purge_plan: Arc<Mutex<Option<crate::cache_lifecycle::CachePurgePlan>>>,
    pub cache_purge_plan_seq: Arc<AtomicU64>,
    /// The one bounded cache-rebuild worker admitted for the open project in
    /// this server run. Its durable per-output reservations live in the cache
    /// ownership ledger, so a restart deliberately clears only this volatile
    /// duplicate/mutation gate and lets a later request resume safely.
    pub cache_rebuild_active: Arc<Mutex<Option<crate::cache_lifecycle::CacheRebuildActive>>>,
    /// The proxies of the open project held back until the background check
    /// gives them back (dispatch/media/proxy_trust.rs), so `project.state` can
    /// say "being checked" instead of "no proxy" meanwhile.
    pub(crate) proxy_check: Arc<std::sync::Mutex<Option<PendingProxyCheck>>>,
    /// Background jobs (transcribe/perception/render).
    pub jobs: JobManager,
    /// WS event fan-out.
    pub events: EventBus,
    /// Active running `agent.chat` turns (keyed by project dir + conversation id).
    pub(crate) chat_active: Arc<std::sync::Mutex<crate::chat::conversations::ActiveChatState>>,
    /// Serializes reads/writes of `<project>.cutproj/chat/*.json` across requests.
    pub(crate) chat_io_lock: Arc<tokio::sync::Mutex<()>>,
    /// Parsed schema/verbs.json — the verb contract.
    pub registry: Arc<VerbRegistry>,
    /// Last known UI-client state JSON (panels/playhead/selection), pushed by
    /// the UI over WS; None when no UI has ever connected this run.
    /// Server→UI command channel + screenshot request correlation.
    pub ui_bridge: UiBridge,
    /// Screenshots without a project remain readable until this app state
    /// closes; the private temporary directory is then removed.
    screenshot_dir: Arc<std::sync::Mutex<Option<tempfile::TempDir>>>,
    /// First mounted real Cut app root for this server run. The startup doctor
    /// waits on this one-shot handoff instead of guessing that a bound listener
    /// means a desktop UI has painted.
    pub ui_mount_readiness: UiMountReadiness,
    /// Cached environment doctor report (the `system.doctor` source of
    /// truth). None until the first scan (startup, or the first verb call).
    /// `system.doctor{refresh:true}` and a completed `system.fetch_tool`
    /// recompute it and publish `doctor_updated` on a capability change.
    /// Retained here only for startup tests; DoctorCache owns runtime reads.
    #[cfg(test)]
    pub doctor: Arc<RwLock<Option<DoctorReport>>>,
    /// Scan serialization and invalidation shared with background jobs.
    pub(crate) doctor_cache: DoctorCache,
    /// The server's bind address, stamped onto every doctor report so an agent
    /// reading the card knows which cutd it is talking to. None for non-serve
    /// surfaces (CLI/MCP-standalone) — the report then omits `addr`.
    pub addr: Arc<RwLock<Option<String>>>,
    /// Set before a serve process exits on a cooperative shutdown signal. Direct
    /// foreground media operations use this to stop and reap their owned ffmpeg
    /// tree before the server releases them to the OS.
    server_shutdown_requested: Arc<AtomicBool>,
    /// Bounded LRU of recently served scrub frames. Keyed on the
    /// timeline revision, so any edit invalidates the whole timeline's frames
    /// by key change — never serves a stale frame. Derived state.
    pub frame_cache: Arc<FrameCache>,
    /// Admission slots for uncached frame rendering. Cache hits do not consume
    /// a slot, while excess misses fail promptly instead of queuing ffmpeg work.
    pub frame_render_limiter: Arc<Semaphore>,
    pub(crate) pending_frame_reads: Arc<PendingFrameReads>,
    /// Changes whenever the current project is removed for a transition.
    pub(crate) frame_project_generation: Arc<AtomicU64>,
    #[cfg(test)]
    pub(crate) frame_timeout_override: Option<std::time::Duration>,
    #[cfg(test)]
    pub(crate) frame_before_decode: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Volatile picture verdicts and a non-queuing gate for one check pass.
    pub(crate) picture_checks: Arc<crate::picture_checks::PictureChecks>,
    /// Bounded cache of source-media verification verdicts keyed by canonical path,
    /// byte length, and modified timestamp so `/api/source` playback stays fast.
    pub(crate) source_media_cache: Arc<SourceMediaCache>,
    /// Direct and scoped source responses share these non-queuing slots.
    pub(crate) source_stream_limiter: Arc<Semaphore>,
    /// Remembered per-source verification verdicts for the open project.
    pub(crate) source_verdicts: Arc<crate::dispatch::SourceVerdicts>,
}

const SOURCE_MEDIA_CACHE_CAP: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct SourceMediaKey {
    pub path: std::path::PathBuf,
    pub len: u64,
    pub modified: std::time::SystemTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SourceMediaVerdict {
    Media {
        kind: String,
        limited_matrix: Option<u8>,
    },
    Refused,
}

#[derive(Debug, Default)]
pub(crate) struct SourceMediaCache(
    std::sync::Mutex<std::collections::HashMap<SourceMediaKey, SourceMediaVerdict>>,
);

impl SourceMediaCache {
    pub(crate) fn get(&self, key: &SourceMediaKey) -> Option<SourceMediaVerdict> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(key)
            .cloned()
    }

    pub(crate) fn insert(&self, key: SourceMediaKey, verdict: SourceMediaVerdict) {
        let mut guard = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.len() >= SOURCE_MEDIA_CACHE_CAP {
            guard.clear();
        }
        guard.insert(key, verdict);
    }
}

/// Proxies held back from an opened project while this engine checks that it
/// made them: the project folder, the check's job and the assets waiting.
#[derive(Debug, Clone)]
pub(crate) struct PendingProxyCheck {
    pub dir: std::path::PathBuf,
    pub job_id: String,
    pub assets: Vec<String>,
}

impl AppState {
    /// Fresh state with no project open.
    pub fn new() -> Self {
        align_sidecar_ffmpeg_env();
        let events = EventBus::new();
        let doctor = Arc::new(RwLock::new(None));
        let addr = Arc::new(RwLock::new(None));
        let doctor_cache = DoctorCache::new(doctor.clone(), addr.clone(), events.clone());
        Self {
            connections: Default::default(),
            project: Arc::new(RwLock::new(None)),
            project_transition: Arc::new(Mutex::new(())),
            request_gate: Arc::new(Mutex::new(())),
            caption_bulk_preview: Arc::new(Mutex::new(None)),
            voiceover_timeline: Arc::new(Mutex::new(
                crate::voiceover_timeline_owner::VoiceoverTimelineOwner::default(),
            )),
            voiceover_tick_gate: Arc::new(Mutex::new(())),
            studio_journal: Arc::new(Mutex::new(
                crate::screen_record_studio_journal::StudioJournalOwner::default(),
            )),
            cache_lifecycle_lease: Arc::new(RwLock::new(())),
            placement_turns: Default::default(),
            cache_purge_plan: Arc::new(Mutex::new(None)),
            cache_purge_plan_seq: Arc::new(AtomicU64::new(0)),
            cache_rebuild_active: Arc::new(Mutex::new(None)),
            proxy_check: Arc::new(std::sync::Mutex::new(None)),
            jobs: JobManager::new(events.clone()).with_doctor(doctor_cache.clone()),
            events: events.clone(),
            chat_active: Arc::new(std::sync::Mutex::new(
                crate::chat::conversations::ActiveChatState::default(),
            )),
            chat_io_lock: Arc::new(tokio::sync::Mutex::new(())),
            registry: VerbRegistry::shared(),
            ui_bridge: UiBridge::default(),
            screenshot_dir: Arc::new(std::sync::Mutex::new(None)),
            ui_mount_readiness: UiMountReadiness::default(),
            #[cfg(test)]
            doctor,
            doctor_cache,
            addr,
            server_shutdown_requested: Arc::new(AtomicBool::new(false)),
            frame_cache: Arc::new(FrameCache::new(FRAME_CACHE_CAP, FRAME_CACHE_BYTE_CAP)),
            frame_render_limiter: Arc::new(Semaphore::new(FRAME_RENDER_CONCURRENCY)),
            pending_frame_reads: Arc::default(),
            frame_project_generation: Arc::new(AtomicU64::new(0)),
            #[cfg(test)]
            frame_timeout_override: None,
            #[cfg(test)]
            frame_before_decode: None,
            picture_checks: Arc::new(crate::picture_checks::PictureChecks::default()),
            source_media_cache: Arc::new(SourceMediaCache::default()),
            source_stream_limiter: Arc::new(Semaphore::new(SOURCE_STREAM_CONCURRENCY)),
            source_verdicts: Arc::new(crate::dispatch::SourceVerdicts::default()),
        }
    }

    /// Record the server bind address (called by `cutd serve` at startup) so
    /// doctor reports can name the endpoint.
    pub async fn set_addr(&self, addr: impl Into<String>) {
        *self.addr.write().await = Some(addr.into());
    }

    /// Request cooperative shutdown for direct foreground media work, then let
    /// the server's graceful-shutdown future finish after each owned child tree
    /// has been reaped.
    pub fn request_server_shutdown(&self) {
        self.server_shutdown_requested
            .store(true, Ordering::Release);
    }

    /// Clone the shared shutdown probe for a blocking foreground operation.
    pub fn server_shutdown_probe(&self) -> Arc<AtomicBool> {
        self.server_shutdown_requested.clone()
    }

    pub(crate) fn cancel_project_frames(&self) {
        let next = self.frame_project_generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.connections.invalidate_project(next);
    }

    pub(crate) fn frame_generation(&self) -> u64 {
        self.frame_project_generation.load(Ordering::Acquire)
    }

    pub(crate) fn screenshot_temp_dir(&self) -> std::io::Result<std::path::PathBuf> {
        let mut slot = self
            .screenshot_dir
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.is_none() {
            let mut builder = tempfile::Builder::new();
            builder.prefix("shellx-cut-shots-");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                builder.permissions(std::fs::Permissions::from_mode(0o700));
            }
            *slot = Some(builder.tempdir()?);
        }
        Ok(slot
            .as_ref()
            .expect("screenshot directory set")
            .path()
            .to_path_buf())
    }

    /// Read the doctor cache, joining a scan after any missing-tool refusal.
    pub async fn doctor_cached(&self) -> DoctorReport {
        self.doctor_cache.cached().await
    }

    /// Re-scan and publish doctor_updated when capabilities changed.
    pub async fn doctor_rescan(&self) -> DoctorReport {
        self.doctor_cache.rescan().await
    }
}

/// Keep `SHELLX_CUT_FFMPEG_DIR` pointed at the resolved ffmpeg so the python
/// perception sidecar finds the same ffmpeg/ffprobe binaries the engine uses.
///
/// This must run before the first import/enrich job, not only after the async
/// startup doctor scan. A cold desktop app can launch media work while that scan
/// is still running, and macOS GUI apps often have a stripped PATH even though
/// the engine resolver can find Homebrew or the user's selected ffmpeg.
pub(crate) fn align_sidecar_ffmpeg_env() {
    // The variable is also a resolution rung, so a folder exported for an
    // earlier choice would keep winning after "Use automatic". Start each
    // alignment from the value the process was launched with (the desktop
    // shell's hand-off, or none), then export the folder resolved now.
    static LAUNCH_VALUE: std::sync::OnceLock<Option<std::ffi::OsString>> =
        std::sync::OnceLock::new();
    let key = cut_media::toolpath::ENV_FFMPEG_DIR;
    match LAUNCH_VALUE.get_or_init(|| std::env::var_os(key)) {
        Some(value) => std::env::set_var(key, value),
        None => std::env::remove_var(key),
    }
    // Startup must select a usable ffmpeg for the sidecar without synchronously
    // probing every hardware encoder before `cutd` can bind its listener.
    // Render-time `ffmpeg()` retains automatic hardware selection.
    if let Some(dir) = cut_media::toolpath::resolved_startup_ffmpeg_dir() {
        std::env::set_var(key, dir);
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod screenshot_temp_tests {
    #[test]
    fn temporary_screenshots_have_a_private_lifetime_bound_folder() {
        let state = super::AppState::new();
        let dir = state.screenshot_temp_dir().unwrap();
        assert_eq!(dir, state.screenshot_temp_dir().unwrap());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        std::fs::write(dir.join("shot.png"), b"test").unwrap();
        drop(state);
        assert!(!dir.exists());
    }
}

/// A generation owns its registration until placement is finished. A
/// canceled generation can leave its slot in the project for retry without
/// keeping a registration alive. Keys are the exact project-local paths
/// passed to media.import, never inferred from names supplied by a project.
#[derive(Default)]
pub(crate) struct PendingFrameReads {
    files: std::sync::Mutex<std::collections::HashMap<PathBuf, Weak<watch::Sender<()>>>>,
}

pub(crate) type PendingReaders = Arc<watch::Sender<()>>;
type ReadPins = Vec<watch::Receiver<()>>;

tokio::task_local! {
    static FRAME_READS: std::cell::RefCell<ReadPins>;
}

impl PendingFrameReads {
    pub(crate) fn track(&self, path: PathBuf) -> PendingReaders {
        let readers = Arc::new(watch::channel(()).0);
        let mut files = self
            .files
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        files.retain(|_, entry| entry.strong_count() > 0);
        files.insert(path, Arc::downgrade(&readers));
        readers
    }

    pub(crate) async fn during_frame<F: std::future::Future>(frame: F) -> F::Output {
        FRAME_READS.scope(Default::default(), frame).await
    }

    /// Register before releasing the project read guard, so media.remove
    /// cannot commit between snapshot and subscription. Refresh the cheap
    /// cache probe's pins when taking the actual render snapshot.
    pub(crate) fn pin_snapshot(&self, store: &ProjectStore) {
        let _ = FRAME_READS.try_with(|current| {
            let mut pins = current.borrow_mut();
            pins.clear();
            let mut files = self
                .files
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            files.retain(|path, entry| {
                let Some(readers) = entry.upgrade() else {
                    return false;
                };
                if store
                    .project
                    .assets
                    .values()
                    .any(|a| Path::new(&a.path) == path)
                {
                    pins.push(readers.subscribe());
                }
                true
            });
        });
    }

    /// A disconnected client requests cancellation, but a blocking worker
    /// may still be reading until its native process has been reaped.
    pub(crate) fn worker_pins() -> Option<ReadPins> {
        FRAME_READS.try_with(|pins| pins.borrow().clone()).ok()
    }

    pub(crate) fn retire(&self, path: &Path) -> Option<PendingReaders> {
        self.files
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(path)
            .and_then(|entry| entry.upgrade())
    }
}
