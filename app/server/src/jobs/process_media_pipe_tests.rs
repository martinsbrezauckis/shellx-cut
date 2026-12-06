//! SEC204-01: media pipes must never reach a generic external worker.
//!
//! The engine starts external workers (translation, dubbing, generation, Agent
//! Chat probes ...) through `run_owned` while media work runs on other threads.
//! A worker started while a media pipe end exists must not hold that end, or the
//! media reader waits for an end-of-file that only the worker's exit delivers.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Barrier;

/// Exits 42 when any descriptor from 3 up is a pipe or FIFO (an inherited end).
/// Lists only the descriptors that are open (`/dev/fd`), so it covers every
/// number and costs little; a checked macOS and Linux control finds a FIFO on
/// descriptor 200 and a pipe on 9, and nothing without one.
const INHERITED_PIPE_PROBE: &str = "for f in /dev/fd/*; do n=${f##*/}; \
if [ \"$n\" -ge 3 ] && [ -p \"$f\" ]; then exit 42; fi; done; exit 0";

// Without the start lock (the base: pipe() + FIOCLEX media pipes) 28 of 3,000
// generic workers held a media pipe on a 10-core Mac with 48 media creators.
// Owned media spawns sleep in their wait poll, so many creators are needed to
// keep pipe creation busy. 3,000 checks took 80 s to 15 minutes by machine.
const CREATORS: usize = 48;
const CHECKS: usize = 3_000;

/// Stops the media creators even when the checker panics, so a failure ends
/// the scope instead of hanging it.
struct StopOnDrop<'a>(&'a AtomicBool);
impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}
/// The rig keeps 48 media spawns in flight; each holds several descriptors, and
/// the macOS default soft limit of 256 runs out (EMFILE) long before any leak
/// shows. Raise the soft limit toward the hard one for this test process only.
fn raise_open_file_limit() {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit/setrlimit read and write a valid local struct.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 {
            let wanted: libc::rlim_t = 4096;
            if limit.rlim_cur < wanted {
                limit.rlim_cur = wanted.min(limit.rlim_max);
                libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
            }
        }
    }
}
/// A stress run of thousands of process starts: run it alone (rig
/// `media-pipe-mixed-generic-stress`), so neither its load disturbs timing
/// tests nor pipes made by other tests in this binary are counted.
#[test]
#[ignore = "stress run: thousands of process starts"]
fn media_pipes_never_reach_generic_worker_children() {
    raise_open_file_limit();
    let stop = AtomicBool::new(false);
    let barrier = Barrier::new(CREATORS + 1);
    let leaks = AtomicUsize::new(0);
    let started = std::time::Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..CREATORS {
            scope.spawn(|| {
                barrier.wait();
                while !stop.load(Ordering::Relaxed) {
                    let control = cut_media::ffmpeg::OwnedProcessControl::bounded(
                        Duration::from_secs(60),
                        || false,
                    );
                    let output = cut_media::ffmpeg::run_owned_command(
                        &mut std::process::Command::new("true"),
                        &control,
                        "media pipe creator",
                    )
                    .expect("media pipe creator");
                    assert!(output.status.success());
                }
            });
        }
        // One generic checker: two concurrent generic workers could hand each
        // other their own (non-media) pipes on macOS and blur the count.
        let _stop = StopOnDrop(&stop);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        barrier.wait();
        runtime.block_on(async {
            for _ in 0..CHECKS {
                let mut command = Command::new("/bin/sh");
                command.args(["-c", INHERITED_PIPE_PROBE]);
                let control = ProcessControl::for_operation(Duration::from_secs(30));
                let output = run_owned(&mut command, None, &control)
                    .await
                    .expect("generic worker probe");
                match output.status.code() {
                    Some(0) => {}
                    Some(42) => {
                        leaks.fetch_add(1, Ordering::Relaxed);
                    }
                    other => panic!("probe ended unexpectedly: {other:?}"),
                }
            }
        });
    });
    let leaked = leaks.load(Ordering::Relaxed);
    println!(
        "MIXED_GENERIC checks={CHECKS} leaks={leaked} seconds={}",
        started.elapsed().as_secs()
    );
    assert_eq!(
        leaked, 0,
        "{leaked} of {CHECKS} generic workers held a media pipe"
    );
}

/// The generic worker path takes part in the process start lock that media
/// pipe creation holds: while that lock is held, no external worker starts.
///
/// The lock is one per process and this test holds it for over a second, so
/// it runs in a second copy of the test binary: in this process it would hold
/// up every sibling test that starts a child and fail their deadlines.
#[cfg(target_os = "macos")]
#[test]
fn a_generic_worker_does_not_start_while_the_start_lock_is_held() {
    const NAME: &str = "jobs::process::tests::media_pipe::a_generic_worker_does_not_start_while_the_start_lock_is_held";
    const IN_COPY: &str = "CUT_TEST_START_LOCK_COPY";
    if std::env::var_os(IN_COPY).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--test-threads=1"])
            .env(IN_COPY, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        // A renamed test would run zero tests and still exit 0.
        assert!(
            output.status.success() && text.contains("test result: ok. 1 passed"),
            "start lock test in its own process failed:\n{text}"
        );
        return;
    }
    use std::sync::mpsc;
    let (inside_tx, inside) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let holding = std::thread::spawn(move || {
        cut_media::process_start::exclusive(|| {
            inside_tx.send(()).unwrap();
            let _ = released.recv_timeout(Duration::from_secs(30));
        })
    });
    inside.recv_timeout(Duration::from_secs(30)).unwrap();
    let (done_tx, done) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let status = runtime.block_on(async {
            let mut command = Command::new("/usr/bin/true");
            let control = ProcessControl::for_operation(Duration::from_secs(30));
            run_owned(&mut command, None, &control)
                .await
                .map(|output| output.status.success())
        });
        done_tx.send(status.ok()).unwrap();
    });
    let early = done.recv_timeout(Duration::from_millis(1500));
    release.send(()).unwrap();
    holding.join().unwrap();
    assert!(early.is_err(), "a worker started while the lock was held");
    assert_eq!(
        done.recv_timeout(Duration::from_secs(30)).unwrap(),
        Some(true)
    );
    worker.join().unwrap();
}
