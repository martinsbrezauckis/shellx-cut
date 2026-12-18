#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::dispatch;
    use cut_core::Asset;
    use serde_json::json;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    use std::time::Duration;

    #[test]
    fn copy_rules_package_stream_read_failure_uses_fixed_text() {
        let root = tempfile::tempdir().unwrap();
        let mut write_only = File::create(root.path().join("private-source")).unwrap();
        let error = stream_sha256(&mut write_only, None).unwrap_err();
        assert_eq!(error.code, error_codes::IO);
        assert_eq!(error.message, "File operation failed");
        assert!(
            matches!(
                error.cause.as_str(),
                "access was denied" | "Cut could not read the file."
            ),
            "{error:?}"
        );
        assert!(matches!(
            error.suggested_action.as_deref(),
            Some(
                "Choose a folder you can write to, then try again."
                    | "Try again; report the failure if it continues."
            )
        ));
    }

    #[test]
    fn copy_rules_package_missing_source_uses_fixed_text() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("missing.wav");
        let error = inspect_source(&file).unwrap_err();
        assert_eq!(error.code, error_codes::NOT_FOUND);
        assert_eq!(error.message, "missing.wav is not where it was.");
        assert_eq!(error.cause, "missing.wav could not be opened.");
        assert_eq!(
            error.suggested_action.as_deref(),
            Some("Restore access to missing.wav, then make the portable copy again.")
        );
    }

    #[tokio::test]
    async fn package_carries_named_files_windows_take_id_and_copy_of_copy() {
        let root = tempfile::tempdir().unwrap();
        let state = AppState::new();
        let project_dir = root.path().join("source.cutproj");
        assert!(
            dispatch(
                &state,
                "project.create",
                json!({"name":"source","dir":project_dir}),
                actor()
            )
            .await
            .ok
        );
        let capture = project_dir.join("cache/screen_record/cap-copy");
        let take_id = format!(
            "take-{:x}",
            Sha256::digest(b"cache\\screen_record\\cap-copy")
        );
        fs::create_dir_all(capture.join("camera")).unwrap();
        for (name, bytes) in [
            ("source.mp4", "screen"),
            ("events.json", "[]"),
            ("camera/camera.mp4", "camera"),
            ("mic.wav", "mic"),
        ] {
            fs::write(capture.join(name), bytes).unwrap();
        }
        fs::write(capture.join("private-notes.txt"), b"do not share").unwrap();
        let plan_path =
            project_dir.join(format!("cache/screen_record/plan-{}.json", "a".repeat(64)));
        let mut edit_plan = record_core::EditPlan::empty(640, 360, 1000, 30.0);
        edit_plan.webcam = Some(record_core::WebcamOverlay {
            source: capture.join("camera/camera.mp4").display().to_string(),
            shape: record_core::WebcamShape::Circle,
            anchor: record_core::Anchor::BottomRight,
            margin: 0.05,
            size: 0.3,
            camera_clock: None,
            timeline: vec![],
        });
        fs::write(&plan_path, serde_json::to_vec(&edit_plan).unwrap()).unwrap();
        let applied_plan =
            project_dir.join(format!("cache/screen_record/plan-{}.json", "b".repeat(64)));
        fs::write(&applied_plan, serde_json::to_vec(&edit_plan).unwrap()).unwrap();
        let baked = project_dir.join("baked.mp4");
        fs::write(&baked, b"baked").unwrap();
        assert!(crate::project_copy_source::remember_local_source(
            &baked,
            &format!("sha256:{:x}", Sha256::digest(b"baked")),
        ));
        // A live take saves checks under fenced, canonical member names.
        // Leave the declared take paths in their original spelling.
        let member_sha256 = [
            capture.join("source.mp4"),
            capture.join("events.json"),
            capture.join("camera/camera.mp4"),
            capture.join("mic.wav"),
            plan_path.clone(),
            applied_plan.clone(),
        ]
        .into_iter()
        .map(|path| {
            let path = path.canonicalize().unwrap();
            let bytes = fs::read(&path).unwrap();
            (
                path.to_string_lossy().into_owned(),
                format!("sha256:{:x}", Sha256::digest(&bytes)),
            )
        })
        .collect::<BTreeMap<_, _>>();
        {
            let mut guard = state.project.write().await;
            let store = guard.as_mut().unwrap();
            store
                .record_import(
                    Some("a1".into()),
                    Asset {
                        full_file_digest: None,
                        path: baked.display().to_string(),
                        hash: format!("sha256:{:x}", Sha256::digest(b"baked")),
                        probe: None,
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    actor(),
                    None,
                )
                .unwrap();
            store.apply("edit.insert", json!({"asset":"a1","track":"v1","at_ms":0,"src_range_ms":[0,1000],"ripple":false}), actor(), None).unwrap();
            store.apply("screen_record.take_link", json!({"recording":{"id":take_id,"capture_folder":capture,"source":capture.join("source.mp4"),"events":capture.join("events.json"),"pending_plan":plan_path,"applied_plan":applied_plan,"member_sha256":member_sha256,"clip_ids":[],"asset":"a1","camera_artifact":{"video":"camera/camera.mp4"},"segments":[]}}), actor(), None).unwrap();
        }
        let dest = root.path().join("copies");
        fs::create_dir(&dest).unwrap();
        // A missing named input drops this take, while its rendered clip stays.
        let event_path = capture.join("events.json");
        fs::remove_file(&event_path).unwrap();
        let missing = prepare(&state, dest.display().to_string(), "missing".into(), None)
            .await
            .unwrap();
        assert_eq!(missing.plan.recordings_not_carried.len(), 1);
        fs::create_dir(&event_path).unwrap();
        let omitted = prepare(&state, dest.display().to_string(), "omitted".into(), None)
            .await
            .unwrap();
        assert_eq!(omitted.plan.recordings_not_carried.len(), 1);
        assert_eq!(omitted.plan.recordings_not_carried[0].take, take_id);
        assert!(omitted.plan.recordings_not_carried[0]
            .reason
            .contains("events"));
        let omitted_job = dispatch(
            &state,
            "project.package_create",
            json!({
                "destination":dest,"name":"omitted","plan_hash":hash_json(&omitted.plan).unwrap()
            }),
            actor(),
        )
        .await;
        assert!(omitted_job.ok, "{:?}", omitted_job.error);
        let omitted_job = wait_for_job(
            &state,
            omitted_job.result.unwrap()["job_id"].as_str().unwrap(),
        )
        .await;
        assert_eq!(
            omitted_job.state,
            crate::jobs::JobState::Done,
            "{:?}",
            omitted_job.error
        );
        assert_eq!(
            omitted_job.result.as_ref().unwrap()["recordings_not_carried"][0]["take"],
            take_id
        );
        let ordinary_copy = ProjectStore::open(&dest.join("omitted.cutproj")).unwrap();
        assert!(ordinary_copy.project.recordings.is_empty());
        assert!(!ordinary_copy.project.tracks[0].clips.is_empty());
        drop(ordinary_copy);
        fs::remove_dir(&event_path).unwrap();
        fs::write(&event_path, b"[]").unwrap();
        let prepared = prepare(&state, dest.display().to_string(), "copy".into(), None)
            .await
            .unwrap();
        let mut snapshot = snapshot_source(&state).await.unwrap();
        snapshot.project.recordings[0]
            .member_sha256
            .remove(
                capture
                    .join("mic.wav")
                    .canonicalize()
                    .unwrap()
                    .to_string_lossy()
                    .as_ref(),
            )
            .expect("microphone check recorded by the fixture");
        let files = add_one_take(&snapshot, &snapshot.project.recordings[0]).unwrap();
        assert!(files
            .iter()
            .all(|file| !file.package_path.ends_with("/mic.wav")));
        let mut unsafe_plan = prepared.clone();
        unsafe_plan.files[0].package_path = "../../../escaped.txt".into();
        let escaped = root.path().join("escaped.txt");
        assert!(publish_package(
            unsafe_plan,
            &crate::jobs::JobCancellation::test_active(),
            |_, _| {},
            |_, _| Ok(()),
        )
        .is_err());
        assert!(!escaped.exists());
        assert!(
            prepared.plan.total_source_bytes
                >= 5 + 6 + 2 + 6 + 3 + fs::metadata(&plan_path).unwrap().len(),
            "copy plan must count recording files: {:?}",
            prepared.plan.recordings_not_carried
        );
        let created = dispatch(&state, "project.package_create", json!({"destination":dest,"name":"copy","plan_hash":hash_json(&prepared.plan).unwrap()}), actor()).await;
        assert!(created.ok, "{:?}", created.error);
        let job = wait_for_job(&state, created.result.unwrap()["job_id"].as_str().unwrap()).await;
        assert_eq!(job.state, crate::jobs::JobState::Done, "{:?}", job.error);
        let copied_dir = dest.join("copy.cutproj");
        let copy = ProjectStore::open(&copied_dir).unwrap();
        let take = &copy.project.recordings[0];
        assert_ne!(take.pending_plan, take.applied_plan);
        assert!(copied_dir.join(&take.applied_plan).is_file());
        assert_eq!(fs::read(copied_dir.join(&take.source)).unwrap(), b"screen");
        assert_eq!(fs::read(copied_dir.join(&take.events)).unwrap(), b"[]");
        assert_eq!(
            fs::read(
                copied_dir
                    .join(&take.capture_folder)
                    .join("camera/camera.mp4")
            )
            .unwrap(),
            b"camera"
        );
        assert_eq!(
            fs::read(copied_dir.join(&take.capture_folder).join("mic.wav")).unwrap(),
            b"mic"
        );
        assert!(!copied_dir
            .join(&take.capture_folder)
            .join("private-notes.txt")
            .exists());
        let plan = crate::screen_record::plan_inputs::load(
            &copied_dir,
            &copy.project,
            &copied_dir.join(&take.pending_plan),
        )
        .unwrap();
        // Compare resolved paths: on Windows the loaded plan carries the verbatim (\\?\) form.
        let camera_in_copy = Path::new(&plan.webcam.unwrap().source)
            .canonicalize()
            .unwrap();
        assert!(camera_in_copy.starts_with(copied_dir.canonicalize().unwrap()));
        assert!(!serde_json::to_string(&copy.project)
            .unwrap()
            .contains(project_dir.to_str().unwrap()));
        let copied_clip = copy.project.tracks[0]
            .clips
            .iter()
            .find_map(|clip| match clip {
                cut_core::Clip::Media(media) if media.asset == take.asset => Some(media.id.clone()),
                _ => None,
            })
            .unwrap();
        drop(copy);
        let copied_state = AppState::new();
        let opened = dispatch(
            &copied_state,
            "project.open",
            json!({"path":copied_dir}),
            actor(),
        )
        .await;
        assert!(opened.ok, "{:?}", opened.error);
        let edited = dispatch(
            &copied_state,
            "screen_record.zoom_add",
            json!({"clip":copied_clip,"at_ms":200,"duration_ms":200}),
            actor(),
        )
        .await;
        assert!(edited.ok, "{:?}", edited.error);
        let again_dest = root.path().join("copies-again");
        fs::create_dir(&again_dest).unwrap();
        let again = prepare(
            &copied_state,
            again_dest.display().to_string(),
            "copy-again".into(),
            None,
        )
        .await
        .unwrap();
        assert!(again.plan.recordings_not_carried.is_empty());
        let created_again = dispatch(
            &copied_state,
            "project.package_create",
            json!({"destination":again_dest,"name":"copy-again","plan_hash":hash_json(&again.plan).unwrap()}),
            actor(),
        )
        .await;
        assert!(created_again.ok, "{:?}", created_again.error);
        let second_job = wait_for_job(
            &copied_state,
            created_again.result.unwrap()["job_id"].as_str().unwrap(),
        )
        .await;
        assert_eq!(
            second_job.state,
            crate::jobs::JobState::Done,
            "{:?}",
            second_job.error
        );

        // Change a valid plan after its hash has been admitted. Length and
        // modification time still match, including on Windows.
        let original_plan = fs::read(&plan_path).unwrap();
        let original_stamp = file_stamp(&fs::metadata(&plan_path).unwrap());
        let mut changed_plan = original_plan.clone();
        let width = changed_plan
            .windows(3)
            .position(|bytes| bytes == b"640")
            .unwrap();
        changed_plan[width + 2] = b'1';
        assert_eq!(changed_plan.len(), original_plan.len());
        assert!(serde_json::from_slice::<record_core::EditPlan>(&changed_plan).is_ok());
        let source = snapshot_source(&state).await.unwrap();
        let changed_target = dest.join("changed-plan.cutproj");
        let changed_take_id = take_id.clone();
        let changed_plan_path = plan_path.clone();
        let prepared = build_prepared_with_recordings(
            source,
            dest.clone(),
            changed_target.clone(),
            "changed-plan".into(),
            None,
            move |source, files| {
                let take = &source.project.recordings[0];
                let result = add_one_take_after_plan_admission(source, take, || {
                    fs::write(&changed_plan_path, &changed_plan).unwrap();
                    File::options()
                        .write(true)
                        .open(&changed_plan_path)
                        .unwrap()
                        .set_modified(original_stamp.modified.unwrap())
                        .unwrap();
                    assert_eq!(
                        file_stamp(&fs::metadata(&changed_plan_path).unwrap()),
                        original_stamp
                    );
                });
                match result {
                    Ok(named) => {
                        files.extend(named);
                        vec![]
                    }
                    Err(reason) => vec![RecordingNotCarried {
                        take: take.id.clone(),
                        reason,
                    }],
                }
            },
        )
        .unwrap();
        assert_eq!(prepared.plan.recordings_not_carried.len(), 1);
        assert_eq!(
            prepared.plan.recordings_not_carried[0].take,
            changed_take_id
        );
        assert_eq!(
            prepared.plan.recordings_not_carried[0].reason,
            "plan changed while making the copy"
        );
        let result = publish_package(
            prepared,
            &crate::jobs::JobCancellation::test_active(),
            |_, _| {},
            publish_new_directory,
        )
        .unwrap();
        assert_eq!(result.recordings_not_carried.len(), 1);
        assert_eq!(result.recordings_not_carried[0].take, changed_take_id);
        let changed_copy = ProjectStore::open(&changed_target).unwrap();
        assert!(changed_copy.project.recordings.is_empty());
        assert!(!changed_copy.project.tracks[0].clips.is_empty());
    }

    fn actor() -> Actor {
        Actor {
            kind: cut_core::ActorKind::Agent,
            name: "portable-test".into(),
            via: "test".into(),
            request: None,
        }
    }

    async fn wait_for_job(state: &AppState, job_id: &str) -> crate::jobs::JobRecord {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            let record = state.jobs.get(job_id).expect("package job exists");
            if matches!(
                record.state,
                crate::jobs::JobState::Done | crate::jobs::JobState::Failed
            ) {
                return record;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "portable package job {job_id} did not finish within 30 seconds; last state: {:?}",
                record.state
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    fn spawn_bounded_package_worker(
        state: &AppState,
        inactivity_timeout: Duration,
        max_timeout: Duration,
        work: impl FnOnce(crate::jobs::JobCancellation, PackageActivity) -> Result<(), CutError>
            + Send
            + 'static,
    ) -> String {
        let job = state.jobs.create(PACKAGE_JOB_KIND);
        let job_id = job.job_id.clone();
        let task_id = job_id.clone();
        let jobs = state.jobs.clone();
        state
            .jobs
            .spawn_limited(&job_id, PACKAGE_JOB_KIND, 1, async move {
                jobs.progress(
                    &task_id,
                    0.02,
                    Some("validating portable package destination".into()),
                );
                let (activity, activity_rx) = PackageActivity::channel();
                let bounded = await_bounded_package_work(
                    inactivity_timeout,
                    max_timeout,
                    activity_rx,
                    crate::dispatch::run_blocking_cancellable(
                        "project.package_create.timeout-test",
                        move |cancel| work(cancel, activity),
                    ),
                )
                .await;
                match bounded {
                    Ok(()) => jobs.finish(&task_id, json!({"status": "published"})),
                    Err(error) => jobs.fail(&task_id, error),
                }
            });
        job_id
    }

    async fn create_project_with_media_bytes(
        root: &Path,
        payload: &[u8],
    ) -> (AppState, PathBuf, PathBuf) {
        let state = AppState::new();
        let created = dispatch(
            &state,
            "project.create",
            json!({"name": "source", "dir": root.join("source.cutproj")}),
            actor(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        let source = root.join("clip.bin");
        fs::write(&source, payload).unwrap();
        let hash = format!("sha256:{:x}", Sha256::digest(payload));
        assert!(crate::project_copy_source::remember_local_source(
            &source, &hash
        ));
        {
            let mut guard = state.project.write().await;
            let store = guard.as_mut().unwrap();
            store
                .record_import(
                    Some("a1".into()),
                    Asset {
                        full_file_digest: None,
                        path: source.to_string_lossy().into_owned(),
                        hash,
                        probe: None,
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    actor(),
                    None,
                )
                .unwrap();
            store
                .apply(
                    "edit.insert",
                    json!({"asset": "a1", "track": "v1", "at_ms": 0, "src_range_ms": [0, 100], "ripple": false}),
                    actor(),
                    None,
                )
                .unwrap();
        }
        let destination = root.join("packages");
        fs::create_dir(&destination).unwrap();
        (state, source, destination)
    }

    async fn wait_for_empty_dir(dir: &Path) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if fs::read_dir(dir).unwrap().next().is_none() {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "temporary stage directory in {} was not cleaned up within 10 seconds",
                dir.display()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn slow_advancing_package_copy_completes_beyond_inactivity_limit() {
        let root = tempfile::tempdir().unwrap();
        let payload = vec![0x3c; 3 * 1024 * 1024];
        let (state, _source, destination) =
            create_project_with_media_bytes(root.path(), &payload).await;
        let _hook = transition_gate::install_package_watchdog_hook(
            transition_gate::PackageWatchdogTestHook::with_timeouts(
                "slow-folder",
                Duration::from_millis(1500),
                Duration::from_secs(30),
            )
            .with_step_delay(Duration::from_millis(120)),
        );
        let plan = dispatch(
            &state,
            "project.package_plan",
            json!({"destination": destination, "name": "slow-folder"}),
            actor(),
        )
        .await;
        assert!(plan.ok, "{:?}", plan.error);
        let plan_hash = plan.result.unwrap()["plan_hash"].clone();

        let created = dispatch(
            &state,
            "project.package_create",
            json!({"destination": destination, "name": "slow-folder", "plan_hash": plan_hash}),
            actor(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        let job = wait_for_job(&state, created.result.unwrap()["job_id"].as_str().unwrap()).await;
        assert_eq!(job.state, crate::jobs::JobState::Done, "{:?}", job.error);
        let copied_dir = destination.join("slow-folder.cutproj");
        let reopened = ProjectStore::open(&copied_dir).unwrap();
        let copied_media = copied_dir.join(&reopened.project.assets["a1"].path);
        assert_eq!(fs::read(copied_media).unwrap(), payload);
    }

    #[tokio::test]
    async fn slow_advancing_sendable_file_package_completes_beyond_inactivity_limit() {
        let root = tempfile::tempdir().unwrap();
        let payload = vec![0x4d; 3 * 1024 * 1024];
        let (state, _source, destination) =
            create_project_with_media_bytes(root.path(), &payload).await;
        let _hook = transition_gate::install_package_watchdog_hook(
            transition_gate::PackageWatchdogTestHook::with_timeouts(
                "slow-archive",
                Duration::from_millis(1500),
                Duration::from_secs(30),
            )
            .with_step_delay(Duration::from_millis(100)),
        );
        let plan = dispatch(
            &state,
            "project.package_plan",
            json!({"format": "file", "destination": destination, "name": "slow-archive"}),
            actor(),
        )
        .await;
        assert!(plan.ok, "{:?}", plan.error);
        let plan_hash = plan.result.unwrap()["plan_hash"].clone();

        let created = dispatch(
            &state,
            "project.package_create",
            json!({"format": "file", "destination": destination, "name": "slow-archive", "plan_hash": plan_hash}),
            actor(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        let job = wait_for_job(&state, created.result.unwrap()["job_id"].as_str().unwrap()).await;
        assert_eq!(job.state, crate::jobs::JobState::Done, "{:?}", job.error);
        assert!(destination.join("slow-archive.cutpackage").is_file());
    }

    #[tokio::test]
    async fn stalled_package_copy_stops_within_inactivity_limit_and_allows_retry() {
        let root = tempfile::tempdir().unwrap();
        let payload = b"stalled copy payload".to_vec();
        let (state, _source, destination) =
            create_project_with_media_bytes(root.path(), &payload).await;
        let (hook, release_stall) = transition_gate::PackageWatchdogTestHook::with_timeouts(
            "stalled-copy",
            Duration::from_millis(250),
            Duration::from_secs(30),
        )
        .with_stall();
        let stalled_started = hook.stalled_started.clone();
        let hook_guard = transition_gate::install_package_watchdog_hook(hook);

        let plan = dispatch(
            &state,
            "project.package_plan",
            json!({"destination": destination, "name": "stalled-copy"}),
            actor(),
        )
        .await;
        assert!(plan.ok, "{:?}", plan.error);
        let plan_hash = plan.result.unwrap()["plan_hash"].clone();

        let created = dispatch(
            &state,
            "project.package_create",
            json!({"destination": destination, "name": "stalled-copy", "plan_hash": plan_hash}),
            actor(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        let job_id = created.result.unwrap()["job_id"]
            .as_str()
            .unwrap()
            .to_owned();
        tokio::time::timeout(Duration::from_secs(5), stalled_started.notified())
            .await
            .expect("stalled worker did not enter stage");

        let started_wait = std::time::Instant::now();
        let terminal = wait_for_job(&state, &job_id).await;
        assert!(
            started_wait.elapsed() < Duration::from_secs(10),
            "stalled package copy should fail at inactivity limit, not overall max"
        );
        assert_eq!(terminal.state, crate::jobs::JobState::Failed);
        let error = terminal.error.as_ref().expect("timed-out job has error");
        assert_eq!(error.code, error_codes::JOB_FAILED);
        assert_eq!(error.message, "portable package timed out");
        assert_eq!(error.cause, "The package stopped making progress.");
        assert_eq!(
            error.suggested_action.as_deref(),
            Some("retry the package; if it persists, check the destination volume and available disk space")
        );
        assert!(!destination.join("stalled-copy.cutproj").exists());

        // Drop hook so retry runs at normal speed even before the old stalled worker unblocks.
        drop(hook_guard);
        let retry_plan = dispatch(
            &state,
            "project.package_plan",
            json!({"destination": destination, "name": "stalled-copy"}),
            actor(),
        )
        .await;
        assert!(retry_plan.ok, "{:?}", retry_plan.error);
        let retry_created = dispatch(
            &state,
            "project.package_create",
            json!({
                "destination": destination,
                "name": "stalled-copy",
                "plan_hash": retry_plan.result.unwrap()["plan_hash"],
            }),
            actor(),
        )
        .await;
        assert!(retry_created.ok, "{:?}", retry_created.error);
        let retry_job = wait_for_job(
            &state,
            retry_created.result.unwrap()["job_id"].as_str().unwrap(),
        )
        .await;
        assert_eq!(
            retry_job.state,
            crate::jobs::JobState::Done,
            "{:?}",
            retry_job.error
        );
        let _ = release_stall.send(());
        let copied_dir = destination.join("stalled-copy.cutproj");
        let reopened = ProjectStore::open(&copied_dir).unwrap();
        assert_eq!(
            fs::read(copied_dir.join(&reopened.project.assets["a1"].path)).unwrap(),
            payload
        );
    }

    #[tokio::test]
    async fn trickling_package_copy_stops_at_overall_maximum() {
        let root = tempfile::tempdir().unwrap();
        let payload = vec![0x5e; 10 * 1024 * 1024];
        let (state, _source, destination) =
            create_project_with_media_bytes(root.path(), &payload).await;
        let _hook = transition_gate::install_package_watchdog_hook(
            transition_gate::PackageWatchdogTestHook::with_timeouts(
                "trickle-max",
                Duration::from_millis(1200),
                Duration::from_millis(1500),
            )
            .with_step_delay(Duration::from_millis(110)),
        );
        let plan = dispatch(
            &state,
            "project.package_plan",
            json!({"destination": destination, "name": "trickle-max"}),
            actor(),
        )
        .await;
        assert!(plan.ok, "{:?}", plan.error);
        let plan_hash = plan.result.unwrap()["plan_hash"].clone();

        let created = dispatch(
            &state,
            "project.package_create",
            json!({"destination": destination, "name": "trickle-max", "plan_hash": plan_hash}),
            actor(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        let terminal =
            wait_for_job(&state, created.result.unwrap()["job_id"].as_str().unwrap()).await;
        assert_eq!(terminal.state, crate::jobs::JobState::Failed);
        let error = terminal.error.as_ref().expect("max-timeout job has error");
        assert_eq!(error.code, error_codes::JOB_FAILED);
        assert_eq!(error.message, "portable package timed out");
        assert_eq!(
            error.cause,
            "The package took longer than the maximum allowed time."
        );
        assert_eq!(
            error.suggested_action.as_deref(),
            Some("retry the package; if it persists, check the destination volume and available disk space")
        );
        assert!(!destination.join("trickle-max.cutproj").exists());
        wait_for_empty_dir(&destination).await;
    }

    #[tokio::test]
    async fn slow_advancing_package_copy_can_cancel_and_retry() {
        let root = tempfile::tempdir().unwrap();
        let payload = vec![0x7a; 4 * 1024 * 1024];
        let (state, _source, destination) =
            create_project_with_media_bytes(root.path(), &payload).await;
        let hook_guard = transition_gate::install_package_watchdog_hook(
            transition_gate::PackageWatchdogTestHook::with_timeouts(
                "cancel-retry",
                Duration::from_millis(2000),
                Duration::from_secs(30),
            )
            .with_step_delay(Duration::from_millis(80)),
        );
        let plan = dispatch(
            &state,
            "project.package_plan",
            json!({"destination": destination, "name": "cancel-retry"}),
            actor(),
        )
        .await;
        assert!(plan.ok, "{:?}", plan.error);
        let plan_hash = plan.result.unwrap()["plan_hash"].clone();

        let created = dispatch(
            &state,
            "project.package_create",
            json!({"destination": destination, "name": "cancel-retry", "plan_hash": plan_hash}),
            actor(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        let job_id = created.result.unwrap()["job_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let progress_deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let record = state.jobs.get(&job_id).expect("package job exists");
            if record.progress > 0.05 {
                break;
            }
            assert!(
                matches!(
                    record.state,
                    crate::jobs::JobState::Queued | crate::jobs::JobState::Running
                ),
                "unexpected terminal state {:?}: {:?}",
                record.state,
                record.error
            );
            assert!(
                std::time::Instant::now() < progress_deadline,
                "slow package copy did not report copy progress"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let cancelled = dispatch(&state, "jobs.cancel", json!({"job_id": job_id}), actor()).await;
        assert!(cancelled.ok, "{:?}", cancelled.error);
        assert_eq!(cancelled.result.unwrap()["cancelled"], json!(true));
        let status = dispatch(&state, "jobs.status", json!({"job_id": job_id}), actor()).await;
        assert!(status.ok, "{:?}", status.error);
        let record = status.result.unwrap();
        assert_eq!(record["state"], json!("failed"));
        assert_eq!(record["outcome"], json!("cancelled"));
        assert_eq!(record["outcome_reason"], json!("user_cancelled"));
        assert_eq!(record["error"]["code"], json!("job_cancelled"));
        wait_for_empty_dir(&destination).await;

        drop(hook_guard);
        let retry_plan = dispatch(
            &state,
            "project.package_plan",
            json!({"destination": destination, "name": "cancel-retry"}),
            actor(),
        )
        .await;
        assert!(retry_plan.ok, "{:?}", retry_plan.error);
        let retry_created = dispatch(
            &state,
            "project.package_create",
            json!({
                "destination": destination,
                "name": "cancel-retry",
                "plan_hash": retry_plan.result.unwrap()["plan_hash"],
            }),
            actor(),
        )
        .await;
        assert!(retry_created.ok, "{:?}", retry_created.error);
        let retry_job = wait_for_job(
            &state,
            retry_created.result.unwrap()["job_id"].as_str().unwrap(),
        )
        .await;
        assert_eq!(
            retry_job.state,
            crate::jobs::JobState::Done,
            "{:?}",
            retry_job.error
        );
        let copied_dir = destination.join("cancel-retry.cutproj");
        let reopened = ProjectStore::open(&copied_dir).unwrap();
        assert_eq!(
            fs::read(copied_dir.join(&reopened.project.assets["a1"].path)).unwrap(),
            payload
        );
    }

    #[tokio::test]
    async fn empty_project_packages_and_project_switch_cancels_slow_copy() {
        let root = tempfile::tempdir().unwrap();
        let state = AppState::new();
        let empty_dir = root.path().join("empty.cutproj");
        let other_dir = root.path().join("other.cutproj");
        for (name, dir) in [("other", &other_dir), ("empty", &empty_dir)] {
            let created = dispatch(
                &state,
                "project.create",
                json!({"name": name, "dir": dir}),
                actor(),
            )
            .await;
            assert!(created.ok, "{:?}", created.error);
        }
        let destination = root.path().join("packages");
        fs::create_dir(&destination).unwrap();
        let empty_plan = dispatch(
            &state,
            "project.package_plan",
            json!({"destination": destination, "name": "empty-copy"}),
            actor(),
        )
        .await;
        assert!(empty_plan.ok, "{:?}", empty_plan.error);
        let empty_create = dispatch(
            &state,
            "project.package_create",
            json!({
                "destination": destination,
                "name": "empty-copy",
                "plan_hash": empty_plan.result.unwrap()["plan_hash"],
            }),
            actor(),
        )
        .await;
        assert!(empty_create.ok, "{:?}", empty_create.error);
        let empty_job = wait_for_job(
            &state,
            empty_create.result.unwrap()["job_id"].as_str().unwrap(),
        )
        .await;
        assert_eq!(
            empty_job.state,
            crate::jobs::JobState::Done,
            "{:?}",
            empty_job.error
        );

        let payload = vec![0x6b; 4 * 1024 * 1024];
        let media = root.path().join("slow.bin");
        fs::write(&media, &payload).unwrap();
        let hash = format!("sha256:{:x}", Sha256::digest(&payload));
        assert!(crate::project_copy_source::remember_local_source(
            &media, &hash
        ));
        {
            let mut guard = state.project.write().await;
            let store = guard.as_mut().unwrap();
            store
                .record_import(
                    Some("a1".into()),
                    Asset {
                        full_file_digest: None,
                        path: media.to_string_lossy().into_owned(),
                        hash,
                        probe: None,
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    actor(),
                    None,
                )
                .unwrap();
            store
                .apply(
                    "edit.insert",
                    json!({"asset": "a1", "track": "v1", "at_ms": 0, "src_range_ms": [0, 100], "ripple": false}),
                    actor(),
                    None,
                )
                .unwrap();
        }
        let _hook = transition_gate::install_package_watchdog_hook(
            transition_gate::PackageWatchdogTestHook::with_timeouts(
                "switch-cancel",
                Duration::from_millis(2000),
                Duration::from_secs(30),
            )
            .with_step_delay(Duration::from_millis(80)),
        );
        let switch_destination = root.path().join("switch-packages");
        fs::create_dir(&switch_destination).unwrap();
        let slow_plan = dispatch(
            &state,
            "project.package_plan",
            json!({"destination": switch_destination, "name": "switch-cancel"}),
            actor(),
        )
        .await;
        assert!(slow_plan.ok, "{:?}", slow_plan.error);
        let slow_create = dispatch(
            &state,
            "project.package_create",
            json!({
                "destination": switch_destination,
                "name": "switch-cancel",
                "plan_hash": slow_plan.result.unwrap()["plan_hash"],
            }),
            actor(),
        )
        .await;
        assert!(slow_create.ok, "{:?}", slow_create.error);
        let slow_job_id = slow_create.result.unwrap()["job_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let progress_deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if state
                .jobs
                .get(&slow_job_id)
                .is_some_and(|r| r.progress > 0.05)
            {
                break;
            }
            assert!(std::time::Instant::now() < progress_deadline);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let refused = dispatch(&state, "project.open", json!({"path": other_dir}), actor()).await;
        assert!(!refused.ok);
        assert_eq!(refused.error.unwrap().code, "jobs_running");

        let switched = dispatch(
            &state,
            "project.open",
            json!({"path": other_dir, "cancel_running_jobs": true}),
            actor(),
        )
        .await;
        assert!(switched.ok, "{:?}", switched.error);
        assert!(state.jobs.list().is_empty());
        wait_for_empty_dir(&switch_destination).await;
    }

    #[test]
    fn package_hashing_fits_a_bounded_blocking_worker_stack() {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("fixture.bin");
        let bytes = vec![0x5a; 2 * 1024 * 1024];
        fs::write(&fixture, &bytes).unwrap();
        let expected = format!("{:x}", Sha256::digest(&bytes));

        let result = std::thread::Builder::new()
            .name("portable-package-bounded-stack".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let mut file = open_plain_regular(&fixture).unwrap();
                stream_sha256(&mut file, None).unwrap()
            })
            .unwrap()
            .join()
            .unwrap();

        assert_eq!(result, (bytes.len() as u64, expected));
    }

    /// A filesystem worker may remain blocked after cancellation. The job must
    /// still terminalize promptly, while the worker remains confined to its
    /// private stage, so later project close/create calls stay available.
    #[tokio::test]
    async fn package_deadline_keeps_runtime_live_while_worker_stops_later() {
        let root = tempfile::tempdir().unwrap();
        let state = AppState::new();
        let source = dispatch(
            &state,
            "project.create",
            json!({"name":"source", "dir":root.path().join("source.cutproj")} ),
            actor(),
        )
        .await;
        assert!(source.ok, "{:?}", source.error);

        let worker_stopped = Arc::new(AtomicBool::new(false));
        let worker_stopped_for_job = worker_stopped.clone();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let job_id = spawn_bounded_package_worker(
            &state,
            Duration::from_millis(20),
            Duration::from_secs(5),
            move |_cancel, _activity| {
                release_rx.recv().unwrap();
                worker_stopped_for_job.store(true, Ordering::SeqCst);
                Ok(())
            },
        );

        // The bounded Tokio-time poll proves prompt terminalization without a
        // host wall-clock assertion that becomes scheduler-sensitive when the
        // complete Windows suite runs many blocking tests in parallel.
        let terminal = wait_for_job(&state, &job_id).await;
        assert_eq!(terminal.state, crate::jobs::JobState::Failed);
        assert_eq!(
            terminal.error.as_ref().map(|error| error.code.as_str()),
            Some(error_codes::JOB_FAILED),
        );
        assert_eq!(
            terminal.error.as_ref().map(|error| error.message.as_str()),
            Some("portable package timed out"),
        );
        assert!(!worker_stopped.load(Ordering::SeqCst));

        let closed = dispatch(&state, "project.close", json!({}), actor()).await;
        assert!(closed.ok, "{:?}", closed.error);
        let next = dispatch(
            &state,
            "project.create",
            json!({"name":"next", "dir":root.path().join("next.cutproj")} ),
            actor(),
        )
        .await;
        assert!(next.ok, "{:?}", next.error);

        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            if worker_stopped.load(Ordering::SeqCst) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "detached package worker did not stop within 30 seconds after its test release"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    async fn packages_only_referenced_media_without_mutating_source_ops_or_cache() {
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().canonicalize().unwrap();
        let destination = root_path.join("packages");
        fs::create_dir(&destination).unwrap();
        let source = root_path.join("source.mov");
        let duplicate = root_path.join("duplicate.mov");
        fs::write(&source, b"portable package fixture").unwrap();
        fs::write(&duplicate, b"portable package fixture").unwrap();
        let source = source.canonicalize().unwrap();
        let duplicate = duplicate.canonicalize().unwrap();
        let source_hash = format!("sha256:{:x}", Sha256::digest(b"portable package fixture"));
        assert!(crate::project_copy_source::remember_local_source(
            &source,
            &source_hash,
        ));
        assert!(crate::project_copy_source::remember_local_source(
            &duplicate,
            &source_hash,
        ));
        let state = AppState::new();
        let created = dispatch(
            &state,
            "project.create",
            json!({"name":"source", "dir":root_path.join("source.cutproj")}),
            actor(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        let (source_dir, before_log, before_cache, revision) = {
            let mut guard = state.project.write().await;
            let store = guard.as_mut().unwrap();
            store
                .record_import(
                    Some("a1".into()),
                    Asset {
                        full_file_digest: None,
                        path: source.to_string_lossy().into_owned(),
                        hash: source_hash,
                        probe: Some(json!({"duration_ms": 100})),
                        transcript: Some("receipts/a1.words.json".into()),
                        perception: None,
                        proxy: Some("proxies/a1.mp4".into()),
                        filmstrip: None,
                    },
                    actor(),
                    None,
                )
                .unwrap();
            store
                .record_import(
                    Some("a2".into()),
                    Asset {
                        full_file_digest: None,
                        path: duplicate.to_string_lossy().into_owned(),
                        hash: format!("sha256:{:x}", Sha256::digest(b"portable package fixture")),
                        probe: None,
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    actor(),
                    None,
                )
                .unwrap();
            store
                .apply(
                    "edit.insert",
                    json!({"asset":"a1", "track":"v1", "at_ms":0, "src_range_ms":[0,100], "ripple":false}),
                    actor(),
                    None,
                )
                .unwrap();
            store
                .apply(
                    "edit.insert",
                    json!({"asset":"a2", "track":"v1", "at_ms":100, "src_range_ms":[0,100], "ripple":false}),
                    actor(),
                    None,
                )
                .unwrap();
            (
                store.dir.clone(),
                fs::read(store.dir.join("ops.jsonl")).unwrap(),
                fs::read(store.dir.join("project.json")).unwrap(),
                store.log.current_revision().unwrap().unwrap(),
            )
        };
        let planned = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination, "name":"packed"}),
            actor(),
        )
        .await;
        assert!(planned.ok, "{:?}", planned.error);
        let plan = planned.result.unwrap();
        assert_eq!(plan["plan"]["unique_media_count"], 1);
        assert_eq!(plan["plan"]["source_file_count"], 2);
        assert_eq!(
            plan["plan"]["assets"][0]["source_path"],
            source.to_string_lossy().as_ref()
        );
        assert_eq!(
            plan["plan"]["assets"][1]["source_path"],
            duplicate.to_string_lossy().as_ref()
        );
        let mut other_source = plan["plan"].clone();
        other_source["assets"][0]["source_path"] = json!(duplicate.to_string_lossy());
        assert_ne!(hash_json(&other_source).unwrap(), plan["plan_hash"]);
        let created = dispatch(
            &state,
            "project.package_create",
            json!({"destination":destination, "name":"packed", "plan_hash":plan["plan_hash"]}),
            actor(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        let job = wait_for_job(&state, created.result.unwrap()["job_id"].as_str().unwrap()).await;
        assert_eq!(job.state, crate::jobs::JobState::Done, "{:?}", job.error);
        let packed = destination.join("packed.cutproj");
        assert!(packed.join("package.manifest.json").is_file());
        assert!(!packed.join("proxies").exists());
        assert!(!packed.join("receipts").exists());
        let reopened = ProjectStore::open(&packed).unwrap();
        assert_eq!(reopened.project.assets.len(), 2);
        assert!(reopened.project.assets["a1"]
            .path
            .starts_with("media/sha256/"));
        assert_eq!(
            reopened.project.assets["a1"].path,
            reopened.project.assets["a2"].path
        );
        assert!(reopened.project.assets["a1"].proxy.is_none());
        assert!(!fs::read(packed.join("ops.jsonl"))
            .unwrap()
            .windows(source.to_string_lossy().len())
            .any(|chunk| chunk == source.to_string_lossy().as_bytes()));
        assert_eq!(fs::read(source_dir.join("ops.jsonl")).unwrap(), before_log);
        assert_eq!(
            fs::read(source_dir.join("project.json")).unwrap(),
            before_cache
        );
        let source_revision = state
            .project
            .read()
            .await
            .as_ref()
            .unwrap()
            .log
            .current_revision()
            .unwrap()
            .unwrap();
        assert_eq!(source_revision, revision);
    }

    #[tokio::test]
    async fn plan_reports_current_destination_collision_without_creating_a_job() {
        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("packages");
        fs::create_dir(&destination).unwrap();
        let state = AppState::new();
        assert!(
            dispatch(
                &state,
                "project.create",
                json!({"name":"source", "dir":root.path().join("source.cutproj")}),
                actor(),
            )
            .await
            .ok
        );

        let available = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination, "name":"packed"}),
            actor(),
        )
        .await;
        assert!(available.ok, "{:?}", available.error);
        assert_eq!(
            available.result.as_ref().unwrap()["plan"]["target_status"],
            "available"
        );

        fs::create_dir(destination.join("packed.cutproj")).unwrap();
        let occupied = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination, "name":"packed"}),
            actor(),
        )
        .await;
        assert!(occupied.ok, "{:?}", occupied.error);
        assert_eq!(
            occupied.result.as_ref().unwrap()["plan"]["target_status"],
            "occupied"
        );
        assert_ne!(
            available.result.unwrap()["plan_hash"],
            occupied.result.unwrap()["plan_hash"]
        );
        assert!(state.jobs.list().is_empty());
    }

    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn plan_refuses_source_path_that_cannot_be_shown_exactly() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("packages");
        fs::create_dir(&destination).unwrap();
        let target = root
            .path()
            .join(std::ffi::OsStr::from_bytes(b"hidden-\x80.mov"));
        let alias = root.path().join("alias.mov");
        fs::write(&target, b"media fixture").unwrap();
        symlink(&target, &alias).unwrap();
        let state = AppState::new();
        assert!(
            dispatch(
                &state,
                "project.create",
                json!({"name":"source", "dir":root.path().join("source.cutproj")}),
                actor(),
            )
            .await
            .ok
        );
        {
            let mut guard = state.project.write().await;
            let store = guard.as_mut().unwrap();
            store
                .record_import(
                    Some("a1".into()),
                    Asset {
                        full_file_digest: None,
                        path: alias.to_string_lossy().into_owned(),
                        hash: format!("sha256:{:x}", Sha256::digest(b"media fixture")),
                        probe: None,
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    actor(),
                    None,
                )
                .unwrap();
            store.apply(
                "edit.insert",
                json!({"asset":"a1", "track":"v1", "at_ms":0, "src_range_ms":[0,100], "ripple":false}),
                actor(),
                None,
            ).unwrap();
        }
        let planned = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination, "name":"packed"}),
            actor(),
        )
        .await;
        assert!(!planned.ok);
        assert_eq!(planned.error.unwrap().code, error_codes::INVALID_ARGS);
        assert!(state.jobs.list().is_empty());
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn plan_reports_a_dangling_destination_symlink_as_occupied_without_creating_a_job() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("packages");
        fs::create_dir(&destination).unwrap();
        let state = AppState::new();
        assert!(
            dispatch(
                &state,
                "project.create",
                json!({"name":"source", "dir":root.path().join("source.cutproj")}),
                actor(),
            )
            .await
            .ok
        );

        let target = destination.join("packed.cutproj");
        symlink(root.path().join("missing-package"), &target).unwrap();
        assert!(fs::symlink_metadata(&target)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(!target.exists(), "fixture must remain a dangling link");

        let plan = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination, "name":"packed"}),
            actor(),
        )
        .await;
        assert!(plan.ok, "{:?}", plan.error);
        assert_eq!(
            plan.result.as_ref().unwrap()["plan"]["target_status"],
            "occupied"
        );
        assert!(state.jobs.list().is_empty());
    }

    #[tokio::test]
    async fn rejects_a_stale_b5_receipt_before_creating_a_job() {
        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("packages");
        fs::create_dir(&destination).unwrap();
        let state = AppState::new();
        let created = dispatch(
            &state,
            "project.create",
            json!({"name":"source", "dir":root.path().join("source.cutproj")}),
            actor(),
        )
        .await;
        assert!(created.ok);
        let plan = dispatch(
            &state,
            "project.package_plan",
            json!({
                "destination":destination,
                "name":"packed",
                "b5_receipt": {"schema":B5_RECEIPT_SCHEMA, "immutable":true, "post_revision":"stale"}
            }),
            actor(),
        )
        .await;
        assert!(!plan.ok);
        assert_eq!(plan.error.unwrap().code, error_codes::CONFLICT);
        assert!(state.jobs.list().is_empty());
    }

    #[tokio::test]
    async fn consumes_the_committed_b5_receipt_instead_of_matching_media_again() {
        let root = tempfile::tempdir().unwrap();
        let recovery = root.path().join("recovery");
        let destination = root.path().join("packages");
        fs::create_dir(&recovery).unwrap();
        fs::create_dir(&destination).unwrap();
        let restored = recovery.join("restored.mov");
        fs::write(&restored, b"B5-to-B6 exact fixture").unwrap();
        let hash = format!("sha256:{:x}", Sha256::digest(b"B5-to-B6 exact fixture"));
        let state = AppState::new();
        let created = dispatch(
            &state,
            "project.create",
            json!({"name":"source", "dir":root.path().join("source.cutproj")}),
            actor(),
        )
        .await;
        assert!(created.ok);
        {
            let mut guard = state.project.write().await;
            let store = guard.as_mut().unwrap();
            store
                .record_import(
                    Some("a1".into()),
                    Asset {
                        full_file_digest: None,
                        path: root
                            .path()
                            .join("missing.mov")
                            .to_string_lossy()
                            .into_owned(),
                        hash,
                        probe: None,
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    actor(),
                    None,
                )
                .unwrap();
            store
                .apply(
                    "edit.insert",
                    json!({"asset":"a1", "track":"v1", "at_ms":0, "src_range_ms":[0,100], "ripple":false}),
                    actor(),
                    None,
                )
                .unwrap();
        }
        let preview = dispatch(
            &state,
            "media.relink_preview",
            json!({"root":recovery}),
            actor(),
        )
        .await;
        assert!(preview.ok, "{:?}", preview.error);
        let preview = preview.result.unwrap();
        let receipt = dispatch(
            &state,
            "media.relink_apply",
            json!({
                "root":recovery,
                "plan_hash":preview["plan_hash"],
                "accept":["a1"],
                "request_id":"b6-b5-receipt-001",
                "expected_revision":preview["project_revision"],
            }),
            actor(),
        )
        .await;
        assert!(receipt.ok, "{:?}", receipt.error);
        let receipt = receipt.result.unwrap();
        let missing = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination, "name":"packed"}),
            actor(),
        )
        .await;
        assert!(
            !missing.ok,
            "a current B5 relink must require its durable receipt"
        );
        assert_eq!(missing.error.unwrap().code, error_codes::CONFLICT);

        let mut tampered = receipt.clone();
        tampered["assets"][0]["chosen"]["path"] = json!("/tampered/restored.mov");
        let tampered_plan = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination, "name":"packed", "b5_receipt":tampered}),
            actor(),
        )
        .await;
        assert!(
            !tampered_plan.ok,
            "a B5 receipt cannot be substituted or edited"
        );
        assert_eq!(tampered_plan.error.unwrap().code, error_codes::CONFLICT);

        let source_dir = state.project.read().await.as_ref().unwrap().dir.clone();
        let reopened = ProjectStore::open(&source_dir).unwrap();
        *state.project.write().await = Some(reopened);
        let reopened_state = dispatch(&state, "project.state", json!({}), actor()).await;
        assert!(reopened_state.ok, "{:?}", reopened_state.error);
        let durable_receipt = reopened_state.result.unwrap()["portable_b5_receipt"].clone();
        assert_eq!(
            durable_receipt, receipt,
            "reopen must reconstruct the exact B5 receipt"
        );
        let planned = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination, "name":"packed", "b5_receipt":durable_receipt}),
            actor(),
        )
        .await;
        assert!(planned.ok, "{:?}", planned.error);
        assert!(planned.result.unwrap()["plan"]["b5_receipt_sha256"]
            .as_str()
            .is_some_and(is_exact_sha256));
    }

    #[tokio::test]
    async fn refuses_offline_referenced_media_before_creating_a_job() {
        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("packages");
        fs::create_dir(&destination).unwrap();
        let state = AppState::new();
        let created = dispatch(
            &state,
            "project.create",
            json!({"name":"source", "dir":root.path().join("source.cutproj")}),
            actor(),
        )
        .await;
        assert!(created.ok);
        {
            let mut guard = state.project.write().await;
            let store = guard.as_mut().unwrap();
            store
                .record_import(
                    Some("a1".into()),
                    Asset {
                        full_file_digest: None,
                        path: root
                            .path()
                            .join("offline.mov")
                            .to_string_lossy()
                            .into_owned(),
                        hash: format!("sha256:{}", "a".repeat(64)),
                        probe: None,
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    actor(),
                    None,
                )
                .unwrap();
            store
                .apply(
                    "edit.insert",
                    json!({"asset":"a1", "track":"v1", "at_ms":0, "src_range_ms":[0,100], "ripple":false}),
                    actor(),
                    None,
                )
                .unwrap();
        }
        let planned = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination, "name":"packed"}),
            actor(),
        )
        .await;
        assert!(!planned.ok);
        let error = planned.error.unwrap();
        assert_eq!(error.code, error_codes::NOT_FOUND);
        assert!(error.cause.contains("offline.mov"));
        assert!(error
            .suggested_action
            .as_deref()
            .is_some_and(
                |action| action.contains("Restore access to") && action.contains("offline.mov")
            ));
        assert!(state.jobs.list().is_empty());
        assert!(fs::read_dir(&destination).unwrap().next().is_none());
    }

    #[tokio::test]
    async fn cancellation_after_media_copy_removes_the_private_stage() {
        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("packages");
        fs::create_dir(&destination).unwrap();
        let source = root.path().join("source.mov");
        fs::write(&source, b"cancel after copy").unwrap();
        assert!(crate::project_copy_source::remember_local_source(
            &source,
            &format!("sha256:{:x}", Sha256::digest(b"cancel after copy")),
        ));
        let state = AppState::new();
        assert!(
            dispatch(
                &state,
                "project.create",
                json!({"name":"source", "dir":root.path().join("source.cutproj")}),
                actor(),
            )
            .await
            .ok
        );
        {
            let mut guard = state.project.write().await;
            let store = guard.as_mut().unwrap();
            store
                .record_import(
                    Some("a1".into()),
                    Asset {
                        full_file_digest: None,
                        path: source.to_string_lossy().into_owned(),
                        hash: format!("sha256:{:x}", Sha256::digest(b"cancel after copy")),
                        probe: None,
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    actor(),
                    None,
                )
                .unwrap();
            store
                .apply(
                    "edit.insert",
                    json!({"asset":"a1", "track":"v1", "at_ms":0, "src_range_ms":[0,100], "ripple":false}),
                    actor(),
                    None,
                )
                .unwrap();
        }
        let prepared = prepare(
            &state,
            destination.to_string_lossy().into_owned(),
            "packed".into(),
            None,
        )
        .await
        .unwrap();
        let cancellation = crate::jobs::JobCancellation::test_active();
        let progress_cancellation = cancellation.clone();
        let result = publish_package(
            prepared,
            &cancellation,
            move |progress, _| {
                if progress >= 0.75 {
                    progress_cancellation.request_cancel();
                }
            },
            |_, _| panic!("cancelled package must not reach publication"),
        );
        let error = match result {
            Ok(_) => panic!("cancelled package unexpectedly succeeded"),
            Err(error) => error,
        };
        assert_eq!(error.code, "job_cancelled");
        assert!(fs::read_dir(&destination).unwrap().next().is_none());
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn directory_publication_never_replaces_a_racing_destination() {
        let root = tempfile::tempdir().unwrap();
        let stage = root.path().join("stage.cutproj");
        let target = root.path().join("target.cutproj");
        fs::create_dir(&stage).unwrap();
        fs::write(stage.join("stage.txt"), b"stage").unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(target.join("existing.txt"), b"existing").unwrap();
        assert!(publish_new_directory(&stage, &target).is_err());
        assert!(stage.join("stage.txt").is_file());
        assert_eq!(fs::read(target.join("existing.txt")).unwrap(), b"existing");
    }

    #[test]
    fn cleanup_retains_a_stage_with_an_unexpected_entry() {
        let root = tempfile::tempdir().unwrap();
        let stage = root.path().join(".packed.package-test.stage");
        let package = stage.join("packed.cutproj");
        fs::create_dir(&stage).unwrap();
        fs::create_dir(&package).unwrap();
        fs::write(package.join("unexpected.txt"), b"do not delete").unwrap();
        cleanup_stage(&stage, "packed");
        assert!(stage.exists());
        assert!(package.join("unexpected.txt").is_file());
    }

    async fn package_state_with_one_asset(root: &Path, source: &Path, hash: String) -> AppState {
        let state = AppState::new();
        let created = dispatch(
            &state,
            "project.create",
            json!({"name":"source", "dir":root.join("source.cutproj")}),
            actor(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        {
            let mut guard = state.project.write().await;
            let store = guard.as_mut().unwrap();
            store
                .record_import(
                    Some("a1".into()),
                    Asset {
                        full_file_digest: None,
                        path: source.to_string_lossy().into_owned(),
                        hash,
                        probe: None,
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    actor(),
                    None,
                )
                .unwrap();
            store
                .apply(
                    "edit.insert",
                    json!({"asset":"a1", "track":"v1", "at_ms":0, "src_range_ms":[0,100], "ripple":false}),
                    actor(),
                    None,
                )
                .unwrap();
        }
        state
    }

    fn write_real_wav(path: &Path, sample: i16) {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 8_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec).unwrap();
        for _ in 0..8_000 {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();
    }

    fn test_state_key_path() -> PathBuf {
        use std::io::Write;
        let home = crate::userdata::shellx_cut_home().unwrap();
        fs::create_dir_all(&home).unwrap();
        let key = home.join("job-temporary-key");
        if !key.exists() {
            let mut staged = tempfile::Builder::new()
                .prefix(".job-temporary-key-test-")
                .tempfile_in(&home)
                .unwrap();
            let mut bytes = [0u8; 32];
            getrandom::fill(&mut bytes).unwrap();
            staged.write_all(b"shellx-cut-job-temp-key-v1\0").unwrap();
            staged.write_all(&bytes).unwrap();
            staged.as_file().sync_all().unwrap();
            match staged.persist_noclobber(&key) {
                Ok(_) => {}
                Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("test key could not be published: {}", error.error),
            }
        }
        key
    }

    async fn assert_package_source_refused(root: &Path, source: &Path, hash: String) {
        let destination = root.join("packages");
        fs::create_dir(&destination).unwrap();
        let state = package_state_with_one_asset(root, source, hash).await;
        let created = dispatch(
            &state,
            "project.package_create",
            json!({"destination":destination, "name":"copy", "plan_hash":format!("sha256:{}", "0".repeat(64))}),
            actor(),
        )
        .await;
        assert!(!created.ok);
        let error = created.error.unwrap();
        assert!(
            error
                .cause
                .contains(source.file_name().unwrap().to_str().unwrap()),
            "{error:?}"
        );
        assert!(
            error
                .suggested_action
                .as_deref()
                .is_some_and(|action| action.contains("import") || action.contains("Relink")),
            "{error:?}"
        );
        assert!(state.jobs.list().is_empty());
        let planned = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination, "name":"copy"}),
            actor(),
        )
        .await;
        assert!(!planned.ok);
        let error = planned.error.unwrap();
        assert!(
            error
                .cause
                .contains(source.file_name().unwrap().to_str().unwrap()),
            "{error:?}"
        );
        assert!(error.suggested_action.is_some(), "{error:?}");
        assert!(fs::read_dir(&destination).unwrap().next().is_none());
    }

    #[tokio::test]
    async fn private_state_key_cannot_be_a_package_source() {
        let root = tempfile::tempdir().unwrap();
        let key = test_state_key_path();
        assert_package_source_refused(root.path(), &key, format!("sha256:{}", "0".repeat(64)))
            .await;
    }

    #[tokio::test]
    async fn private_text_file_cannot_be_a_package_source() {
        let root = tempfile::tempdir().unwrap();
        let private = root.path().join("home/private-notes.txt");
        fs::create_dir(private.parent().unwrap()).unwrap();
        fs::write(&private, b"private notes outside the app state folder").unwrap();
        assert_package_source_refused(root.path(), &private, "sha256:unknown".into()).await;
    }

    #[test]
    fn copy_source_failures_name_the_file() {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("voice.wav");
        let error = open_plain_regular(&missing).unwrap_err();
        assert!(error.message.contains("voice.wav"), "{error:?}");
        assert!(error.suggested_action.is_some(), "{error:?}");
        let error = source_changed(&missing);
        assert!(error.message.contains("voice.wav"), "{error:?}");
        let error = name_source_error(error, &missing, Path::new("alias.wav"));
        assert!(error.message.starts_with("alias.wav"), "{error:?}");
        assert!(!error.message.contains("voice.wav"), "{error:?}");
        assert!(error.cause.contains("voice.wav"), "{error:?}");
        assert!(error.suggested_action.is_some(), "{error:?}");
    }

    #[tokio::test]
    async fn media_changed_after_import_cannot_be_a_package_source() {
        let root = tempfile::tempdir().unwrap();
        let media = root.path().join("voice.wav");
        write_real_wav(&media, 1000);
        let hash = cut_core::hash_file(&media).unwrap();
        assert!(crate::project_copy_source::remember_local_source(
            &media, &hash,
        ));
        write_real_wav(&media, 2000);
        assert_package_source_refused(root.path(), &media, hash).await;
    }

    #[tokio::test]
    async fn playable_media_with_wrong_import_hash_stays_out_of_copies() {
        // Same playable MP4 and wrong recorded hash as the page preview fixture.
        let root = tempfile::tempdir().unwrap();
        let media = root.path().join("clip.mp4");
        fs::write(&media, b"earlier clip bytes").unwrap();
        let earlier = cut_core::hash_file(&media).unwrap();
        assert!(crate::project_copy_source::remember_local_source(
            &media, &earlier
        ));
        fs::write(
            &media,
            include_bytes!("../../../assets/first-edit-sample.mp4"),
        )
        .unwrap();
        let state = package_state_with_one_asset(root.path(), &media, earlier).await;
        let destination = root.path().join("packages");
        fs::create_dir(&destination).unwrap();
        for (verb, args) in [
            ("library.add", json!({"asset":"a1", "copy":true})),
            (
                "project.package_plan",
                json!({"destination":destination, "name":"copy"}),
            ),
            (
                "project.package_create",
                json!({"destination":destination, "name":"copy", "plan_hash":format!("sha256:{}", "0".repeat(64))}),
            ),
        ] {
            let reply = dispatch(&state, verb, args, actor()).await;
            assert!(!reply.ok, "{verb} copied changed media");
            let error = reply.error.unwrap();
            assert!(error.message.contains("clip.mp4"), "{verb}: {error:?}");
            assert!(error.cause.contains("clip.mp4"), "{verb}: {error:?}");
            assert!(error.suggested_action.is_some(), "{verb}: {error:?}");
        }
        assert!(fs::read_dir(&destination).unwrap().next().is_none());
        assert!(state.jobs.list().is_empty());
    }

    #[tokio::test]
    async fn package_plan_refuses_playable_media_without_a_usable_hash() {
        let root = tempfile::tempdir().unwrap();
        let media = root.path().join("private-voice.wav");
        write_real_wav(&media, 1000);
        let destination = root.path().join("packages");
        fs::create_dir(&destination).unwrap();
        let state = package_state_with_one_asset(root.path(), &media, String::new()).await;
        let reply = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination,"name":"copy"}),
            actor(),
        )
        .await;
        assert!(
            !reply.ok,
            "a source without an import hash reached the plan"
        );
        let error = reply.error.unwrap();
        assert!(error.cause.contains("private-voice.wav"), "{error:?}");
        assert!(error.cause.contains("cannot be copied"), "{error:?}");
        assert!(
            error
                .suggested_action
                .as_deref()
                .is_some_and(|s| s.contains("Relink")),
            "{error:?}"
        );
        assert!(fs::read_dir(&destination).unwrap().next().is_none());
    }

    #[tokio::test]
    async fn package_create_refuses_playable_media_with_a_malformed_hash() {
        let root = tempfile::tempdir().unwrap();
        let media = root.path().join("private-voice.wav");
        write_real_wav(&media, 1000);
        let destination = root.path().join("packages");
        fs::create_dir(&destination).unwrap();
        let state = package_state_with_one_asset(root.path(), &media, "sha256:legacy".into()).await;
        let reply = dispatch(&state, "project.package_create", json!({"destination":destination,"name":"copy","plan_hash":format!("sha256:{}", "0".repeat(64))}), actor()).await;
        assert!(
            !reply.ok,
            "a source without an import hash started a package"
        );
        let error = reply.error.unwrap();
        assert!(error.cause.contains("private-voice.wav"), "{error:?}");
        assert!(error.cause.contains("cannot be copied"), "{error:?}");
        assert!(
            error
                .suggested_action
                .as_deref()
                .is_some_and(|s| s.contains("Relink")),
            "{error:?}"
        );
        assert!(state.jobs.list().is_empty());
        assert!(fs::read_dir(&destination).unwrap().next().is_none());
    }

    #[tokio::test]
    async fn library_copy_refuses_playable_project_media_without_a_usable_hash() {
        let root = tempfile::tempdir().unwrap();
        let media = root.path().join("private-voice.wav");
        write_real_wav(&media, 1000);
        let state = package_state_with_one_asset(root.path(), &media, "legacy".into()).await;
        let reply = dispatch(
            &state,
            "library.add",
            json!({"asset":"a1","copy":true}),
            actor(),
        )
        .await;
        assert!(
            !reply.ok,
            "a source without an import hash entered the Library"
        );
        let error = reply.error.unwrap();
        assert!(error.cause.contains("private-voice.wav"), "{error:?}");
        assert!(error.cause.contains("cannot be copied"), "{error:?}");
        assert!(
            error
                .suggested_action
                .as_deref()
                .is_some_and(|s| s.contains("Relink")),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn relinked_media_gets_a_usable_hash_and_packs_identical_bytes() {
        let root = tempfile::tempdir().unwrap();
        let media = root.path().join("voice.wav");
        write_real_wav(&media, 1000);
        let original = fs::read(&media).unwrap();
        let destination = root.path().join("packages");
        fs::create_dir(&destination).unwrap();
        let state = package_state_with_one_asset(root.path(), &media, "sha256:legacy".into()).await;
        let refused = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination,"name":"copy"}),
            actor(),
        )
        .await;
        assert!(!refused.ok, "an uncheckable import record cannot be copied");
        let relinked = dispatch(
            &state,
            "media.relink",
            json!({"asset":"a1","path":media}),
            actor(),
        )
        .await;
        assert!(relinked.ok, "{:?}", relinked.error);
        let current_hash = state.project.read().await.as_ref().unwrap().project.assets["a1"]
            .hash
            .clone();
        assert_eq!(current_hash, cut_core::hash_file(&media).unwrap());
        assert!(cut_core::store::is_exact_sha256(&current_hash));
        let library = dispatch(
            &state,
            "library.add",
            json!({"asset":"a1","copy":true}),
            actor(),
        )
        .await;
        assert!(library.ok, "{:?}", library.error);
        let blob = library.result.unwrap()["item"]["blob"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            fs::read(crate::userdata::library_blobs_dir().unwrap().join(blob)).unwrap(),
            original
        );
        let planned = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination, "name":"copy"}),
            actor(),
        )
        .await;
        assert!(planned.ok, "{:?}", planned.error);
        let plan = planned.result.unwrap();
        let package_path = plan["plan"]["assets"][0]["package_path"]
            .as_str()
            .unwrap()
            .to_owned();
        let created = dispatch(
            &state,
            "project.package_create",
            json!({"destination":destination, "name":"copy", "plan_hash":plan["plan_hash"]}),
            actor(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        let job = wait_for_job(&state, created.result.unwrap()["job_id"].as_str().unwrap()).await;
        assert_eq!(job.state, crate::jobs::JobState::Done, "{:?}", job.error);
        assert_eq!(
            fs::read(destination.join("copy.cutproj").join(package_path)).unwrap(),
            original
        );
    }

    fn sparse_sampled_mp4(path: &Path) {
        use std::io::{Seek, SeekFrom, Write};
        let mut file = fs::File::create(path).unwrap();
        file.write_all(include_bytes!("../../../assets/first-edit-sample.mp4"))
            .unwrap();
        file.set_len(256 * 1024 * 1024 + 1).unwrap();
        file.seek(SeekFrom::End(-16)).unwrap();
        file.write_all(b"same sample tail").unwrap();
    }

    #[tokio::test]
    async fn sampled_external_media_with_a_private_middle_cannot_enter_copies() {
        use std::io::{Seek, SeekFrom, Write};
        let root = tempfile::tempdir().unwrap();
        let media = root.path().join("outside.mp4");
        sparse_sampled_mp4(&media);
        let sampled = cut_core::hash_file(&media).unwrap();
        assert!(sampled.starts_with("sha256s:"));
        let mut file = fs::OpenOptions::new().write(true).open(&media).unwrap();
        file.seek(SeekFrom::Start(128 * 1024 * 1024)).unwrap();
        file.write_all(b"private middle differs").unwrap();
        assert_eq!(cut_core::hash_file(&media).unwrap(), sampled);
        let state = package_state_with_one_asset(root.path(), &media, sampled).await;
        let destination = root.path().join("packages");
        fs::create_dir(&destination).unwrap();
        for (verb, args) in [
            (
                "project.package_plan",
                json!({"destination":destination,"name":"copy"}),
            ),
            (
                "project.package_create",
                json!({"destination":destination,"name":"copy","plan_hash":format!("sha256:{}", "0".repeat(64))}),
            ),
            ("library.add", json!({"asset":"a1","copy":true})),
        ] {
            let reply = dispatch(&state, verb, args, actor()).await;
            assert!(
                !reply.ok,
                "{verb} admitted an unattested sampled outside file"
            );
            assert!(reply.error.unwrap().suggested_action.is_some());
        }
        assert!(state.jobs.list().is_empty());
        assert!(fs::read_dir(destination).unwrap().next().is_none());
    }

    #[tokio::test]
    async fn own_project_media_needs_a_receipt_before_copying() {
        let root = tempfile::tempdir().unwrap();
        let project_dir = root.path().join("source.cutproj");
        let media = project_dir.join("own.wav");
        let state = package_state_with_one_asset(root.path(), &media, String::new()).await;
        write_real_wav(&media, 123);
        let destination = root.path().join("packages");
        fs::create_dir(&destination).unwrap();
        let preview_args = json!({"destination":destination,"name":"copy"});
        let refused = dispatch(
            &state,
            "project.package_plan",
            preview_args.clone(),
            actor(),
        )
        .await;
        assert!(
            !refused.ok,
            "project location cannot replace the media receipt"
        );
        let refused = dispatch(
            &state,
            "library.add",
            json!({"asset":"a1","copy":true}),
            actor(),
        )
        .await;
        assert!(!refused.ok, "the Library requires the same receipt");
        let relink = dispatch(
            &state,
            "media.relink",
            json!({"asset":"a1","path":media}),
            actor(),
        )
        .await;
        assert!(relink.ok, "{:?}", relink.error);
        let planned = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination,"name":"copy"}),
            actor(),
        )
        .await;
        assert!(
            planned.ok,
            "own project file should be allowed: {:?}",
            planned.error
        );
        let plan = planned.result.unwrap();
        let library = dispatch(
            &state,
            "library.add",
            json!({"asset":"a1","copy":true}),
            actor(),
        )
        .await;
        assert!(
            library.ok,
            "own project file should enter Library: {:?}",
            library.error
        );
        let created = dispatch(
            &state,
            "project.package_create",
            json!({"destination":destination,"name":"copy","plan_hash":plan["plan_hash"]}),
            actor(),
        )
        .await;
        assert!(
            created.ok,
            "own project file should pack: {:?}",
            created.error
        );
        let job = wait_for_job(&state, created.result.unwrap()["job_id"].as_str().unwrap()).await;
        assert_eq!(job.state, crate::jobs::JobState::Done, "{:?}", job.error);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn project_symlink_to_outside_media_does_not_count_as_own_file() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let external = root.path().join("outside.wav");
        write_real_wav(&external, 123);
        let project_dir = root.path().join("source.cutproj");
        let link = project_dir.join("linked.wav");
        let state = package_state_with_one_asset(root.path(), &link, String::new()).await;
        symlink(&external, &link).unwrap();
        let destination = root.path().join("packages");
        fs::create_dir(&destination).unwrap();
        for (verb, args) in [
            (
                "project.package_plan",
                json!({"destination":destination,"name":"copy"}),
            ),
            ("library.add", json!({"asset":"a1","copy":true})),
        ] {
            assert!(
                !dispatch(&state, verb, args, actor()).await.ok,
                "{verb} followed a link out of the project"
            );
        }
    }

    #[tokio::test]
    async fn live_relink_checks_a_large_file_for_package_and_library() {
        use std::io::{Read, Seek, SeekFrom};
        let root = tempfile::tempdir().unwrap();
        let media = root.path().join("outside.mp4");
        sparse_sampled_mp4(&media);
        let sampled = cut_core::hash_file(&media).unwrap();
        let state = package_state_with_one_asset(root.path(), &media, sampled).await;
        let destination = root.path().join("packages");
        fs::create_dir(&destination).unwrap();
        let refused = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination,"name":"copy"}),
            actor(),
        )
        .await;
        assert!(
            !refused.ok,
            "a replayed sampled identity is not a live import"
        );

        let relinked = dispatch(
            &state,
            "media.relink",
            json!({"asset":"a1","path":media}),
            actor(),
        )
        .await;
        assert!(relinked.ok, "live relink failed: {:?}", relinked.error);
        let checked = wait_for_job(
            &state,
            relinked.result.unwrap()["digest_job_id"].as_str().unwrap(),
        )
        .await;
        assert_eq!(
            checked.state,
            crate::jobs::JobState::Done,
            "{:?}",
            checked.error
        );
        let planned = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination,"name":"copy"}),
            actor(),
        )
        .await;
        assert!(
            planned.ok,
            "checked outside media should pack: {:?}",
            planned.error
        );
        let plan = planned.result.unwrap();
        let package_path = plan["plan"]["assets"][0]["package_path"]
            .as_str()
            .unwrap()
            .to_owned();
        let library = dispatch(
            &state,
            "library.add",
            json!({"asset":"a1","copy":true}),
            actor(),
        )
        .await;
        assert!(
            library.ok,
            "checked outside media should enter Library: {:?}",
            library.error
        );
        let blob = library.result.unwrap()["item"]["blob"]
            .as_str()
            .unwrap()
            .to_owned();
        let created = dispatch(
            &state,
            "project.package_create",
            json!({"destination":destination,"name":"copy","plan_hash":plan["plan_hash"]}),
            actor(),
        )
        .await;
        assert!(
            created.ok,
            "checked outside media should package: {:?}",
            created.error
        );
        let job_id = created.result.unwrap()["job_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let job = tokio::time::timeout(Duration::from_secs(120), async {
            loop {
                let record = state.jobs.get(&job_id).expect("large package job exists");
                if matches!(
                    record.state,
                    crate::jobs::JobState::Done | crate::jobs::JobState::Failed
                ) {
                    break record;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("large portable package job did not finish");
        assert_eq!(job.state, crate::jobs::JobState::Done, "{:?}", job.error);

        // Check the private middle, which the recorded sampled identity omits.
        let mut middle = [0u8; 32];
        let mut source = fs::File::open(&media).unwrap();
        source.seek(SeekFrom::Start(128 * 1024 * 1024)).unwrap();
        source.read_exact(&mut middle).unwrap();
        for copied in [
            destination.join("copy.cutproj").join(package_path),
            crate::userdata::library_blobs_dir().unwrap().join(blob),
        ] {
            assert_eq!(
                fs::metadata(&copied).unwrap().len(),
                fs::metadata(&media).unwrap().len()
            );
            let mut file = fs::File::open(copied).unwrap();
            file.seek(SeekFrom::Start(128 * 1024 * 1024)).unwrap();
            let mut copied_middle = [0u8; 32];
            file.read_exact(&mut copied_middle).unwrap();
            assert_eq!(copied_middle, middle);
        }
    }

    #[tokio::test]
    async fn cancel_during_publish_lock_wait_publishes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().canonicalize().unwrap();
        let destination = root_path.join("packages");
        fs::create_dir(&destination).unwrap();
        let source = root_path.join("source.bin");
        let payload_bytes = b"cancel-during-lock-wait-fixture";
        fs::write(&source, payload_bytes).unwrap();
        let source = source.canonicalize().unwrap();
        let source_hash = format!("sha256:{:x}", Sha256::digest(payload_bytes));
        assert!(crate::project_copy_source::remember_local_source(
            &source,
            &source_hash,
        ));

        let state = AppState::new();
        let created = dispatch(
            &state,
            "project.create",
            json!({"name": "source", "dir": root_path.join("source.cutproj")}),
            actor(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        {
            let mut guard = state.project.write().await;
            let store = guard.as_mut().unwrap();
            store
                .record_import(
                    Some("a1".into()),
                    Asset {
                        full_file_digest: None,
                        path: source.to_string_lossy().into_owned(),
                        hash: source_hash,
                        probe: None,
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    actor(),
                    None,
                )
                .unwrap();
            store
                .apply(
                    "edit.insert",
                    json!({"asset": "a1", "track": "v1", "at_ms": 0, "src_range_ms": [0, 100], "ripple": false}),
                    actor(),
                    None,
                )
                .unwrap();
        }

        let plan_reply = dispatch(
            &state,
            "project.package_plan",
            json!({"destination": &destination, "name": "cancel-lock-wait"}),
            actor(),
        )
        .await;
        assert!(plan_reply.ok, "{:?}", plan_reply.error);
        let plan = plan_reply.result.unwrap();
        // Allow real staging I/O to finish before the held project lock trips the watchdog.
        let (watchdog_hook, stall_tx) = transition_gate::PackageWatchdogTestHook::with_timeouts(
            "cancel-lock-wait",
            PACKAGE_INACTIVITY_TIMEOUT,
            PACKAGE_MAX_TIMEOUT,
        )
        .with_stall();
        let stalled_started = watchdog_hook.stalled_started.clone();
        let _watchdog_guard = transition_gate::install_package_watchdog_hook(watchdog_hook);

        let target = destination.join("cancel-lock-wait.cutproj");
        let lock_hook = transition_gate::PublishLockWaitHook::new(&target);
        let entering_lock_wait = lock_hook.entering_lock_wait.clone();
        let finished_publish = lock_hook.finished.clone();
        let _lock_guard = transition_gate::install_publish_lock_wait_hook(lock_hook);

        let create_reply = dispatch(
            &state,
            "project.package_create",
            json!({
                "destination": &destination,
                "name": "cancel-lock-wait",
                "plan_hash": plan["plan_hash"],
            }),
            actor(),
        )
        .await;
        assert!(create_reply.ok, "{:?}", create_reply.error);
        let job_id = create_reply.result.unwrap()["job_id"]
            .as_str()
            .unwrap()
            .to_owned();

        tokio::time::timeout(Duration::from_secs(5), stalled_started.notified())
            .await
            .expect("package worker reached pre-copy stall");
        let write_guard = state.project.write().await;
        stall_tx.send(()).unwrap();

        tokio::time::timeout(Duration::from_secs(10), entering_lock_wait.notified())
            .await
            .expect("package worker reached publish project lock wait");

        let terminal = wait_for_job(&state, &job_id).await;
        assert_eq!(terminal.state, crate::jobs::JobState::Failed);
        assert_eq!(
            terminal.error.as_ref().map(|error| error.message.as_str()),
            Some("portable package timed out"),
        );

        drop(write_guard);
        tokio::time::timeout(Duration::from_secs(10), finished_publish.notified())
            .await
            .expect("detached package worker finished after lock release");

        assert!(
            !target.exists(),
            "cancelled package must not publish after project lock wait"
        );
        wait_for_empty_dir(&destination).await;
    }

    #[tokio::test]
    async fn cancel_during_file_package_publish_lock_wait_publishes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().canonicalize().unwrap();
        let destination = root_path.join("packages");
        fs::create_dir(&destination).unwrap();
        let source = root_path.join("source.bin");
        let payload_bytes = b"cancel-file-package-during-lock-wait";
        fs::write(&source, payload_bytes).unwrap();
        let source = source.canonicalize().unwrap();
        let source_hash = format!("sha256:{:x}", Sha256::digest(payload_bytes));
        assert!(crate::project_copy_source::remember_local_source(
            &source,
            &source_hash,
        ));

        let state = AppState::new();
        let created = dispatch(
            &state,
            "project.create",
            json!({"name": "source", "dir": root_path.join("source.cutproj")}),
            actor(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        {
            let mut guard = state.project.write().await;
            let store = guard.as_mut().unwrap();
            store
                .record_import(
                    Some("a1".into()),
                    Asset {
                        full_file_digest: None,
                        path: source.to_string_lossy().into_owned(),
                        hash: source_hash,
                        probe: None,
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    actor(),
                    None,
                )
                .unwrap();
            store
                .apply(
                    "edit.insert",
                    json!({"asset": "a1", "track": "v1", "at_ms": 0, "src_range_ms": [0, 100], "ripple": false}),
                    actor(),
                    None,
                )
                .unwrap();
        }

        let plan_reply = dispatch(
            &state,
            "project.package_plan",
            json!({"format": "file", "destination": &destination, "name": "cancel-file-lock-wait"}),
            actor(),
        )
        .await;
        assert!(plan_reply.ok, "{:?}", plan_reply.error);
        let plan = plan_reply.result.unwrap();
        // Allow real staging I/O to finish before the held project lock trips the watchdog.
        let (watchdog_hook, stall_tx) = transition_gate::PackageWatchdogTestHook::with_timeouts(
            "cancel-file-lock-wait",
            PACKAGE_INACTIVITY_TIMEOUT,
            PACKAGE_MAX_TIMEOUT,
        )
        .with_stall();
        let stalled_started = watchdog_hook.stalled_started.clone();
        let _watchdog_guard = transition_gate::install_package_watchdog_hook(watchdog_hook);

        let target = destination.join("cancel-file-lock-wait.cutpackage");
        let lock_hook = transition_gate::PublishLockWaitHook::new(&target);
        let entering_lock_wait = lock_hook.entering_lock_wait.clone();
        let finished_publish = lock_hook.finished.clone();
        let _lock_guard = transition_gate::install_publish_lock_wait_hook(lock_hook);

        let create_reply = dispatch(
            &state,
            "project.package_create",
            json!({
                "format": "file",
                "destination": &destination,
                "name": "cancel-file-lock-wait",
                "plan_hash": plan["plan_hash"],
            }),
            actor(),
        )
        .await;
        assert!(create_reply.ok, "{:?}", create_reply.error);
        let job_id = create_reply.result.unwrap()["job_id"]
            .as_str()
            .unwrap()
            .to_owned();

        tokio::time::timeout(Duration::from_secs(5), stalled_started.notified())
            .await
            .expect("package worker reached pre-copy stall");
        let write_guard = state.project.write().await;
        stall_tx.send(()).unwrap();

        tokio::time::timeout(Duration::from_secs(10), entering_lock_wait.notified())
            .await
            .expect("package worker reached publish project lock wait");

        let terminal = wait_for_job(&state, &job_id).await;
        assert_eq!(terminal.state, crate::jobs::JobState::Failed);
        assert_eq!(
            terminal.error.as_ref().map(|error| error.message.as_str()),
            Some("portable package timed out"),
        );

        drop(write_guard);
        tokio::time::timeout(Duration::from_secs(10), finished_publish.notified())
            .await
            .expect("detached package worker finished after lock release");

        assert!(
            !target.exists(),
            "cancelled file package must not publish after project lock wait"
        );
        wait_for_empty_dir(&destination).await;
    }
}

#[cfg(test)]
mod sendable_package_tests {
    use super::*;
    use crate::dispatch::dispatch;
    include!("overlay_tests.rs");
    #[tokio::test]
    async fn coordinator_rule_project_media_requires_a_local_choice() {
        let root = tempfile::tempdir().unwrap();
        let state = AppState::new();
        let working = root.path().join("working.cutproj");
        payload(
            &state,
            "project.create",
            json!({"name":"working", "dir":working}),
        )
        .await;
        let source = root.path().join("sample.mp4");
        fs::write(
            &source,
            include_bytes!("../../../assets/first-edit-sample.mp4"),
        )
        .unwrap();
        let hash = cut_core::hash_file(&source).unwrap();
        {
            let mut active = state.project.write().await;
            let store = active.as_mut().unwrap();
            store
                .record_import(
                    Some("a1".into()),
                    serde_json::from_value(json!({
                        "path":source, "hash":hash
                    }))
                    .unwrap(),
                    Actor::system(),
                    None,
                )
                .unwrap();
            store.apply("edit.insert", json!({"asset":"a1","track":"v1","at_ms":0,"src_range_ms":[0,1000],"ripple":false}), Actor::system(), None).unwrap();
        }
        let preview = dispatch(
            &state,
            "project.package_plan",
            json!({
                "format":"file", "destination":root.path(), "name":"copy"
            }),
            Actor::system(),
        )
        .await;
        assert!(!preview.ok, "an external source needs a live local choice");
        for (verb, args) in [
            (
                "project.package_plan",
                json!({"destination":root.path(),"name":"copy"}),
            ),
            (
                "project.package_create",
                json!({"destination":root.path(),"name":"copy","plan_hash":format!("sha256:{}", "a".repeat(64))}),
            ),
            ("library.add", json!({"asset":"a1","copy":true})),
            ("library.add", json!({"path":source,"copy":false})),
        ] {
            let error = dispatch(&state, verb, args, Actor::system())
                .await
                .error
                .unwrap();
            assert_eq!(error.message, "This media was not chosen on this computer.");
            assert_eq!(
                error.suggested_action.as_deref(),
                Some("Relink or import the media, then try again.")
            );
        }
        assert!(!root.path().join("copy.cutproj").exists());
        payload(&state, "media.import", json!({"path":source,"proxy":false})).await;
        let preview = payload(
            &state,
            "project.package_plan",
            json!({
                "format":"file","destination":root.path(),"name":"copy"
            }),
        )
        .await;
        let create = payload(&state, "project.package_create", json!({
            "format":"file","destination":root.path(),"name":"copy","plan_hash":preview["plan_hash"]
        })).await;
        assert_eq!(
            terminal(&state, &create["job_id"]).await.state,
            crate::jobs::JobState::Done
        );
    }

    async fn payload(state: &AppState, verb: &str, args: Value) -> Value {
        let reply = dispatch(state, verb, args, Actor::system()).await;
        assert!(reply.ok, "{verb}: {:?}", reply.error);
        reply.result.unwrap()
    }

    async fn terminal(state: &AppState, job_id: &Value) -> crate::jobs::JobRecord {
        let job_id = job_id.as_str().unwrap();
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let record = state.jobs.get(job_id).unwrap();
                if matches!(
                    record.state,
                    crate::jobs::JobState::Done | crate::jobs::JobState::Failed
                ) {
                    return record;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("project package job finished")
    }

    #[tokio::test]
    async fn sendable_package_round_trips_verified_used_media() {
        let root = tempfile::tempdir().unwrap();
        let state = AppState::new();
        let working = root.path().join("working.cutproj");
        payload(
            &state,
            "project.create",
            json!({"name":"working", "dir":working}),
        )
        .await;
        let source = root.path().join("linked.mp4");
        let bytes = b"linked clip bytes";
        fs::write(&source, bytes).unwrap();
        assert!(crate::project_copy_source::remember_local_source(
            &source,
            &format!("sha256:{:x}", Sha256::digest(bytes)),
        ));
        {
            let mut active = state.project.write().await;
            let store = active.as_mut().unwrap();
            store
                .record_import(
                    Some("a1".into()),
                    serde_json::from_value(json!({
                        "path":source, "hash":format!("sha256:{:x}", Sha256::digest(bytes))
                    }))
                    .unwrap(),
                    Actor::system(),
                    None,
                )
                .unwrap();
            store.apply("edit.insert", json!({"asset":"a1","track":"v1","at_ms":0,"src_range_ms":[0,1000],"ripple":false}), Actor::system(), None).unwrap();
        }
        let source_history = fs::read(working.join("ops.jsonl")).unwrap();
        let target = root.path().join("sendable.cutpackage");
        let preview = payload(
            &state,
            "project.package_plan",
            json!({
                "format":"file", "destination":root.path(), "name":"sendable"
            }),
        )
        .await;
        assert_eq!(
            preview["plan"]["target"],
            json!(root
                .path()
                .canonicalize()
                .unwrap()
                .join("sendable.cutpackage"))
        );
        assert!(
            preview["plan"]["estimated_required_bytes"]
                .as_u64()
                .unwrap()
                >= bytes.len() as u64
        );
        let export = payload(&state, "project.package_create", json!({
            "format":"file", "destination":root.path(), "name":"sendable", "plan_hash":preview["plan_hash"]
        })).await;
        let saved = terminal(&state, &export["job_id"]).await;
        assert_eq!(
            saved.state,
            crate::jobs::JobState::Done,
            "{:?}",
            saved.error
        );
        assert!(target.is_file());
        assert_eq!(fs::read(working.join("ops.jsonl")).unwrap(), source_history);
        assert!(!root.path().join("sendable.cutproj").exists());
        fs::remove_file(source).unwrap();

        let received = AppState::new();
        let imported = payload(
            &received,
            "project.package_unpack",
            json!({
                "path":target, "destination":root.path(), "name":"received"
            }),
        )
        .await;
        let unpacked = terminal(&received, &imported["job_id"]).await;
        assert_eq!(
            unpacked.state,
            crate::jobs::JobState::Done,
            "{:?}",
            unpacked.error
        );
        assert!(received.project.read().await.is_none());
        let opened = payload(
            &received,
            "project.open",
            json!({"path":unpacked.result.unwrap()["destination"]}),
        )
        .await;
        let relative = opened["project"]["assets"]["a1"]["path"].as_str().unwrap();
        assert_eq!(
            fs::read(root.path().join("received.cutproj").join(relative)).unwrap(),
            bytes
        );
        assert_eq!(
            opened["project"]["tracks"][0]["clips"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        let occupied = root.path().join("occupied.cutproj");
        fs::create_dir(&occupied).unwrap();
        let keep = occupied.join("existing.txt");
        fs::write(&keep, b"existing work").unwrap();
        let refused = dispatch(
            &received,
            "project.package_unpack",
            json!({"path":target,"destination":root.path(),"name":"occupied"}),
            Actor::system(),
        )
        .await;
        assert_eq!(
            refused.error.unwrap().message,
            "An item with that name already exists."
        );
        assert_eq!(fs::read(&keep).unwrap(), b"existing work");

        let original = fs::read(&target).unwrap();
        let mut damaged = original.clone();
        *damaged.last_mut().unwrap() ^= 1;
        let damaged_path = root.path().join("damaged.cutpackage");
        fs::write(&damaged_path, damaged).unwrap();
        let import = payload(
            &received,
            "project.package_unpack",
            json!({
                "path":damaged_path, "destination":root.path(), "name":"damaged"
            }),
        )
        .await;
        let bad = terminal(&received, &import["job_id"]).await;
        assert_eq!(bad.state, crate::jobs::JobState::Failed);
        assert_eq!(
            bad.error.unwrap().message,
            "Cut could not verify the project package."
        );
        assert!(!root.path().join("damaged.cutproj").exists());
        assert!(fs::read_dir(root.path()).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".cut-unpack-")
        }));
        assert_eq!(fs::read(&target).unwrap(), original);
    }

    #[test]
    fn refuses_when_the_destination_cannot_fit_a_project_package() {
        let root = tempfile::tempdir().unwrap();
        let error = require_space(root.path(), u64::MAX).unwrap_err();
        assert_eq!(
            error.message,
            "There is not enough free space for this project package."
        );
        assert!(fs::read_dir(root.path()).unwrap().next().is_none());
    }
}
