use super::*;
#[cfg(unix)]
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(unix)]
use std::sync::OnceLock;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

struct ReleaseOnDrop(Arc<(Mutex<bool>, Condvar)>);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        let (lock, cv) = &*self.0;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
}

async fn setup_pending_verdict_state(root: &std::path::Path) -> AppState {
    let project_dir = root.join("hang.cutproj");
    let media = root.join("clip.mp4");
    std::fs::write(&media, b"hang-bytes").unwrap();
    let canonical = media.canonicalize().unwrap();
    let hash = cut_core::hash_file(&canonical).unwrap();

    let state = AppState::new();
    let created = crate::dispatch::dispatch(
        &state,
        "project.create",
        serde_json::json!({"name": "hang", "dir": project_dir}),
        cut_core::Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    state.source_verdicts.force_recent_save_for_test();
    let stat = cut_media::source_verdict::capture_regular_file_stat(&canonical).unwrap();
    state.source_verdicts.remember_unchanged(
        &project_dir,
        "a1",
        &canonical.display().to_string(),
        &canonical,
        &hash,
        stat,
    );
    state
}

fn install_hanging_save(state: &AppState) -> (Arc<AtomicBool>, Arc<AtomicBool>, ReleaseOnDrop) {
    let started = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let release_guard = ReleaseOnDrop(gate.clone());
    let started_hook = started.clone();
    let finished_hook = finished.clone();
    let gate_hook = gate.clone();
    state
        .source_verdicts
        .install_before_write_hook(Box::new(move || {
            started_hook.store(true, Ordering::Release);
            let (lock, cv) = &*gate_hook;
            let mut go = lock.lock().unwrap();
            while !*go {
                go = cv.wait(go).unwrap();
            }
            finished_hook.store(true, Ordering::Release);
        }));
    (started, finished, release_guard)
}

#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
async fn sigterm_shutdown_times_out_hanging_verdict_flush_and_logs() {
    use tracing::instrument::WithSubscriber;

    static INTEREST_ANCHORS: OnceLock<[tracing::Dispatch; 2]> = OnceLock::new();
    INTEREST_ANCHORS.get_or_init(|| {
        [
            tracing::Dispatch::new(tracing_subscriber::registry()),
            tracing::Dispatch::new(tracing_subscriber::registry()),
        ]
    });

    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let root = tempfile::tempdir().unwrap();
    let state = setup_pending_verdict_state(root.path()).await;
    let (started, finished, _release_guard) = install_hanging_save(&state);

    let output = Arc::new(Mutex::new(Vec::new()));
    let writer = output.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(move || Capture(writer.clone()))
        .finish();

    let started_at = std::time::Instant::now();
    let shutdown = wait_for_server_shutdown(state);
    unsafe { libc::kill(libc::getpid(), libc::SIGTERM) };
    let completed = tokio::time::timeout(
        Duration::from_secs(4),
        async {
            tracing::callsite::rebuild_interest_cache();
            shutdown.await;
        }
        .with_subscriber(subscriber),
    )
    .await;
    assert!(
        completed.is_ok(),
        "wait_for_server_shutdown must return within the 2s flush limit even if save hangs"
    );
    let elapsed = started_at.elapsed();
    assert!(elapsed >= VERDICT_FLUSH_TIMEOUT, "{elapsed:?}");
    assert!(started.load(Ordering::Acquire));
    assert!(
        !finished.load(Ordering::Acquire),
        "shutdown must return before the hanging save finishes"
    );
    let log = String::from_utf8(output.lock().unwrap().clone()).unwrap();
    assert!(
        log.contains("source verdict save did not complete within 2s at shutdown"),
        "expected timeout warning log line, got: {log:?}"
    );
}

#[test]
fn hanging_verdict_flush_does_not_hold_block_on_bounded() {
    let root = tempfile::tempdir().unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let state = runtime.block_on(setup_pending_verdict_state(root.path()));
    let (started, finished, _release_guard) = install_hanging_save(&state);
    let verdicts = state.source_verdicts.clone();

    let started_at = std::time::Instant::now();
    let output = block_on_bounded(runtime, async move {
        flush_verdicts_at_shutdown(&verdicts).await;
        9
    });
    assert_eq!(output, 9);
    let waited = started_at.elapsed();
    assert!(
        waited >= VERDICT_FLUSH_TIMEOUT + BLOCKING_WORK_GRACE,
        "{waited:?}"
    );
    assert!(
        waited < VERDICT_FLUSH_TIMEOUT + BLOCKING_WORK_GRACE + Duration::from_secs(3),
        "{waited:?}"
    );
    assert!(started.load(Ordering::Acquire));
    assert!(
        !finished.load(Ordering::Acquire),
        "block_on_bounded must return past the grace even while the blocking save is still running"
    );
}
