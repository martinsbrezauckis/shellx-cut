// Recording editing inputs use the same source admission and copy path as media.
const MAX_RECORDING_PLAN_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RECORDING_EVENTS_BYTES: u64 = 64 * 1024 * 1024;
const TYPED_KEYS_NOT_CARRIED: &str =
    "Typed keys recorded with this take are not included in packages.";

#[derive(Debug, Clone, Serialize)]
struct RecordingNotCarried {
    take: String,
    reason: String,
}

fn recording_tree_is_plain(root: &Path) -> bool {
    fs::symlink_metadata(root).is_ok_and(|m| is_plain_dir(&m))
        && fs::read_dir(root).is_ok_and(|entries| {
            entries.into_iter().all(|entry| {
                entry.is_ok_and(|entry| {
                    fs::symlink_metadata(entry.path()).is_ok_and(|m| {
                        is_plain_regular(&m)
                            || (is_plain_dir(&m) && recording_tree_is_plain(&entry.path()))
                    })
                })
            })
        })
}

fn recording_member_path(folder: &str, relative: &Path) -> Result<String, CutError> {
    let raw = relative.to_str().ok_or_else(|| source_changed(relative))?;
    if raw.contains(['\\', ':'])
        || raw
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(source_changed(relative));
    }
    let components = relative
        .components()
        .map(|component| match component {
            Component::Normal(name) => {
                let text = name.to_str().ok_or_else(|| source_changed(relative))?;
                if text.is_empty() || text.contains(['/', '\\', ':']) {
                    return Err(source_changed(relative));
                }
                Ok(text)
            }
            _ => Err(source_changed(relative)),
        })
        .collect::<Result<Vec<_>, _>>()?;
    if components.is_empty() {
        return Err(source_changed(relative));
    }
    let path = format!("cache/screen_record/{folder}/{}", components.join("/"));
    if !is_manifest_member_path(&path) {
        return Err(source_changed(relative));
    }
    Ok(path)
}

fn recording_member_digest<'a>(
    take: &'a cut_core::recording::RecordingTake,
    value: &str,
    candidate: &Path,
    project_root: &Path,
) -> Option<&'a String> {
    let relative = candidate
        .strip_prefix(project_root)
        .ok()
        .map(|path| path.to_string_lossy().replace('\\', "/"));
    let digests = &take.member_sha256;
    let expected = digests
        .get(value)
        .or_else(|| digests.get(candidate.to_string_lossy().as_ref()))
        .or_else(|| relative.as_deref().and_then(|path| digests.get(path)));
    #[cfg(windows)]
    let expected = expected.or_else(|| {
        let candidate = crate::screen_record::strip_verbatim_prefix(candidate);
        digests.iter().find_map(|(path, digest)| {
            let path = crate::screen_record::strip_verbatim_prefix(Path::new(path));
            (path == candidate).then_some(digest)
        })
    });
    expected
}

fn named_recording_file(
    root: &Path,
    take: &cut_core::recording::RecordingTake,
    value: &str,
    member: String,
    label: &str,
) -> Result<PackageSourceFile, String> {
    if !is_manifest_member_path(&member) {
        return Err(format!("{label} has an unsafe name"));
    }
    let path = source_path(root, value);
    let metadata =
        fs::symlink_metadata(&path).map_err(|_| format!("{label} is missing or cannot be read"))?;
    if !is_plain_regular(&metadata) {
        return Err(format!("{label} is not a plain file"));
    }
    let candidate = path
        .canonicalize()
        .map_err(|_| format!("{label} is missing or cannot be read"))?;
    let project_root = root
        .canonicalize()
        .map_err(|_| "project folder cannot be read".to_string())?;
    if !candidate.starts_with(&project_root) {
        return Err(format!("{label} is outside this project"));
    }
    let expected = recording_member_digest(take, value, &candidate, &project_root).ok_or_else(|| {
            format!("{label} has no complete saved file check; record a new take before including it in a portable copy")
        })?;
    if !cut_core::store::is_exact_sha256(expected) {
        return Err(format!(
            "{label} has no usable complete saved file check; record a new take before including it in a portable copy"
        ));
    }
    match crate::userdata::state_home_contains(&candidate) {
        Ok(true) => return Err(format!("{label} is in Cut's private data folder")),
        Err(_) => return Err(format!("{label} could not be checked")),
        Ok(false) => {}
    }
    let (canonical, stamp, bytes, sha256) =
        inspect_source(&path, None).map_err(|_| format!("{label} is missing or cannot be read"))?;
    if !canonical.starts_with(&project_root) {
        return Err(format!("{label} is outside this project"));
    }
    if format!("sha256:{sha256}") != *expected {
        return Err(format!(
            "{label} changed after it was saved; restore it or record a new take before including it in a portable copy"
        ));
    }
    Ok(PackageSourceFile {
        asset_id: format!("recording:{}", take.id),
        recorded_path: path,
        source: canonical,
        stamp,
        bytes,
        sha256,
        package_path: member,
        rewritten: None,
    })
}

fn add_take_file(
    root: &Path,
    take: &cut_core::recording::RecordingTake,
    value: &str,
    member: String,
    label: &str,
    files: &mut Vec<PackageSourceFile>,
) -> Result<PathBuf, String> {
    let file = named_recording_file(root, take, value, member, label)?;
    let path = file.source.clone();
    if !files.iter().any(|existing| existing.source == path) {
        files.push(file);
    }
    Ok(path)
}

fn read_verified_recording_bytes(
    file: &PackageSourceFile,
    limit: u64,
    label: &str,
) -> Result<Vec<u8>, String> {
    if file.stamp.len > limit {
        return Err(format!("{label} is too large to read"));
    }
    let input = open_plain_regular(&file.source).map_err(|_| format!("{label} cannot be read"))?;
    if file_stamp(
        &input
            .metadata()
            .map_err(|_| format!("{label} cannot be read"))?,
    ) != file.stamp
    {
        return Err(format!("{label} changed while making the copy"));
    }
    let mut bytes = Vec::new();
    input
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| format!("{label} cannot be read"))?;
    if bytes.len() as u64 > limit {
        return Err(format!("{label} is too large to read"));
    }
    if format!("{:x}", Sha256::digest(&bytes)) != file.sha256 {
        return Err(format!("{label} changed while making the copy"));
    }
    Ok(bytes)
}

fn read_recording_plan(file: &PackageSourceFile) -> Result<record_core::EditPlan, String> {
    let bytes = read_verified_recording_bytes(file, MAX_RECORDING_PLAN_BYTES, "plan")?;
    serde_json::from_slice(&bytes).map_err(|_| "plan cannot be read".into())
}

fn events_have_typed_keys(file: &PackageSourceFile) -> Result<bool, String> {
    let bytes = read_verified_recording_bytes(file, MAX_RECORDING_EVENTS_BYTES, "events")?;
    if bytes.iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'[') {
        // Older packages may have an empty array in place of an event track.
        serde_json::from_slice::<[(); 0]>(&bytes)
            .map_err(|_| TYPED_KEYS_NOT_CARRIED.to_string())?;
        return Ok(false);
    }
    let event: record_core::EventTrack =
        serde_json::from_slice(&bytes).map_err(|_| TYPED_KEYS_NOT_CARRIED.to_string())?;
    Ok(!event.keys.is_empty())
}

fn add_one_take(
    source: &PackageSourceSnapshot,
    take: &cut_core::recording::RecordingTake,
) -> Result<Vec<PackageSourceFile>, String> {
    add_one_take_after_plan_admission(source, take, || {})
}

fn add_one_take_after_plan_admission(
    source: &PackageSourceSnapshot,
    take: &cut_core::recording::RecordingTake,
    after_admission: impl FnOnce(),
) -> Result<Vec<PackageSourceFile>, String> {
    let root = &source.project_dir;
    let folder = format!("take-{:x}", Sha256::digest(take.id.as_bytes()));
    let member = |name: &str| {
        recording_member_path(&folder, Path::new(name))
            .map_err(|_| format!("{name} has an unsafe name"))
    };
    let mut files = Vec::new();
    let source_file = add_take_file(
        root,
        take,
        &take.source,
        member("source.mp4")?,
        "source video",
        &mut files,
    )?;
    let capture = source_file
        .parent()
        .ok_or_else(|| "source video has no folder".to_string())?;
    if source_path(root, &take.capture_folder)
        .canonicalize()
        .map_err(|_| "capture folder is missing".to_string())?
        != capture
    {
        return Err("source video is outside its capture folder".into());
    }
    let events = add_take_file(
        root,
        take,
        &take.events,
        member("events.json")?,
        "events",
        &mut files,
    )?;
    let pending = add_take_file(
        root,
        take,
        &take.pending_plan,
        member("plan-pending.json")?,
        "pending plan",
        &mut files,
    )?;
    let applied = add_take_file(
        root,
        take,
        &take.applied_plan,
        member("plan-applied.json")?,
        "applied plan",
        &mut files,
    )?;
    after_admission();
    let events_file = files
        .iter()
        .find(|file| file.source == events)
        .ok_or_else(|| "events are missing".to_string())?;
    if events_have_typed_keys(events_file)? {
        return Err(TYPED_KEYS_NOT_CARRIED.into());
    }
    let mut plans = Vec::new();
    for path in [&pending, &applied] {
        if plans.iter().any(|(seen, _)| seen == path) {
            continue;
        }
        let file = files
            .iter()
            .find(|file| &file.source == path)
            .ok_or_else(|| "plan is missing".to_string())?;
        let plan = read_recording_plan(file)?;
        if !plan.keycast.is_empty() {
            return Err(TYPED_KEYS_NOT_CARRIED.into());
        }
        let plan = crate::screen_record::camera_look::plan_to_bake(take, plan);
        if take.camera_look.is_some() {
            plan.validate()
                .map_err(|_| "separate screen plan is invalid".to_string())?;
        }
        plans.push((path.clone(), plan));
    }
    let mic = capture.join("mic.wav");
    let project_root = root
        .canonicalize()
        .map_err(|_| "project folder cannot be read")?;
    if recording_member_digest(take, &mic.to_string_lossy(), &mic, &project_root).is_some() {
        add_take_file(
            root,
            take,
            &mic.to_string_lossy(),
            member("mic.wav")?,
            "microphone audio",
            &mut files,
        )?;
    }
    if let Some(video) = take
        .camera_artifact
        .as_ref()
        .and_then(|artifact| artifact["video"].as_str())
    {
        let portable = video.starts_with("media/sha256/");
        let project_relative = portable || video.starts_with("cache/screen_record/");
        let camera_path = if project_relative {
            source_path(root, video)
        } else {
            capture.join(video)
        };
        let mut camera_file = named_recording_file(
            root,
            take,
            &camera_path.to_string_lossy(),
            if portable {
                video.to_owned()
            } else {
                member(if project_relative {
                    camera_path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or(video)
                } else {
                    video
                })?
            },
            "camera video",
        )?;
        let camera = camera_file.source.clone();
        if let Some(camera_id) = &take.camera_asset {
            let asset = source
                .project
                .assets
                .get(camera_id)
                .ok_or_else(|| "camera asset is missing".to_string())?;
            let asset_path = source_path(root, &asset.path)
                .canonicalize()
                .map_err(|_| "camera asset is missing".to_string())?;
            if asset_path != camera {
                return Err("camera asset does not match the named camera video".into());
            }
            camera_file.package_path = format!(
                "media/sha256/{}.{}",
                camera_file.sha256,
                safe_extension(&camera)
            );
        }
        if !files.iter().any(|existing| existing.source == camera) {
            files.push(camera_file);
        }
    } else if take.camera_asset.is_some() {
        return Err("camera video is not named".into());
    }
    for (_, plan) in &plans {
        if let Some(webcam) = &plan.webcam {
            let camera_name = format!(
                "camera/plan-camera-{:x}.mp4",
                Sha256::digest(webcam.source.as_bytes())
            );
            add_take_file(
                root,
                take,
                &webcam.source,
                member(&camera_name)?,
                "camera video",
                &mut files,
            )?;
        }
        if let record_core::Background::Image { path } = &plan.background {
            let name = format!("background/{:x}", Sha256::digest(path.as_bytes()));
            add_take_file(
                root,
                take,
                path,
                member(&name)?,
                "background image",
                &mut files,
            )?;
        }
        if let Some(captions) = &plan.captions {
            let name = format!(
                "captions/{:x}",
                Sha256::digest(captions.words_path.as_bytes())
            );
            add_take_file(
                root,
                take,
                &captions.words_path,
                member(&name)?,
                "caption words",
                &mut files,
            )?;
        }
    }
    let mut destinations = BTreeMap::new();
    for file in &files {
        if destinations
            .insert(file.package_path.clone(), file.source.clone())
            .is_some()
        {
            return Err("named files would share one path in the copy".into());
        }
    }
    let mapping = recording_path_map(&files);
    for file in &mut files {
        let Some((_, mut plan)) = plans.iter().find(|(path, _)| *path == file.source).cloned()
        else {
            continue;
        };
        if let Some(webcam) = plan.webcam.as_mut() {
            rebase_recording_path(&mut webcam.source, root, &mapping);
        }
        if let record_core::Background::Image { path } = &mut plan.background {
            rebase_recording_path(path, root, &mapping);
        }
        if let Some(captions) = plan.captions.as_mut() {
            rebase_recording_path(&mut captions.words_path, root, &mapping);
        }
        let bytes =
            serde_json::to_vec_pretty(&plan).map_err(|_| "plan cannot be rewritten".to_string())?;
        if bytes.len() as u64 > MAX_RECORDING_PLAN_BYTES {
            return Err("rewritten plan is too large".into());
        }
        file.rewritten = Some((file.sha256.clone(), bytes.clone()));
        file.bytes = bytes.len() as u64;
        file.sha256 = format!("{:x}", Sha256::digest(&bytes));
    }
    Ok(files)
}

fn add_recording_files(
    source: &PackageSourceSnapshot,
    files: &mut Vec<PackageSourceFile>,
) -> Vec<RecordingNotCarried> {
    let mut omitted = Vec::new();
    for take in &source.project.recordings {
        let span = tracing::info_span!("project_package_source", take_id = %take.id);
        let _source_span = span.enter();
        match add_one_take(source, take) {
            Ok(named) => files.extend(named),
            Err(reason) => omitted.push(RecordingNotCarried {
                take: take.id.clone(),
                reason,
            }),
        }
    }
    omitted
}

fn recording_path_map(files: &[PackageSourceFile]) -> BTreeMap<PathBuf, String> {
    let mut mapping = BTreeMap::new();
    for file in files {
        mapping
            .entry(file.source.clone())
            .or_insert_with(|| file.package_path.clone());
    }
    mapping
}

fn rebase_recording_path(path: &mut String, root: &Path, mapping: &BTreeMap<PathBuf, String>) {
    let resolved = source_path(root, path);
    if let Some(new) = resolved.canonicalize().ok().and_then(|p| mapping.get(&p)) {
        *path = new.clone();
    } else if let Some((old, new)) = mapping
        .iter()
        .find(|(old, _)| old.parent() == Some(resolved.as_path()))
    {
        if let (Some(_), Some(parent)) = (old.parent(), Path::new(new).parent()) {
            *path = parent.to_string_lossy().into_owned();
        }
    }
}

fn rebase_recordings(
    project: &mut Project,
    root: &Path,
    files: &[PackageSourceFile],
    omitted: &[RecordingNotCarried],
) -> Result<(), CutError> {
    project
        .recordings
        .retain(|take| !omitted.iter().any(|entry| entry.take == take.id));
    for take in &mut project.recordings {
        let id = format!("recording:{}", take.id);
        let original_capture = take.capture_folder.clone();
        let mapping = recording_path_map(
            &files
                .iter()
                .filter(|file| file.asset_id == id)
                .cloned()
                .collect::<Vec<_>>(),
        );
        take.member_sha256 = files
            .iter()
            .filter(|file| file.asset_id == id)
            .map(|file| (file.package_path.clone(), format!("sha256:{}", file.sha256)))
            .collect();
        for path in [
            &mut take.source,
            &mut take.events,
            &mut take.pending_plan,
            &mut take.applied_plan,
        ] {
            let canonical = source_path(root, path)
                .canonicalize()
                .map_err(package_read_error)?;
            *path = mapping
                .get(&canonical)
                .ok_or_else(|| source_changed(&canonical))?
                .clone();
        }
        take.capture_folder = Path::new(&take.source)
            .parent()
            .ok_or_else(|| source_changed(Path::new(&take.source)))?
            .to_string_lossy()
            .into_owned();
        if take.camera_asset.is_some() {
            let video = take
                .camera_artifact
                .as_mut()
                .and_then(|artifact| artifact.get_mut("video"))
                .ok_or_else(|| source_changed(Path::new(&take.capture_folder)))?;
            let original = video
                .as_str()
                .ok_or_else(|| source_changed(Path::new(&take.capture_folder)))?;
            let old_path = if original.starts_with("media/sha256/") {
                source_path(root, original)
            } else {
                source_path(root, &original_capture).join(original)
            };
            let canonical = old_path.canonicalize().map_err(package_read_error)?;
            *video = serde_json::Value::String(
                mapping
                    .get(&canonical)
                    .ok_or_else(|| source_changed(&canonical))?
                    .clone(),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod security_tests {
    use super::*;

    fn recording_snapshot_with_text(
        root: &Path,
        events: &str,
        pending_keycast: Vec<record_core::KeyCastEvent>,
        applied_keycast: Vec<record_core::KeyCastEvent>,
    ) -> PackageSourceSnapshot {
        let project_dir = root.join("source.cutproj");
        let capture = project_dir.join("cache/screen_record/take");
        fs::create_dir_all(&capture).unwrap();
        let source = capture.join("source.mp4");
        let event_path = capture.join("events.json");
        let pending_path = capture.join("plan-pending.json");
        let applied_path = capture.join("plan-applied.json");
        fs::write(&source, b"screen").unwrap();
        fs::write(&event_path, events).unwrap();
        let mut plan = record_core::EditPlan::empty(320, 180, 1000, 30.0);
        plan.keycast = pending_keycast;
        fs::write(&pending_path, serde_json::to_vec(&plan).unwrap()).unwrap();
        plan.keycast = applied_keycast;
        fs::write(&applied_path, serde_json::to_vec(&plan).unwrap()).unwrap();
        let member_sha256 = [&source, &event_path, &pending_path, &applied_path]
            .into_iter()
            .map(|path| {
                let bytes = fs::read(path).unwrap();
                (
                    path.to_string_lossy().into_owned(),
                    format!("sha256:{:x}", Sha256::digest(bytes)),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let take = serde_json::from_value(serde_json::json!({
            "id":"take", "capture_folder":capture, "source":source,
            "events":event_path, "pending_plan":pending_path, "applied_plan":applied_path,
            "member_sha256":member_sha256, "clip_ids":[], "asset":"baked", "segments":[]
        }))
        .unwrap();
        let mut project = Project::new("source", Default::default());
        project.recordings.push(take);
        PackageSourceSnapshot {
            project,
            project_dir,
            project_identity: serde_json::Value::Null,
            project_revision: String::new(),
            ops: Vec::new(),
            current_b5_receipt: None,
            checking_assets: BTreeSet::new(),
        }
    }

    #[test]
    fn typed_keys_in_events_or_plans_are_named_and_not_carried() {
        let plain_events = r#"{"duration_ms":1000,"screen_w":320,"screen_h":180,"keys":[]}"#;
        let typed_events = r#"{"duration_ms":1000,"screen_w":320,"screen_h":180,"keys":[{"t_ms":100,"key":"SyntheticKey","down":true}]}"#;
        let duplicate_keys = r#"{"duration_ms":1000,"keys":[],"keys":[]}"#;
        let keycast = record_core::KeyCastEvent {
            t_ms: 100,
            text: "SyntheticKey".into(),
            hold_ms: 500,
        };
        let cases = [
            (plain_events, Vec::new(), Vec::new(), false),
            (typed_events, Vec::new(), Vec::new(), true),
            (duplicate_keys, Vec::new(), Vec::new(), true),
            (plain_events, vec![keycast.clone()], Vec::new(), true),
            (plain_events, Vec::new(), vec![keycast], true),
        ];
        for (events, pending_keys, applied_keys, should_omit) in cases {
            let root = tempfile::tempdir().unwrap();
            let snapshot =
                recording_snapshot_with_text(root.path(), events, pending_keys, applied_keys);
            let mut files = Vec::new();
            let omitted = add_recording_files(&snapshot, &mut files);
            if should_omit {
                assert_eq!(omitted.len(), 1);
                assert_eq!(omitted[0].take, "take");
                assert_eq!(
                    omitted[0].reason,
                    "Typed keys recorded with this take are not included in packages."
                );
                assert!(
                    files.is_empty(),
                    "the package must carry no editable take text"
                );
            } else {
                assert!(omitted.is_empty());
                assert_eq!(files.len(), 4);
            }
        }
    }

    fn add_baked_timeline_clip(root: &Path, snapshot: &mut PackageSourceSnapshot) {
        let baked = snapshot.project_dir.join("baked.mp4");
        fs::write(&baked, b"baked").unwrap();
        let hash = format!("sha256:{:x}", Sha256::digest(b"baked"));
        assert!(crate::project_copy_source::remember_local_source(
            &baked, &hash
        ));
        let mut store = ProjectStore::create(root, "timeline", None).unwrap();
        store
            .record_import(
                Some("baked".into()),
                serde_json::from_value(json!({"path": baked, "hash": hash})).unwrap(),
                Actor::system(),
                None,
            )
            .unwrap();
        store.apply(
            "edit.insert",
            serde_json::json!({"asset": "baked", "track": "v1", "at_ms": 0, "src_range_ms": [0, 1000], "ripple": false}),
            Actor::system(),
            None,
        ).unwrap();
        store
            .project
            .recordings
            .append(&mut snapshot.project.recordings);
        snapshot.project = store.project;
    }

    #[test]
    fn copy_rules_malformed_recording_events_leave_timeline_media_selected() {
        let root = tempfile::tempdir().unwrap();
        let mut snapshot = recording_snapshot_with_text(
            root.path(),
            r#"{"duration_ms":"broken","keys":[],"unexpected":"text"}"#,
            Vec::new(),
            Vec::new(),
        );
        add_baked_timeline_clip(root.path(), &mut snapshot);

        let mut files = Vec::new();
        let omitted = add_recording_files(&snapshot, &mut files);
        assert_eq!(omitted.len(), 1);
        assert_eq!(omitted[0].reason, TYPED_KEYS_NOT_CARRIED);
        assert!(files.is_empty());
        assert_eq!(
            referenced_asset_ids(&snapshot.project, &omitted).unwrap(),
            BTreeSet::from(["baked".to_string()])
        );
    }

    #[test]
    fn copy_rules_package_omits_recording_events_with_unknown_fields() {
        const MARKER: &str = "SyntheticUnknownEventField";
        let known_events = json!({
            "duration_ms": 1000, "screen_w": 320, "screen_h": 180, "keys": [],
            "cursor": [{"t_ms": 100, "x": 20, "y": 30}]
        });
        let mut top_level_extra = known_events.clone();
        top_level_extra["extra"] = json!(MARKER);
        let mut nested_extra = known_events.clone();
        nested_extra["cursor"][0]["extra"] = json!(MARKER);

        for (events, should_omit) in [
            (known_events, false),
            (top_level_extra, true),
            (nested_extra, true),
        ] {
            let root = tempfile::tempdir().unwrap();
            let events = events.to_string();
            let mut snapshot =
                recording_snapshot_with_text(root.path(), &events, Vec::new(), Vec::new());
            add_baked_timeline_clip(root.path(), &mut snapshot);
            let target = root.path().join("copy.cutpackage");
            let prepared = build_prepared(
                snapshot,
                root.path().to_path_buf(),
                target.clone(),
                "copy".into(),
                None,
            )
            .unwrap();
            let cancel = crate::jobs::JobCancellation::test_active();
            let saved =
                publish_package(prepared, &cancel, |_, _| {}, publish_new_directory).unwrap();
            let package_bytes = fs::read(&target).unwrap();
            assert!(
                !package_bytes
                    .windows(MARKER.len())
                    .any(|bytes| bytes == MARKER.as_bytes()),
                "unknown event data reached the package"
            );

            let mut package = File::open(target).unwrap();
            let (header, _) = archive::read_header(&mut package).unwrap();
            let received = fs::canonicalize(root.path()).unwrap().join("received");
            fs::create_dir(&received).unwrap();
            archive::read_media(&mut package, &header, &received, &cancel, |_| {}).unwrap();
            let baked = &header.project.assets["baked"];
            assert!(matches!(
                header.project.tracks[0].clips.as_slice(),
                [cut_core::Clip::Media(clip)] if clip.asset == "baked"
            ));
            assert_eq!(fs::read(received.join(&baked.path)).unwrap(), b"baked");
            if should_omit {
                assert_eq!(saved.recordings_not_carried.len(), 1);
                assert_eq!(saved.recordings_not_carried[0].take, "take");
                assert_eq!(
                    saved.recordings_not_carried[0].reason,
                    TYPED_KEYS_NOT_CARRIED
                );
                assert!(header.project.recordings.is_empty());
                assert_eq!(header.members.len(), 1);
            } else {
                assert!(saved.recordings_not_carried.is_empty());
                assert_eq!(header.project.recordings.len(), 1);
                assert_eq!(
                    fs::read(received.join(&header.project.recordings[0].events)).unwrap(),
                    events.as_bytes()
                );
            }
        }
    }

    #[test]
    fn broad_project_root_does_not_admit_a_member_without_a_full_check() {
        let root = tempfile::tempdir().unwrap();
        let private = root.path().join("Private.mp4");
        fs::write(&private, b"private middle").unwrap();
        let take: cut_core::recording::RecordingTake = serde_json::from_value(serde_json::json!({
            "id":"take-1", "capture_folder":root.path(), "source":private,
            "events":private, "pending_plan":private, "applied_plan":private,
            "clip_ids":[], "asset":"a1", "segments":[]
        }))
        .unwrap();
        let refusal = named_recording_file(
            root.path(),
            &take,
            &take.source,
            "cache/screen_record/take/source.mp4".into(),
            "source video",
        )
        .err()
        .unwrap();
        assert!(
            refusal.contains("no complete saved file check"),
            "{refusal}"
        );
        let mut claimed = take.clone();
        let member = "cache/screen_record/take/source.mp4".to_string();
        claimed
            .member_sha256
            .insert(take.source.clone(), format!("sha256s:{}", "0".repeat(64)));
        let refusal = named_recording_file(
            root.path(),
            &claimed,
            &take.source,
            member.clone(),
            "source video",
        )
        .err()
        .unwrap();
        assert!(
            refusal.contains("no usable complete saved file check"),
            "{refusal}"
        );
        claimed
            .member_sha256
            .insert(take.source.clone(), format!("sha256:{}", "0".repeat(64)));
        let refusal =
            named_recording_file(root.path(), &claimed, &take.source, member, "source video")
                .err()
                .unwrap();
        assert!(refusal.contains("changed after it was saved"), "{refusal}");
    }

    #[test]
    fn recording_member_rejects_backslash_and_dot_components() {
        assert!(recording_member_path("safe", Path::new("..\\outside")).is_err());
        assert!(recording_member_path("safe", Path::new("./source.mp4")).is_err());
        assert!(recording_member_path("safe", Path::new("camera/camera.mp4")).is_ok());
    }
}
