//! The bounded take-back leaves no unbounded live writer: a process-wide
//! fence keeps every other opener and appender off the journal while the
//! helper thread lives, and a helper that has not started writing at the
//! deadline writes nothing.

use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use crate::writer_fence::WRITER_LIVE_REASON;
use crate::{read_manifest, take_back_writer_live, CaptureStart, ManifestOwner, MANIFEST_FILE};

const DEADLINE: Duration = Duration::from_millis(150);

/// A journal that paused at 2 s and resumed (camera-only shape) at 12 s.
fn resumed_journal(root: &Path) -> ManifestOwner {
    let mut owner = ManifestOwner::begin(root, CaptureStart::new("take-back", 15_000)).unwrap();
    owner.pause_start(2_000).unwrap();
    owner.pause_end(12_000).unwrap();
    owner
}

/// A stall that signals when it is reached and ends when told to.
fn stall() -> (Box<dyn FnOnce() + Send>, Receiver<()>, Sender<()>) {
    let (reached, reached_seen) = channel::<()>();
    let (release, release_seen) = channel::<()>();
    let hook = Box::new(move || {
        reached.send(()).unwrap();
        let _ = release_seen.recv();
    });
    (hook, reached_seen, release)
}

fn wait_until_gone(root: &Path) {
    let until = Instant::now() + Duration::from_secs(10);
    while take_back_writer_live(root) {
        assert!(Instant::now() < until, "the fence entry never went away");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn journal_bytes(root: &Path) -> Vec<u8> {
    std::fs::read(root.join(MANIFEST_FILE)).unwrap()
}

#[test]
fn a_take_back_stalled_before_its_write_is_fenced_and_then_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = resumed_journal(dir.path());
    let (hook, reached, release) = stall();
    assert!(!take_back_writer_live(dir.path()));
    let before = journal_bytes(dir.path());
    let result = owner.withdraw_resume_within(12_000, DEADLINE, hook);
    reached.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(result.is_err(), "the deadline passed");
    // The owner has finished; its handle is gone for every purpose.
    assert!(
        take_back_writer_live(dir.path()),
        "the helper is still live"
    );
    assert!(
        matches!(
            ManifestOwner::open(dir.path()),
            Err(error) if error.to_string().contains(WRITER_LIVE_REASON)
        ),
        "a second owner was opened on a journal with a live writer"
    );
    assert!(
        owner.pause_start(13_000).is_err(),
        "the blocked owner appended"
    );
    assert_eq!(
        journal_bytes(dir.path()),
        before,
        "nothing was written while stalled"
    );
    release.send(()).unwrap();
    wait_until_gone(dir.path());
    assert_eq!(
        journal_bytes(dir.path()),
        before,
        "the cancelled helper appended after the deadline"
    );
    assert!(read_manifest(dir.path())
        .unwrap()
        .open_pause_start_ms()
        .is_none());
    ManifestOwner::open(dir.path()).expect("the journal is free again");
}

#[test]
fn a_take_back_already_inside_its_write_lands_once_and_is_not_rolled_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = resumed_journal(dir.path());
    let (hook, reached, release) = stall();
    let result = owner.withdraw_resume_within_stalled_in_write(12_000, DEADLINE, hook);
    reached.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(result.is_err(), "the deadline passed");
    assert!(take_back_writer_live(dir.path()));
    assert!(ManifestOwner::open(dir.path()).is_err());
    release.send(()).unwrap();
    wait_until_gone(dir.path());
    // Its record is the valid take-back: pause again at the same instant.
    let manifest = read_manifest(dir.path()).unwrap();
    assert_eq!(manifest.open_pause_start_ms(), Some(12_000));
    ManifestOwner::open(dir.path()).expect("the journal is free again");
}

#[test]
fn an_owner_opened_earlier_cannot_append_while_a_take_back_writer_lives() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = resumed_journal(dir.path());
    let mut other = ManifestOwner::open(dir.path()).unwrap();
    let (hook, reached, release) = stall();
    let result = owner.withdraw_resume_within(12_000, DEADLINE, hook);
    reached.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(result.is_err());
    let before = journal_bytes(dir.path());
    assert!(other.pause_start(13_000).is_err(), "another owner appended");
    assert_eq!(journal_bytes(dir.path()), before);
    release.send(()).unwrap();
    wait_until_gone(dir.path());
}

#[test]
fn a_take_back_that_finishes_in_time_leaves_no_fence() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = resumed_journal(dir.path());
    owner
        .withdraw_resume_within(12_000, Duration::from_secs(10), || {})
        .unwrap();
    assert!(
        !take_back_writer_live(dir.path()),
        "the helper left a fence"
    );
    assert_eq!(
        read_manifest(dir.path()).unwrap().open_pause_start_ms(),
        Some(12_000)
    );
    owner
        .pause_end(13_000)
        .expect("an in-time take-back unblocks the owner");
}
