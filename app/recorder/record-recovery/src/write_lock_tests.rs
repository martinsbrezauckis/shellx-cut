//! One write lock per recording journal: a writer that passed a fence check
//! cannot write beside (or roll back over) the take-back, and every spelling
//! of the same journal is the same journal.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use crate::manifest_append::AppendFault;
use crate::writer_fence::hooks;
use crate::{
    read_manifest, take_back_writer_live, CaptureStart, ManifestOwner, RecoveryReceipt,
    RecoveryState, MANIFEST_FILE,
};

const DEADLINE: Duration = Duration::from_millis(150);
const LONG: Duration = Duration::from_secs(20);

fn resumed_journal(root: &Path) -> ManifestOwner {
    let mut owner = ManifestOwner::begin(root, CaptureStart::new("write-lock", 15_000)).unwrap();
    owner.pause_start(2_000).unwrap();
    owner.pause_end(12_000).unwrap();
    owner
}

fn journal_bytes(root: &Path) -> Vec<u8> {
    std::fs::read(root.join(MANIFEST_FILE)).unwrap()
}

/// A hook that signals when reached and then waits to be released.
fn gate() -> (impl FnOnce() + Send + 'static, Receiver<()>, Sender<()>) {
    let (reached, reached_seen) = channel::<()>();
    let (release, release_seen) = channel::<()>();
    let hook = move || {
        reached.send(()).unwrap();
        let _ = release_seen.recv();
    };
    (hook, reached_seen, release)
}

fn wait_reached(reached: &Receiver<()>) {
    reached.recv_timeout(Duration::from_secs(10)).unwrap();
}

fn wait_until_gone(root: &Path) {
    let until = Instant::now() + Duration::from_secs(10);
    while take_back_writer_live(root) {
        assert!(Instant::now() < until, "the fence entry never went away");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn complete_lines(bytes: &[u8]) -> Vec<serde_json::Value> {
    assert!(bytes.ends_with(b"\n"), "the journal ends inside a record");
    bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).expect("every journal line is a whole record"))
        .collect()
}

fn receipt() -> RecoveryReceipt {
    RecoveryReceipt {
        state: RecoveryState::Interrupted,
        recovered_segments: 0,
        lost_tail_ms: None,
        lost_tail_lower_bound_ms: 0,
        lost_tail_upper_bound_ms: None,
        audio_first_packet_offset_ms: None,
        source: None,
        note: "test".into(),
    }
}

/// An owner append that passed its first check and then pauses; the take-back
/// registers its fence and stalls before writing; the append resumes. It must
/// refuse and leave the journal alone.
#[test]
fn an_append_that_passed_the_check_refuses_once_the_take_back_is_registered() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = resumed_journal(dir.path());
    let mut other = ManifestOwner::open(dir.path()).unwrap();
    let (hook, reached, release) = gate();
    let appender = std::thread::spawn(move || {
        hooks::set_after_check(hook);
        other.pause_start(13_000)
    });
    wait_reached(&reached);
    let (stall, stalled, release_helper) = gate();
    assert!(owner
        .withdraw_resume_within(12_000, DEADLINE, stall)
        .is_err());
    wait_reached(&stalled);
    assert!(take_back_writer_live(dir.path()));
    let before = journal_bytes(dir.path());
    release.send(()).unwrap();
    let outcome = appender.join().unwrap();
    assert!(
        outcome.is_err(),
        "an append that passed the old check wrote"
    );
    assert!(journal_bytes(dir.path()) == before, "the journal changed");
    release_helper.send(()).unwrap();
    wait_until_gone(dir.path());
}

/// A writer that got in first finishes completely; the take-back then writes
/// after it (its length is read after the other record).
#[test]
fn a_writer_inside_its_write_finishes_before_the_take_back_writes() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = resumed_journal(dir.path());
    let mut other = ManifestOwner::open(dir.path()).unwrap();
    let before = journal_bytes(dir.path());
    let (hook, reached, release) = gate();
    let appender = std::thread::spawn(move || {
        hooks::set_in_write(hook);
        other.pause_start(13_000)
    });
    wait_reached(&reached);
    let withdrawer = std::thread::spawn(move || owner.withdraw_resume_within(12_000, LONG, || {}));
    std::thread::sleep(Duration::from_millis(400));
    assert!(
        journal_bytes(dir.path()) == before,
        "the take-back wrote while another writer was inside its write"
    );
    release.send(()).unwrap();
    appender
        .join()
        .unwrap()
        .expect("the first writer completes");
    withdrawer.join().unwrap().expect("the take-back completes");
    let after = journal_bytes(dir.path());
    assert!(after.starts_with(&before));
    let lines = complete_lines(&after[before.len()..]);
    assert_eq!(lines.len(), 2, "one record from each writer");
    assert!(lines[0].to_string().contains("13000"), "{}", lines[0]);
    assert!(lines[1].to_string().contains("12000"), "{}", lines[1]);
    wait_until_gone(dir.path());
}

/// A failed append rolls back to its own length; that rollback must not cut
/// the take-back's record, because the take-back waits until it is done.
#[test]
fn a_rollback_never_truncates_the_take_back_record() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = resumed_journal(dir.path());
    let mut other = ManifestOwner::open(dir.path()).unwrap();
    let before = journal_bytes(dir.path());
    other.set_next_append_fault(AppendFault::WritePartialPayload);
    let (hook, reached, release) = gate();
    let appender = std::thread::spawn(move || {
        hooks::set_before_restore(hook);
        other.pause_start(13_000)
    });
    wait_reached(&reached);
    let withdrawer = std::thread::spawn(move || owner.withdraw_resume_within(12_000, LONG, || {}));
    std::thread::sleep(Duration::from_millis(400));
    release.send(()).unwrap();
    assert!(appender.join().unwrap().is_err(), "the forced failure");
    withdrawer.join().unwrap().expect("the take-back completes");
    let after = journal_bytes(dir.path());
    assert!(after.starts_with(&before));
    let lines = complete_lines(&after[before.len()..]);
    assert_eq!(lines.len(), 1, "only the take-back record survives");
    assert!(lines[0].to_string().contains("12000"), "{}", lines[0]);
    assert_eq!(
        read_manifest(dir.path()).unwrap().open_pause_start_ms(),
        Some(12_000)
    );
    wait_until_gone(dir.path());
}

/// The torn-tail replacement checks, then replaces later: a take-back that
/// registered in between must make it refuse.
#[test]
fn repair_torn_refuses_when_a_take_back_registered_after_its_check() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = resumed_journal(dir.path());
    {
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(dir.path().join(MANIFEST_FILE))
            .unwrap()
            .write_all(b"{\"kind\":")
            .unwrap();
    }
    let manifest = read_manifest(dir.path()).unwrap();
    assert!(manifest.has_torn_tail());
    let before = journal_bytes(dir.path());
    let (hook, reached, release) = gate();
    let root = dir.path().to_path_buf();
    let repairer = std::thread::spawn(move || {
        hooks::set_before_replace(hook);
        crate::journal::repair_torn(&root, &manifest, &receipt())
    });
    wait_reached(&reached);
    let (stall, stalled, release_helper) = gate();
    assert!(owner
        .withdraw_resume_within(12_000, DEADLINE, stall)
        .is_err());
    wait_reached(&stalled);
    release.send(()).unwrap();
    assert!(
        repairer.join().unwrap().is_err(),
        "the repair replaced a journal that has a live take-back"
    );
    assert!(journal_bytes(dir.path()) == before, "the journal changed");
    release_helper.send(()).unwrap();
    wait_until_gone(dir.path());
}

/// A replacement that holds the write lock keeps the take-back out until it
/// is done.
#[test]
fn the_take_back_waits_while_repair_torn_holds_the_write_lock() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = resumed_journal(dir.path());
    {
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(dir.path().join(MANIFEST_FILE))
            .unwrap()
            .write_all(b"{\"kind\":")
            .unwrap();
    }
    let manifest = read_manifest(dir.path()).unwrap();
    let before = journal_bytes(dir.path());
    let (hook, reached, release) = gate();
    let root = dir.path().to_path_buf();
    let repairer = std::thread::spawn(move || {
        hooks::set_in_replace(hook);
        crate::journal::repair_torn(&root, &manifest, &receipt())
    });
    wait_reached(&reached);
    let withdrawer = std::thread::spawn(move || owner.withdraw_resume_within(12_000, LONG, || {}));
    std::thread::sleep(Duration::from_millis(400));
    assert!(
        journal_bytes(dir.path()) == before,
        "the take-back wrote while the replacement held the journal"
    );
    release.send(()).unwrap();
    let repaired = repairer.join().unwrap();
    // The test keeps an owner alive on the journal, which Windows does not
    // allow a rename-over to replace; only the lock matters here.
    #[cfg(unix)]
    repaired.expect("the repair completes");
    #[cfg(not(unix))]
    let _ = repaired;
    let _ = withdrawer.join().unwrap();
    wait_until_gone(dir.path());
}

fn tear_the_tail(root: &Path) {
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(root.join(MANIFEST_FILE))
        .unwrap()
        .write_all(b"{\"kind\":")
        .unwrap();
}

/// The take-back registered on the journal that `repair_torn` then replaces by
/// rename. The helper waits for the section the repair holds; when it gets it,
/// the journal at the path is no longer its file, so it writes nothing: the
/// visible journal is the repaired one, the part stays unpublished, and the
/// folder reports a live writer until the helper releases the journal.
#[test]
fn a_take_back_waiting_on_repair_torn_never_lands_in_the_replaced_journal() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = resumed_journal(dir.path());
    tear_the_tail(dir.path());
    let manifest = read_manifest(dir.path()).unwrap();
    assert!(manifest.has_torn_tail());
    let mut expected = manifest.valid_prefix.clone();
    expected.extend(serde_json::to_vec(&crate::journal::Entry::Receipt(receipt())).unwrap());
    expected.push(b'\n');
    let (hook, reached, release) = gate();
    let root = dir.path().to_path_buf();
    let repair_root = root.clone();
    let repairer = std::thread::spawn(move || {
        hooks::set_in_replace(hook);
        crate::journal::repair_torn(&repair_root, &manifest, &receipt())
    });
    wait_reached(&reached);
    // Stop registers its fence and its helper waits for the repair's section.
    let (stall, stalled, release_helper) = gate();
    let withdrawer = std::thread::spawn(move || owner.withdraw_resume_within(12_000, LONG, stall));
    wait_reached(&stalled);
    release.send(()).unwrap();
    let repaired = repairer.join().unwrap();
    #[cfg(unix)]
    {
        repaired.expect("the repair completes");
        assert!(
            take_back_writer_live(&root),
            "the folder lost its live writer while the helper still lives"
        );
    }
    #[cfg(not(unix))]
    let _ = repaired;
    release_helper.send(()).unwrap();
    let outcome = withdrawer.join().unwrap();
    assert!(!take_back_writer_live(&root), "the helper left a fence");
    #[cfg(unix)]
    {
        assert!(
            matches!(&outcome, Err(crate::contract::ManifestError::Invalid(reason))
                if reason == crate::writer_fence::REPLACED_REASON),
            "expected the replacement refusal, got {outcome:?}"
        );
        assert!(
            journal_bytes(&root) == expected,
            "the visible journal is not the repaired one"
        );
        let visible = read_manifest(&root).unwrap();
        assert!(visible.receipt.is_some());
        assert_eq!(visible.open_pause_start_ms(), None);
    }
    #[cfg(not(unix))]
    let _ = outcome;
}

/// A live take-back writer on the folder refuses the torn-tail replacement.
#[test]
fn a_live_take_back_refuses_repair_torn() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = resumed_journal(dir.path());
    tear_the_tail(dir.path());
    let manifest = read_manifest(dir.path()).unwrap();
    let before = journal_bytes(dir.path());
    let (stall, stalled, release) = gate();
    assert!(owner
        .withdraw_resume_within(12_000, DEADLINE, stall)
        .is_err());
    wait_reached(&stalled);
    assert!(
        crate::journal::repair_torn(dir.path(), &manifest, &receipt()).is_err(),
        "the repair replaced a journal whose folder has a live take-back"
    );
    assert!(journal_bytes(dir.path()) == before, "the journal changed");
    release.send(()).unwrap();
    wait_until_gone(dir.path());
}

/// A journal whose identity cannot be read is refused, never guessed: a
/// symlink spelling of the journal file is not a journal.
#[cfg(unix)]
#[test]
fn a_journal_that_cannot_be_identified_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let _owner = resumed_journal(dir.path());
    let link = dir.path().join("journal-link");
    std::os::unix::fs::symlink(dir.path().join(MANIFEST_FILE), &link).unwrap();
    assert!(crate::writer_fence::ensure_free(&link).is_err());
}

fn assert_fenced_under(alias: &Path, real: &Path) {
    assert!(
        take_back_writer_live(alias),
        "alias {alias:?} is not fenced"
    );
    assert!(
        ManifestOwner::open(alias).is_err(),
        "alias {alias:?} opened a fenced journal"
    );
    assert!(ManifestOwner::open(real).is_err());
}

/// Run `check(alias)` for every other spelling of the take folder while a
/// take-back writer is live on it.
fn with_live_fence(check: impl FnOnce(&Path, &mut dyn FnMut(&Path))) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("take");
    let mut owner = resumed_journal(&root);
    let (stall, stalled, release) = gate();
    assert!(owner
        .withdraw_resume_within(12_000, DEADLINE, stall)
        .is_err());
    wait_reached(&stalled);
    check(&root, &mut |alias| assert_fenced_under(alias, &root));
    release.send(()).unwrap();
    wait_until_gone(&root);
}

#[test]
fn a_dot_dot_spelling_of_the_journal_is_fenced() {
    with_live_fence(|root, assert_alias| {
        std::fs::create_dir_all(root.join("sub")).unwrap();
        assert_alias(&root.join("sub").join(".."));
    });
}

#[cfg(unix)]
#[test]
fn a_symlinked_parent_and_a_relative_spelling_of_the_journal_are_fenced() {
    with_live_fence(|root, assert_alias| {
        let parent = root.parent().unwrap();
        let link = parent.with_file_name(format!(
            "{}-link",
            parent.file_name().unwrap().to_string_lossy()
        ));
        std::os::unix::fs::symlink(parent, &link).unwrap();
        assert_alias(&link.join("take"));
        // A relative spelling: up to the filesystem root, then down.
        let cwd = std::env::current_dir().unwrap();
        let mut relative = PathBuf::new();
        for _ in cwd.components().skip(1) {
            relative.push("..");
        }
        relative.push(root.strip_prefix("/").unwrap());
        assert!(relative.is_relative());
        assert_alias(&relative);
        std::fs::remove_file(&link).unwrap();
    });
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_case_different_spelling_of_the_journal_is_fenced() {
    with_live_fence(|root, assert_alias| {
        let upper = root.with_file_name("TAKE");
        if upper.exists() {
            eprintln!("CASE-ALIAS BRANCH: case-insensitive volume, the alias is checked");
            assert_alias(&upper);
        } else {
            eprintln!(
                "CASE-ALIAS BRANCH: case-sensitive volume, the upper-case name is another path"
            );
            assert!(!take_back_writer_live(&upper));
        }
    });
}

#[cfg(windows)]
#[test]
fn a_verbatim_spelling_of_the_journal_is_fenced() {
    with_live_fence(|root, assert_alias| {
        let verbatim = PathBuf::from(format!(r"\\?\{}", root.display()));
        assert_alias(&verbatim);
    });
}

/// A second recording open at the same time is not held up by the first's
/// take-back writer: the lock and the fence belong to one journal each.
#[test]
fn a_live_take_back_on_one_journal_does_not_block_another_journal() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let mut owner = resumed_journal(first.path());
    let mut other = resumed_journal(second.path());
    let (stall, stalled, release) = gate();
    assert!(owner
        .withdraw_resume_within(12_000, DEADLINE, stall)
        .is_err());
    wait_reached(&stalled);
    assert!(take_back_writer_live(first.path()));
    assert!(!take_back_writer_live(second.path()));
    other
        .withdraw_resume_within(12_000, LONG, || {})
        .expect("the other journal's take-back is not held up");
    ManifestOwner::open(second.path()).expect("the other journal opens");
    release.send(()).unwrap();
    wait_until_gone(first.path());
}

/// The section of one recording never holds up another recording; a second
/// section on the SAME recording waits for the first.
#[test]
fn a_section_on_one_recording_blocks_only_that_recording() {
    use crate::single_name::open_regular_nofollow;
    use crate::writer_fence::WriteSection;
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let _a = resumed_journal(first.path());
    let _b = resumed_journal(second.path());
    let first_file = open_regular_nofollow(&first.path().join(MANIFEST_FILE)).unwrap();
    let second_file = open_regular_nofollow(&second.path().join(MANIFEST_FILE)).unwrap();
    let held = WriteSection::enter(first.path(), &first_file).unwrap();
    let (done, finished) = channel::<&'static str>();
    let other_root = second.path().to_path_buf();
    let other_done = done.clone();
    std::thread::spawn(move || {
        let section = WriteSection::enter(&other_root, &second_file);
        other_done
            .send(if section.is_ok() { "other" } else { "refused" })
            .unwrap();
    });
    assert_eq!(
        finished.recv_timeout(Duration::from_secs(10)).unwrap(),
        "other",
        "another recording was held up by this recording's section"
    );
    let same_root = first.path().to_path_buf();
    let same_file = open_regular_nofollow(&first.path().join(MANIFEST_FILE)).unwrap();
    std::thread::spawn(move || {
        let section = WriteSection::enter(&same_root, &same_file);
        done.send(if section.is_ok() { "same" } else { "refused" })
            .unwrap();
    });
    assert!(
        finished.recv_timeout(Duration::from_millis(400)).is_err(),
        "a second section on the same recording did not wait"
    );
    drop(held);
    assert_eq!(
        finished.recv_timeout(Duration::from_secs(10)).unwrap(),
        "same"
    );
}

/// A folder with a live slot cannot be replaced by another folder with the
/// same identity: the slot holds its folder open, so the identity stays
/// allocated. Where the system will not even remove the folder while it is
/// open, that is the same protection.
#[test]
fn a_folder_identity_is_not_reused_while_a_take_back_lives() {
    let dir = tempfile::tempdir().unwrap();
    let take = dir.path().join("take");
    let mut owner = resumed_journal(&take);
    let old_id = crate::writer_fence::folder_identity(&take)
        .unwrap()
        .unwrap();
    let (stall, stalled, release) = gate();
    assert!(owner
        .withdraw_resume_within(12_000, DEADLINE, stall)
        .is_err());
    wait_reached(&stalled);
    assert!(take_back_writer_live(&take));
    if std::fs::remove_dir_all(&take).is_err() {
        eprintln!("IDENTITY-REUSE BRANCH: the open handles prevented removing the folder");
        assert!(take.exists());
    } else {
        eprintln!("IDENTITY-REUSE BRANCH: folder removed while the take-back lives");
        // Many new folders: none may get the old identity.
        let mut recording = None;
        for index in 0..300 {
            let fresh = dir.path().join(format!("fresh-{index}"));
            std::fs::create_dir(&fresh).unwrap();
            assert_ne!(
                crate::writer_fence::folder_identity(&fresh)
                    .unwrap()
                    .unwrap(),
                old_id,
                "a new folder was given the identity of a folder with a live take-back"
            );
            if index == 0 {
                recording = Some(resumed_journal(&fresh));
            }
        }
        // A new recording at the old path is a different folder: not held up.
        let _again = resumed_journal(&take);
        assert!(!take_back_writer_live(&take));
        assert!(recording.is_some());
    }
    release.send(()).unwrap();
    wait_until_gone(&take);
}

/// An owner whose journal was replaced by the torn-tail repair refuses to
/// append, with the fixed reason, and writes nothing to the visible journal.
#[cfg(unix)]
#[test]
fn an_owner_append_on_a_replaced_journal_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = resumed_journal(dir.path());
    tear_the_tail(dir.path());
    let manifest = read_manifest(dir.path()).unwrap();
    crate::journal::repair_torn(dir.path(), &manifest, &receipt()).unwrap();
    let repaired = journal_bytes(dir.path());
    let error = owner.pause_start(13_000).unwrap_err().to_string();
    assert!(
        error.contains(crate::writer_fence::REPLACED_REASON),
        "{error}"
    );
    assert!(journal_bytes(dir.path()) == repaired, "the journal changed");
}
