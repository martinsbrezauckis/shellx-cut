use super::*;

struct PlacementGateReset;

impl Drop for PlacementGateReset {
    fn drop(&mut self) {
        *generated_placement_gate().lock().unwrap() = None;
    }
}

#[tokio::test]
async fn review_never_offers_step_back_for_an_off_cursor_caption_preset_save() {
    let root = tempfile::tempdir().unwrap();
    let store = ProjectStore::create(root.path(), "captions", None).unwrap();
    let project_dir = store.dir.clone();
    let baseline = store.log.current_revision().unwrap().unwrap();
    let state = AppState::new();
    *state.project.write().await = Some(store);

    let saved = dispatch(
        &state,
        "captions.save_style",
        json!({"name": "my look", "style": {"font": "Arial", "size": 30, "color": "#fff"}}),
        Actor {
            kind: cut_core::ActorKind::Agent,
            name: "turn-preset".into(),
            via: "agent.chat".into(),
            request: None,
        },
    )
    .await;
    assert!(saved.ok, "preset fixture failed: {:?}", saved.error);

    let (actions, review) = agent_chat_turn_review(
        &state,
        &project_dir,
        1,
        &baseline,
        "turn-preset",
        "chat-preset",
        None,
    )
    .await
    .unwrap();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0]["verb"], "captions.save_style");
    assert!(review["diff_error"].is_null());
    assert_eq!(review["revert_safe"], false);
}

#[tokio::test]
async fn review_rejects_a_turn_after_the_open_project_changes() {
    let root = tempfile::tempdir().unwrap();
    let a = root.path().join("a.cutproj");
    let b = root.path().join("b.cutproj");
    let state = AppState::new();
    for (name, path) in [("a", &a), ("b", &b)] {
        let created = dispatch(
            &state,
            "project.create",
            json!({"name": name, "dir": path}),
            Actor::system(),
        )
        .await;
        assert!(created.ok, "project fixture failed: {:?}", created.error);
    }
    let error = agent_chat_turn_review(
        &state,
        &a,
        0,
        "baseline-from-a",
        "turn-from-a",
        "chat-from-a",
        None,
    )
    .await
    .expect_err("a turn from A must not review B's operation log");
    assert_eq!(error.code, error_codes::CONFLICT);
}

#[tokio::test]
async fn generated_replacement_commits_in_a_before_b_can_open() {
    let root = tempfile::tempdir().unwrap();
    let root_path = root.path().canonicalize().unwrap();
    let a = root_path.join("a.cutproj");
    let b = root_path.join("b.cutproj");
    let source = root_path.join("source.png");
    std::fs::write(
        &source,
        include_bytes!("../../../../../media/tests/fixtures/valid-still.png"),
    )
    .unwrap();
    let state = AppState::new();
    for (name, path) in [("a", &a), ("b", &b)] {
        let created = dispatch(
            &state,
            "project.create",
            json!({"name": name, "dir": path}),
            Actor::system(),
        )
        .await;
        assert!(created.ok, "project fixture failed: {:?}", created.error);
    }
    let a = a.canonicalize().unwrap();
    let b = b.canonicalize().unwrap();
    let opened = dispatch(&state, "project.open", json!({"path": a}), Actor::system()).await;
    assert!(opened.ok, "A reopen failed: {:?}", opened.error);
    let imported = dispatch(
        &state,
        "media.import",
        json!({"path": source, "proxy": false}),
        Actor::system(),
    )
    .await;
    assert!(imported.ok, "fixture import failed: {:?}", imported.error);
    let import_result = imported.result.unwrap();
    let import_job = import_result["job_id"].as_str().unwrap();
    // Import schedules background probing even with proxy generation disabled.
    // This ordering test is about placement, not cancellation of that worker.
    tokio::time::timeout(std::time::Duration::from_secs(120), async {
        loop {
            let job = state
                .jobs
                .get(import_job)
                .expect("fixture import job exists");
            if !matches!(
                job.state,
                crate::jobs::JobState::Queued | crate::jobs::JobState::Running
            ) {
                assert_eq!(job.state, crate::jobs::JobState::Done, "{job:?}");
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("fixture import did not finish");
    // A terminal record can precede the task's final cleanup. Let the existing
    // project-change drain wait for that cleanup, rather than testing its budget.
    state
        .jobs
        .set_drain_timeout_for_test(std::time::Duration::from_secs(120));
    let asset = import_result["asset_id"].as_str().unwrap().to_owned();
    let inserted = dispatch(
        &state,
        "edit.insert",
        json!({"asset": asset, "track": "v1", "at_ms": 0, "duration_ms": 1000}),
        Actor::system(),
    )
    .await;
    assert!(inserted.ok, "fixture insert failed: {:?}", inserted.error);
    let clip = inserted.result.unwrap()["clip_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let gate = GeneratedPlacementGate {
        project: a.clone(),
        clip: clip.clone(),
        before_edit: std::sync::Arc::new(tokio::sync::Notify::new()),
        resume: std::sync::Arc::new(tokio::sync::Notify::new()),
    };
    *generated_placement_gate().lock().unwrap() = Some(gate.clone());
    let _reset = PlacementGateReset;
    let before_edit = gate.before_edit.notified();
    let placement_state = state.clone();
    let a_dir = a.clone();
    let placement = tokio::spawn(async move {
        apply_generated_placement(
            &placement_state,
            VerbResult::ok(json!({"asset_id": asset})),
            Some(&PreparedGenerationPlacement::Replace {
                target_clip: clip,
                track: "v1".into(),
                duration_ms: 1000,
            }),
            "image",
            &a_dir,
            Actor::system(),
        )
        .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), before_edit)
        .await
        .expect("placement did not reach held edit");
    assert!(state.project_transition.try_lock().is_err());
    let open_state = state.clone();
    let open = tokio::spawn(async move {
        dispatch(
            &open_state,
            "project.open",
            json!({"path": b}),
            Actor::system(),
        )
        .await
    });
    tokio::task::yield_now().await;
    assert!(
        !open.is_finished(),
        "B must wait until A replacement commits"
    );
    gate.resume.notify_one();
    let placed = tokio::time::timeout(std::time::Duration::from_secs(2), placement)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(placed.result.unwrap()["placement"]["state"], "applied");
    let opened_b = tokio::time::timeout(std::time::Duration::from_secs(2), open)
        .await
        .unwrap()
        .unwrap();
    assert!(opened_b.ok, "B open failed: {:?}", opened_b.error);
    let project = state.project.read().await;
    assert_eq!(project.as_ref().unwrap().project.name, "b");
    assert!(project.as_ref().unwrap().project.assets.is_empty());
}

#[tokio::test]
async fn replacement_keeps_pending_frame_alive_until_decoder_returns() {
    pending_frame_race(HeldFrame::Decode).await;
}

#[tokio::test]
async fn replacement_keeps_pending_frame_after_disconnect_until_worker_returns() {
    pending_frame_race(HeldFrame::Disconnect).await;
}

#[tokio::test]
async fn replacement_keeps_pending_frame_readable_for_snapshot_admission() {
    pending_frame_race(HeldFrame::Admission).await;
}

#[derive(Clone, Copy)]
enum HeldFrame {
    Admission,
    Decode,
    Disconnect,
}

async fn pending_frame_race(held: HeldFrame) {
    use std::time::Duration;
    use tokio::time::timeout;

    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let store = ProjectStore::create(root.path(), "frames", None).unwrap();
    let dir = store.dir.clone();
    *state.project.write().await = Some(store);
    let source = root.path().join("replacement.png");
    std::fs::write(
        &source,
        include_bytes!("../../../../../media/tests/fixtures/valid-still.png"),
    )
    .unwrap();
    let imported = dispatch(
        &state,
        "media.import",
        json!({"path": source, "proxy": false}),
        Actor::system(),
    )
    .await
    .result
    .unwrap();
    wait_for_internal_import(&state, imported["job_id"].as_str().unwrap())
        .await
        .unwrap();
    let placement = prepare_generation_placement(
        &state,
        Some(&GenerationPlacementArgs::Insert {
            track: "v1".into(),
            at_ms: 0,
            duration_ms: 1000,
        }),
        "held",
        Actor::system(),
    )
    .await
    .unwrap()
    .unwrap();
    let PreparedGenerationPlacement::Insert {
        placeholder_path, ..
    } = &placement
    else {
        unreachable!()
    };
    let ready = std::sync::Arc::new(tokio::sync::Notify::new());
    let (release, wait) = tokio::sync::oneshot::channel();
    let mut reader = state.clone();
    let reached = ready.clone();
    let mut frame = tokio::spawn(async move {
        if matches!(held, HeldFrame::Admission) {
            // Pause the cheap, pre-cache probe between snapshot and admission.
            crate::state::PendingFrameReads::during_frame(async {
                let (project, edl, dir, _) = snapshot(&reader).await.unwrap();
                reached.notify_one();
                wait.await.unwrap();
                crate::dispatch::rendering::admit_snapshot_sources(&reader, &project, &edl, &dir)
                    .await
                    .unwrap();
                None
            })
            .await
        } else {
            // Stop the blocking worker after admission, just before FFmpeg.
            let wait = std::sync::Mutex::new(Some(wait));
            reader.frame_before_decode = Some(std::sync::Arc::new(move || {
                reached.notify_one();
                let _ = wait.lock().unwrap().take().unwrap().blocking_recv();
            }));
            Some(
                crate::dispatch::scrub_frame_bytes(&reader, 0, 180, true)
                    .await
                    .unwrap(),
            )
        }
    });
    let disconnect = matches!(held, HeldFrame::Disconnect);
    timeout(Duration::from_secs(10), ready.notified())
        .await
        .unwrap();
    if disconnect {
        frame.abort();
        assert!((&mut frame).await.unwrap_err().is_cancelled());
    }
    let mut events = state.events.subscribe();
    let replacement = apply_generated_placement(
        &state,
        VerbResult::ok(json!({"asset_id": imported["asset_id"]})),
        Some(&placement),
        "image",
        &dir,
        Actor::system(),
    );
    tokio::pin!(replacement);
    let removed = async {
        loop {
            if let Event::OpApplied { op } = events.recv().await.unwrap() {
                if op.verb == "media.remove" {
                    return;
                }
            }
        }
    };
    tokio::select! {
        biased;
        outcome = &mut replacement => panic!("cleanup finished before pending decode: {:?}", outcome.result),
        r = timeout(Duration::from_secs(10), removed) => r.unwrap()
    }
    assert!(placeholder_path.is_file());
    assert!(state.project_transition.try_lock().is_ok());
    let current = crate::dispatch::scrub_frame_bytes(&state, 0, 180, true)
        .await
        .unwrap();
    release.send(()).unwrap();
    if !disconnect {
        if let Some(previous) = frame.await.unwrap() {
            assert_ne!(previous.0, current.0);
        }
    }
    let placed = timeout(Duration::from_secs(10), replacement)
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(placed["placement"]["cleanup"]["source_deleted"], true);
    assert!(!placeholder_path.exists());
}
