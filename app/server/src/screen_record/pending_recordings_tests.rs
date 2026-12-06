use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

fn capture_id_at(ms: u64, seq: u64) -> String {
    format!("cap_pending_test_{}_{}_{}", std::process::id(), ms, seq)
}

fn capture_id() -> String {
    capture_id_at(
        super::super::active_capture::unix_ms_now(),
        NEXT.fetch_add(1, Ordering::Relaxed),
    )
}

/// A project folder with one capture folder holding a journal and, when
/// `sound_bytes > 0`, an unfinished microphone file of that size.
fn project_with_capture(id: &str, sound_bytes: usize) -> (tempfile::TempDir, PathBuf) {
    let project = tempfile::tempdir().unwrap();
    let capture = project.path().join("cache").join("screen_record").join(id);
    std::fs::create_dir_all(&capture).unwrap();
    record_recovery::ManifestOwner::begin(&capture, record_recovery::CaptureStart::new(id, 15_000))
        .unwrap();
    if sound_bytes > 0 {
        let mut bytes = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0\x80\xbb\0\0\0\xee\x02\0\x04\0\x10\0data\0\0\0\0".to_vec();
        bytes.resize(bytes.len() + sound_bytes, 7);
        std::fs::write(capture.join(".mic-wav-0123.part"), bytes).unwrap();
    }
    (project, capture)
}

fn listed(id: &str) -> Option<Value> {
    all_notes()
        .iter()
        .filter(|note| note.capture_id == id)
        .find_map(describe)
}

#[test]
fn pending_fixture_does_not_share_a_recovery_fixture_note() {
    let ms = 424_242;
    let seq = 7;
    let pending_id = capture_id_at(ms, seq);
    let recovery_id = format!("cap_{}_{}_{}", std::process::id(), ms, seq);
    let pending_project = tempfile::tempdir().unwrap();
    let recovery_project = tempfile::tempdir().unwrap();

    note_started(&pending_id, pending_project.path());
    mark_added_to_timeline(&pending_id);
    note_started(&recovery_id, recovery_project.path());

    let note = read_note(&note_path(&pending_id).unwrap()).unwrap();
    remove(&pending_id);
    remove(&recovery_id);
    assert!(note.added_to_timeline);
    assert_eq!(
        note.project_dir,
        super::super::strip_verbatim_prefix(pending_project.path())
    );
}

#[test]
fn checking_pending_notes_does_not_lose_a_timeline_mark() {
    let id = capture_id();
    let project = tempfile::tempdir().unwrap();
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            start.wait();
            for _ in 0..256 {
                let _ = all_notes();
                std::thread::yield_now();
            }
        });
        start.wait();
        for _ in 0..32 {
            note_started(&id, project.path());
            mark_added_to_timeline(&id);
            let note = read_note(&note_path(&id).unwrap()).unwrap();
            assert!(note.added_to_timeline);
        }
    });
    remove(&id);
}

#[test]
fn a_recording_that_never_finished_is_offered_at_the_next_start() {
    let id = capture_id();
    let (project, _capture) = project_with_capture(&id, 200_000);
    note_started(&id, project.path());
    let item = listed(&id).expect("an unfinished recording is listed");
    assert_eq!(item["situation"], json!("interrupted"));
    assert_eq!(item["can_recover"], json!(true));
    assert!(item["message"]
        .as_str()
        .unwrap()
        .contains("ShellX Cut closed while recording"));
    assert!(item["suggested_action"]
        .as_str()
        .unwrap()
        .contains("screen_record.recover"));
    remove(&id);
    assert!(listed(&id).is_none());
}

#[test]
fn an_interruption_with_nothing_saved_says_so_and_offers_no_recovery() {
    let id = capture_id();
    let (project, capture) = project_with_capture(&id, 0);
    note_started(&id, project.path());
    let item = listed(&id).unwrap();
    assert_eq!(item["situation"], json!("nothing_saved"));
    assert_eq!(item["can_recover"], json!(false));
    assert_eq!(item["files_folder"], json!(capture.display().to_string()));
    remove(&id);
}

#[test]
fn a_normal_stop_clears_the_note_and_a_stop_at_close_keeps_it() {
    let id = capture_id();
    let (project, capture) = project_with_capture(&id, 0);
    note_started(&id, project.path());
    after_stop_saved(&id, false);
    assert!(listed(&id).is_none());

    note_started(&id, project.path());
    std::fs::write(capture.join("mic.wav"), b"saved").unwrap();
    after_stop_saved(&id, true);
    let item = listed(&id).unwrap();
    assert_eq!(item["situation"], json!("saved_on_close"));
    assert_eq!(item["added_to_timeline"], json!(false));
    assert!(item["message"]
        .as_str()
        .unwrap()
        .contains("not on the timeline yet"));
    mark_added_to_timeline(&id);
    let item = listed(&id).unwrap();
    assert_eq!(item["added_to_timeline"], json!(true));
    assert_eq!(item["can_recover"], json!(false));
    assert!(item["message"]
        .as_str()
        .unwrap()
        .contains("added to the timeline"));
    remove(&id);
}

#[test]
fn a_failure_with_nothing_recorded_leaves_no_notice() {
    let id = capture_id();
    let (project, _capture) = project_with_capture(&id, 0);
    note_started(&id, project.path());
    after_failure(&id, true);
    assert!(listed(&id).is_none());
}

#[tokio::test]
async fn dismissing_forgets_the_notice_but_keeps_the_files() {
    let id = capture_id();
    let (project, capture) = project_with_capture(&id, 200_000);
    note_started(&id, project.path());
    let reply = dismiss_handler(json!({ "capture_id": id })).await.unwrap();
    assert_eq!(reply.result.unwrap()["dismissed"], json!(true));
    assert!(listed(&id).is_none());
    assert!(capture.join(".mic-wav-0123.part").is_file());
    let again = dismiss_handler(json!({ "capture_id": id }))
        .await
        .unwrap_err();
    assert_eq!(again.code, error_codes::NOT_FOUND);
}

#[tokio::test]
async fn a_recording_still_running_here_is_not_called_interrupted() {
    let _lock = super::super::capture_registry::capture_test_lock()
        .lock()
        .await;
    let id = capture_id();
    let (project, _capture) = project_with_capture(&id, 200_000);
    note_started(&id, project.path());
    let reservation = super::super::capture_registry::reserve_project_transition_test_capture(
        project.path(),
        id.clone(),
    );
    assert!(listed(&id).is_none());
    drop(reservation);
    assert!(listed(&id).is_some());
    remove(&id);
}

#[test]
fn the_capture_id_of_a_recording_file_is_its_folder_name() {
    let source = Path::new("/p/x.cutproj/cache/screen_record/cap_1_2_3/source.mp4");
    assert_eq!(capture_id_of_source(source).as_deref(), Some("cap_1_2_3"));
    assert_eq!(
        capture_id_of_source(Path::new("/p/x.cutproj/cache/a b/source.mp4")),
        None
    );
}

/// Row 182: frames ScreenCaptureKit wrote after an early Stop are not a take.
#[test]
fn an_early_stop_leftover_is_never_offered() {
    let id = capture_id();
    let (_project, capture) = project_with_capture(&id, 400_000);
    assert!(has_recoverable_media(&capture));
    assert_eq!(mark_nothing_recorded(&capture), None);
    assert!(!has_recoverable_media(&capture));
}

/// When the marker cannot be written the failure says so, with what to do,
/// instead of letting a restart list the empty recording again unexplained.
#[test]
fn an_unsaved_nothing_recorded_marker_is_reported() {
    let id = capture_id();
    let (_project, capture) = project_with_capture(&id, 400_000);
    // A folder holds the marker's name, so the write fails on every system.
    std::fs::create_dir(capture.join(NOTHING_RECORDED_MARKER)).unwrap();
    let note = mark_nothing_recorded(&capture).expect("a failed write must be reported");
    assert!(
        note.contains("nothing was recorded could not be saved"),
        "{note}"
    );
    assert!(note.contains("pending_dismiss"), "names the action: {note}");
}

#[test]
fn finished_checkpoints_without_a_receipt_do_not_claim_recovered_or_lost_time() {
    let id = capture_id();
    let (project, capture) = project_with_capture(&id, 40 * 192_000);
    let mut owner = record_recovery::ManifestOwner::open(&capture).unwrap();
    for index in 0..2 {
        let part = owner.begin_segment(index, index * 15_000).unwrap();
        std::fs::write(&part, b"checkpoint").unwrap();
        owner
            .publish(
                index,
                &part,
                record_recovery::CheckpointFacts {
                    start_ms: index * 15_000,
                    end_ms: (index + 1) * 15_000,
                    event_offset_ms: 0,
                    audio_offset_ms: None,
                },
                record_recovery::MediaFacts {
                    duration_ms: 15_000,
                    decoded_video_frames: 450,
                    has_audio: false,
                    width: Some(640),
                    height: Some(360),
                    codec_name: Some("h264".into()),
                    avg_frame_rate: None,
                    r_frame_rate: None,
                    color: None,
                },
            )
            .unwrap();
    }
    drop(owner);
    assert!(record_recovery::read_manifest(&capture)
        .unwrap()
        .receipt
        .is_none());
    let note = Note {
        schema: SCHEMA.into(),
        capture_id: id,
        project_dir: project.path().into(),
        started_unix_ms: 0,
        outcome: Outcome::Recording,
        added_to_timeline: false,
    };
    for outcome in [Outcome::Recording, Outcome::Failed, Outcome::SavedOnClose] {
        let note = Note {
            outcome,
            ..note.clone()
        };
        let item = describe(&note).unwrap();
        assert_eq!(item["can_recover"], true);
        assert_eq!(item["checkpoints"], 2);
        let message = item["message"].as_str().unwrap();
        assert!(!message.contains("0 s"), "{message}");
        assert!(!message.contains("were not saved"), "{message}");
        assert!(message.contains("has not been measured yet"), "{message}");
        assert_eq!(item["recovered_extent_state"], "not_measured");
        for field in [
            "recovered_ms",
            "recorded_ms_at_least",
            "recorded_longer_unknown",
            "lost_tail_lower_bound_ms",
        ] {
            assert!(item[field].is_null(), "{field}: {}", item[field]);
        }
    }
    let sound = capture.join(".mic-wav-0123.part");
    let held_sound = capture.join("held-sound");
    std::fs::rename(&sound, &held_sound).unwrap();
    let video_only = describe(&note).unwrap();
    assert_eq!(video_only["can_recover"], true);
    assert_eq!(video_only["recovered_extent_state"], "not_measured");
    assert!(video_only["recovered_ms"].is_null());
    assert!(!video_only["message"]
        .as_str()
        .unwrap()
        .contains("were not saved"));
    std::fs::rename(&held_sound, &sound).unwrap();
    // The recovered video the receipt names exists (an absent one is a damaged log).
    std::fs::write(capture.join("recovered.mp4"), b"recovered").unwrap();
    record_recovery::ManifestOwner::open(&capture)
        .unwrap()
        .publish_receipt(record_recovery::RecoveryReceipt {
            state: record_recovery::RecoveryState::Recovered,
            recovered_segments: 2,
            lost_tail_ms: None,
            lost_tail_lower_bound_ms: 0,
            lost_tail_upper_bound_ms: None,
            audio_first_packet_offset_ms: None,
            source: Some("recovered.mp4".into()),
            note: "saved checkpoints prepared".into(),
        })
        .unwrap();
    let item = describe(&note).unwrap();
    assert_eq!(item["recovered_extent_state"], "measured");
    assert_eq!(item["recovered_ms"], 30_000);
    assert_eq!(item["recorded_ms_at_least"], 40_000);
    assert_eq!(item["recorded_longer_unknown"], false);
    assert!(item["message"]
        .as_str()
        .unwrap()
        .contains("About 30 s of about 40 s can be recovered; the last 10 s were not saved"));
}

#[test]
fn pending_lists_readable_and_unreadable_unsealed_camera_files() {
    let id_ok = capture_id();
    let (project_ok, capture_ok) = project_with_capture(&id_ok, 0);
    std::fs::create_dir(capture_ok.join("camera")).unwrap();
    let status = std::process::Command::new(cut_media::toolpath::ffmpeg())
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=1:size=64x64:rate=10",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(capture_ok.join("camera/camera_ok.mp4"))
        .status()
        .expect("ffmpeg runs");
    assert!(status.success());
    note_started(&id_ok, project_ok.path());
    after_failure(&id_ok, false);
    let item_ok = listed(&id_ok).expect("pending note with readable camera must be listed");
    assert_eq!(item_ok["can_recover"], json!(true));
    assert!(
        item_ok["message"]
            .as_str()
            .unwrap()
            .contains("camera (not finalized)"),
        "{item_ok}"
    );
    remove(&id_ok);

    let id_bad = capture_id();
    let (project_bad, capture_bad) = project_with_capture(&id_bad, 0);
    std::fs::create_dir(capture_bad.join("camera")).unwrap();
    let bad_path = capture_bad.join("camera").join("camera_bad.mp4");
    std::fs::write(&bad_path, b"corrupt").unwrap();
    note_started(&id_bad, project_bad.path());
    after_failure(&id_bad, false);
    let item_bad = listed(&id_bad).expect("pending note with unreadable camera must be listed");
    assert_eq!(item_bad["can_recover"], json!(false));
    let msg = item_bad["message"].as_str().unwrap();
    assert!(
        msg.contains(super::super::recover_camera::UNREADABLE_CAMERA),
        "{msg}"
    );
    assert!(!msg.contains("camera_bad.mp4"), "{msg}");
    remove(&id_bad);
}

#[cfg(unix)]
#[test]
fn pending_replaces_crafted_unix_camera_filename_with_neutral_label() {
    let id = capture_id();
    let (project, capture) = project_with_capture(&id, 0);
    std::fs::create_dir(capture.join("camera")).unwrap();
    std::fs::write(capture.join("camera/1_camera_bad.mp4"), b"corrupt").unwrap();
    std::fs::write(capture.join(r"camera/C:\private\camera.mp4"), b"corrupt").unwrap();
    note_started(&id, project.path());
    after_failure(&id, false);
    let item = listed(&id).expect("pending note must be listed");
    assert_eq!(
        item["camera_files"],
        json!([
            {"name": "1_camera_bad.mp4", "kind": "unreadable", "readable": false},
            {"name": "camera file 2", "kind": "unreadable", "readable": false},
        ])
    );
    remove(&id);
}

#[test]
fn pending_notice_messages_omit_project_names_paths_and_markers() {
    let id = capture_id();
    let dir = tempfile::tempdir().unwrap();
    let crafted_project = dir.path().join("STDERR_MARKER secret-proj.cutproj");
    let capture = crafted_project
        .join("cache")
        .join("screen_record")
        .join(&id);
    std::fs::create_dir_all(&capture).unwrap();
    record_recovery::ManifestOwner::begin(
        &capture,
        record_recovery::CaptureStart::new(&id, 15_000),
    )
    .unwrap();
    for (outcome, added) in [
        (Outcome::Recording, false),
        (Outcome::Failed, false),
        (Outcome::SavedOnClose, false),
        (Outcome::SavedOnClose, true),
    ] {
        let item = describe(&Note {
            schema: SCHEMA.into(),
            capture_id: id.clone(),
            project_dir: crafted_project.clone(),
            started_unix_ms: 0,
            outcome,
            added_to_timeline: added,
        })
        .unwrap();
        let message = item["message"].as_str().unwrap();
        for forbidden in ["STDERR_MARKER", "secret-proj", "cutproj"] {
            assert!(
                !message.contains(forbidden),
                "pending notice message leaked {forbidden}: {message}"
            );
        }
        assert_eq!(
            item["project_path"],
            json!(crafted_project.display().to_string())
        );
        assert_eq!(item["files_folder"], json!(capture.display().to_string()));
    }

    let synthetic_html_project = dir
        .path()
        .join("STDERR_MARKER <img src=x> secret-proj.cutproj");
    let html_note = describe(&Note {
        schema: SCHEMA.into(),
        capture_id: id.clone(),
        project_dir: synthetic_html_project,
        started_unix_ms: 0,
        outcome: Outcome::Recording,
        added_to_timeline: false,
    })
    .unwrap();
    let html_msg = html_note["message"].as_str().unwrap();
    for forbidden in ["STDERR_MARKER", "<img", "secret-proj", "cutproj"] {
        assert!(
            !html_msg.contains(forbidden),
            "pending notice message leaked {forbidden}: {html_msg}"
        );
    }

    let root_path = if cfg!(windows) {
        PathBuf::from(r"C:\")
    } else {
        PathBuf::from("/")
    };
    let root_note = describe(&Note {
        schema: SCHEMA.into(),
        capture_id: id,
        project_dir: root_path.clone(),
        started_unix_ms: 0,
        outcome: Outcome::Recording,
        added_to_timeline: false,
    })
    .unwrap();
    let root_msg = root_note["message"].as_str().unwrap();
    assert!(
        !root_msg.contains(&root_path.display().to_string()),
        "leaked root path: {root_msg}"
    );
    assert_eq!(
        root_note["project_name"],
        json!(""),
        "project_name must not fall back to dir.display()"
    );
}

const DAMAGED: &str = "This recording's log is damaged or was changed.";

fn append_to_journal(capture: &Path, bytes: &[u8]) {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(capture.join(record_recovery::MANIFEST_FILE))
        .unwrap();
    file.write_all(bytes).unwrap();
}

#[test]
fn a_received_recording_with_a_cut_off_journal_says_so_in_its_notice() {
    let id = capture_id();
    let (project, capture) = project_with_capture(&id, 100_000);
    append_to_journal(&capture, b"{\"kind\":\"checkpoint\",\"seq");
    note_started(&id, project.path());
    let row = listed(&id).expect("listed");
    remove(&id);
    let message = row["message"].as_str().unwrap();
    assert!(message.contains(DAMAGED), "{message}");
    assert_eq!(row["journal_problem"]["kind"], "torn_tail");
    // The fixed sentence only: no path and no journal text.
    assert!(!message.contains(capture.to_str().unwrap()));
    assert!(!message.contains("checkpoint\""));
}

#[test]
fn a_received_recording_with_an_unreadable_journal_says_so_in_its_notice() {
    let id = capture_id();
    let (project, capture) = project_with_capture(&id, 100_000);
    append_to_journal(&capture, b"{\"kind\":\"checkpoint\",\"sequence\":5}\n");
    note_started(&id, project.path());
    let row = listed(&id).expect("listed");
    remove(&id);
    let message = row["message"].as_str().unwrap();
    assert!(message.contains(DAMAGED), "{message}");
    assert_eq!(row["journal_problem"]["parts_kept"], 0);
}

#[test]
fn an_intact_recording_has_no_journal_sentence_in_its_notice() {
    let id = capture_id();
    let (project, _capture) = project_with_capture(&id, 100_000);
    note_started(&id, project.path());
    let row = listed(&id).expect("listed");
    remove(&id);
    assert!(!row["message"].as_str().unwrap().contains(DAMAGED));
    assert!(row.get("journal_problem").is_none());
}
