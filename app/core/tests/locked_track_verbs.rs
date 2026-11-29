//! Live clip edits respect the lock while retaining an actionable refusal.
use cut_core::{Actor, Asset, CaptionClip, Clip, InverseOp, ProjectStore, TrackKind};
use serde_json::{json, Value};

fn session(parent: &std::path::Path) -> ProjectStore {
    let mut store = ProjectStore::create(parent, "lock-test", None).unwrap();
    let asset = Asset {
        path: "/testdata/clip.mp4".into(),
        hash: "sha256:test".into(),
        probe: Some(json!({"duration_ms": 10000, "width": 1920, "height": 1080})),
        transcript: None,
        perception: None,
        proxy: None,
        filmstrip: None,
    };
    store
        .record_import(None, asset, Actor::system(), None)
        .unwrap();
    store
        .apply(
            "edit.insert",
            json!({"asset":"a1", "track":"v1", "at_ms":0}),
            Actor::system(),
            None,
        )
        .unwrap();
    store
}

fn apply_case(
    store: &mut ProjectStore,
    verb: &str,
    args: Value,
) -> Result<cut_core::OpRecord, cut_core::CutError> {
    if matches!(verb, "edit.set_asset" | "edit._set_clip_markers") {
        store.apply_lowered(
            "captions.bulk_apply",
            json!({}),
            Actor::system(),
            None,
            vec![InverseOp {
                verb: verb.into(),
                args,
            }],
            vec![],
        )
    } else {
        store.apply(verb, args, Actor::system(), None)
    }
}

#[test]
fn clip_edits_refuse_locked_tracks_and_succeed_when_unlocked() {
    let cases = [
        ("edit.split", json!({"track":"v1", "at_ms":5000})),
        (
            "edit.ripple_delete",
            json!({"track":"v1", "range_ms":[1000,2000]}),
        ),
        ("edit.ripple_delete", json!({"range_ms":[1000,2000]})),
        ("edit.trim", json!({"clip":"c1", "src_in_ms":100})),
        ("edit.slip", json!({"clip":"c1", "by_ms":100})),
        (
            "edit.roll",
            json!({"track":"v1", "at_ms":5000, "by_ms":100}),
        ),
        ("edit.slide_edit", json!({"clip":"c2", "by_ms":100})),
        (
            "edit.crossfade",
            json!({"track":"v1", "at_ms":5000, "duration_ms":500}),
        ),
        (
            "edit.move",
            json!({"clip":"c1", "to_track":"v1", "at_ms":10000}),
        ),
        (
            "edit.insert",
            json!({"asset":"a1", "track":"v1", "at_ms":10000, "src_range_ms":[0,1000]}),
        ),
        (
            "edit.move",
            json!({"clip":"c1", "to_track":"v2", "at_ms":0}),
        ),
        ("edit.duplicate", json!({"clip":"c1"})),
        ("edit.nest", json!({"clips":["c1"]})),
        ("edit.remove_track", json!({"track":"v1", "force":true})),
        (
            "edit.overwrite",
            json!({"asset":"a1", "video_track":"v1", "at_ms":0, "src_range_ms":[0,1000]}),
        ),
        (
            "edit.fit_to_fill",
            json!({"asset":"a1", "track":"v1", "at_ms":10000, "slot_ms":1000, "src_range_ms":[0,1000]}),
        ),
        (
            "edit.replace",
            json!({"clip":"c1", "asset":"a1", "source_in_ms":0, "source_out_ms":10000}),
        ),
        ("edit.fade", json!({"clip":"c1", "in_ms":500})),
        ("edit.fade", json!({"track":"v1", "in_ms":500})),
        (
            "edit.keyframe",
            json!({"clip":"c1", "param":"opacity", "points":[]}),
        ),
        ("edit.grade_window", json!({"clip":"c1", "enabled":false})),
        ("edit.speed", json!({"clip":"c1", "factor":1.5})),
        ("edit.speed_ramp", json!({"clip":"c1", "points":[]})),
        ("edit.grade", json!({"clip":"c1", "brightness":0.2})),
        ("edit.grade_stack", json!({"clip":"c1", "grades":[]})),
        ("edit.color_space", json!({"clip":"c1"})),
        ("edit.effect", json!({"clip":"c1", "effects":[]})),
        ("edit.reverse", json!({"clip":"c1"})),
        ("edit.stabilize", json!({"clip":"c1"})),
        ("edit.freeze", json!({"clip":"c1", "at_ms":0})),
        ("edit.animate", json!({"clip":"c1", "enabled":false})),
        ("edit.add_mask", json!({"clip":"c1", "enabled":false})),
        ("edit.redact", json!({"clip":"c1", "enabled":false})),
        ("edit.transform", json!({"clip":"c1", "x":0.1, "scale":0.5})),
        (
            "edit.crop",
            json!({"clip":"c1", "x":0, "y":0, "w":100, "h":100}),
        ),
        ("edit.matte", json!({"clip":"c1", "enabled":false})),
        ("edit.set_asset", json!({"clip":"c1", "asset":"a1"})),
        ("edit._set_clip_markers", json!({"clip":"c1", "markers":[]})),
        ("captions.set_text", json!({"clip":"s1", "text":"changed"})),
        (
            "captions.set_range",
            json!({"clip":"s1", "range_ms":[100,2000]}),
        ),
        ("edit.gain", json!({"clip":"c2", "db":-3.0})),
        ("edit.eq", json!({"clip":"c2", "enabled":false})),
        (
            "edit.mute_range",
            json!({"clip":"c2", "range_ms":[100,500]}),
        ),
    ];
    for (verb, args) in cases {
        let clip = args.get("clip").and_then(Value::as_str);
        let audio = matches!(verb, "edit.gain" | "edit.eq" | "edit.mute_range");
        let caption = clip == Some("s1");
        let destination = args.get("to_track").and_then(Value::as_str) == Some("v2");
        let track = if destination {
            "v2"
        } else if audio {
            "a1t"
        } else if caption {
            "cap1"
        } else {
            "v1"
        };
        let prepare = |store: &mut ProjectStore| {
            if destination || verb == "edit.remove_track" {
                store
                    .apply(
                        "edit.add_track",
                        json!({"id":"v2", "kind":"video"}),
                        Actor::system(),
                        None,
                    )
                    .unwrap();
            }
            if verb == "edit.slip" {
                store
                    .apply(
                        "edit.trim",
                        json!({"clip":"c1", "src_in_ms":1000, "src_out_ms":9000}),
                        Actor::system(),
                        None,
                    )
                    .unwrap();
            }
            if matches!(verb, "edit.roll" | "edit.crossfade") {
                store
                    .apply(
                        "edit.split",
                        json!({"track":"v1", "at_ms":5000}),
                        Actor::system(),
                        None,
                    )
                    .unwrap();
            }
            if verb == "edit.slide_edit" {
                store
                    .apply(
                        "edit.split",
                        json!({"track":"v1", "at_ms":3000}),
                        Actor::system(),
                        None,
                    )
                    .unwrap();
                store
                    .apply(
                        "edit.split",
                        json!({"track":"v1", "at_ms":6000}),
                        Actor::system(),
                        None,
                    )
                    .unwrap();
            }
            if caption {
                let mut tracks = store.project.tracks.clone();
                let mut caption_track = store.project.track("v1").unwrap().clone();
                caption_track.id = "cap1".into();
                caption_track.kind = TrackKind::Caption;
                caption_track.clips = vec![Clip::Caption(CaptionClip {
                    id: "s1".into(),
                    text: "before".into(),
                    style_ref: None,
                    range_ms: [0, 1000],
                })];
                tracks.push(caption_track);
                let args = json!({"tracks":tracks, "markers":store.project.markers});
                store
                    .apply_lowered(
                        "captions.add_text",
                        json!({}),
                        Actor::system(),
                        None,
                        vec![InverseOp {
                            verb: "edit._set_timeline".into(),
                            args,
                        }],
                        vec![],
                    )
                    .unwrap();
            }
            if audio {
                store.apply("edit.insert", json!({"asset":"a1", "track":"a1t", "at_ms":0, "src_range_ms":[0,5000], "ripple":false}), Actor::system(), None).unwrap();
            }
        };
        let unlocked_dir = tempfile::tempdir().unwrap();
        let mut unlocked = session(unlocked_dir.path());
        prepare(&mut unlocked);
        apply_case(&mut unlocked, verb, args.clone())
            .unwrap_or_else(|e| panic!("{verb} on unlocked track: {e}"));
        let locked_dir = tempfile::tempdir().unwrap();
        let mut locked = session(locked_dir.path());
        prepare(&mut locked);
        locked
            .apply(
                "edit.track_lock",
                json!({"track":track, "on":true}),
                Actor::system(),
                None,
            )
            .unwrap();
        let before = serde_json::to_vec(&locked.project).unwrap();
        let saved_before = std::fs::read(locked.dir.join("project.json")).unwrap();
        let log_before = std::fs::read(locked.dir.join("ops.jsonl")).unwrap();
        let error = apply_case(&mut locked, verb, args).expect_err(verb);
        if verb == "edit.ripple_delete" {
            assert_eq!(error.code, "guardrail", "{verb}");
            assert!(error.cause.contains(track), "{verb}");
        } else {
            assert_eq!(error.code, "conflict", "{verb}");
            assert_eq!(error.cause, format!("Track '{track}' is locked."), "{verb}");
        }
        let action = error.suggested_action.unwrap();
        assert!(
            action.contains("edit.track_lock")
                && action.contains(track)
                && action.contains("on:false")
                && (action.contains("another track")
                    || (verb == "edit.ripple_delete" && action.contains("without ripple"))),
            "{verb}: {action}"
        );
        assert_eq!(
            before,
            serde_json::to_vec(&locked.project).unwrap(),
            "{verb}"
        );
        assert_eq!(
            saved_before,
            std::fs::read(locked.dir.join("project.json")).unwrap(),
            "{verb}"
        );
        assert_eq!(
            log_before,
            std::fs::read(locked.dir.join("ops.jsonl")).unwrap(),
            "{verb}"
        );
    }
}

fn assert_ripple_refused(store: &mut ProjectStore, verb: &str, args: Value) {
    let before = serde_json::to_vec(&store.project).unwrap();
    let error = store
        .apply(verb, args, Actor::system(), None)
        .expect_err("locked track must refuse ripple");
    assert_eq!(error.code, "guardrail");
    assert!(error.cause.contains("v1"), "{}", error.cause);
    let action = error.suggested_action.unwrap();
    assert!(
        action.contains("edit.track_lock")
            && action.contains("v1")
            && action.contains("on:false")
            && action.contains("without ripple")
    );
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
}

#[test]
fn ripple_insert_on_another_track_refuses_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store
        .apply(
            "edit.track_lock",
            json!({"track":"v1", "on":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    let args =
        json!({"asset":"a1", "track":"a1t", "at_ms":0, "src_range_ms":[0,1000], "ripple":true});
    assert_ripple_refused(&mut store, "edit.insert", args.clone());
    store
        .apply(
            "edit.track_lock",
            json!({"track":"v1", "on":false}),
            Actor::system(),
            None,
        )
        .unwrap();
    store
        .apply("edit.insert", args, Actor::system(), None)
        .unwrap();
}

#[test]
fn undo_after_lock_is_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store
        .apply(
            "edit.grade",
            json!({"clip":"c1", "brightness":0.2}),
            Actor::system(),
            None,
        )
        .unwrap();
    store
        .apply(
            "edit.track_lock",
            json!({"track":"v1", "on":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    store.undo(Actor::system()).unwrap();
    store.redo(Actor::system()).unwrap();
    assert!(store.project.track("v1").unwrap().locked);
}

#[test]
fn ripple_delete_on_another_track_leaves_untouched_locked_track() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store.apply("edit.insert", json!({"asset":"a1", "track":"a1t", "at_ms":0, "src_range_ms":[0,5000], "ripple":false}), Actor::system(), None).unwrap();
    store
        .apply(
            "edit.track_lock",
            json!({"track":"v1", "on":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    let before = serde_json::to_vec(store.project.track("v1").unwrap()).unwrap();
    store
        .apply(
            "edit.ripple_delete",
            json!({"track":"a1t", "range_ms":[1000,2000], "ripple":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    assert_eq!(
        before,
        serde_json::to_vec(store.project.track("v1").unwrap()).unwrap()
    );
}

#[test]
fn lowered_caption_snapshot_refuses_locked_track() {
    for locked in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = session(dir.path());
        let mut caption_track = store.project.track("v1").unwrap().clone();
        caption_track.id = "cap1".into();
        caption_track.kind = TrackKind::Caption;
        caption_track.clips = vec![Clip::Caption(CaptionClip {
            id: "s1".into(),
            text: "before".into(),
            style_ref: None,
            range_ms: [0, 1000],
        })];
        let mut tracks = store.project.tracks.clone();
        tracks.push(caption_track);
        let step = InverseOp {
            verb: "edit._set_timeline".into(),
            args: json!({"tracks":tracks,"markers":store.project.markers}),
        };
        store
            .apply_lowered(
                "captions.add_text",
                json!({}),
                Actor::system(),
                None,
                vec![step],
                vec![],
            )
            .unwrap();
        if locked {
            store
                .apply(
                    "edit.track_lock",
                    json!({"track":"cap1", "on":true}),
                    Actor::system(),
                    None,
                )
                .unwrap();
        }
        let before = serde_json::to_vec(&store.project).unwrap();
        let mut tracks = store.project.tracks.clone();
        let track = tracks.iter_mut().find(|t| t.id == "cap1").unwrap();
        let Clip::Caption(caption) = &mut track.clips[0] else {
            panic!("caption fixture")
        };
        caption.text = "changed".into();
        let step = InverseOp {
            verb: "edit._set_timeline".into(),
            args: json!({"tracks":tracks,"markers":store.project.markers}),
        };
        let result = store.apply_lowered(
            "captions.bulk_apply",
            json!({}),
            Actor::system(),
            None,
            vec![step],
            vec![],
        );
        if locked {
            let error = result.expect_err("locked caption snapshot");
            assert_eq!(error.code, "conflict");
            assert_eq!(error.cause, "Track 'cap1' is locked.");
            assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
        } else {
            result.expect("unlocked caption snapshot");
        }
    }
}

#[test]
fn historical_edit_replay_can_reproduce_a_locked_track_edit() {
    let old_dir = tempfile::tempdir().unwrap();
    let mut old = session(old_dir.path());
    let record = old
        .apply(
            "edit.grade",
            json!({"clip":"c1", "brightness":0.2}),
            Actor::system(),
            None,
        )
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store
        .apply(
            "edit.track_lock",
            json!({"track":"v1", "on":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    cut_core::apply_record(&mut store.project, &record, &[])
        .expect("saved edits remain replayable");
}

#[test]
fn locked_tracks_still_allow_track_controls() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    let render_plan = cut_core::edl_from_project(&store.project);
    for track in ["v1", "a1t"] {
        store
            .apply(
                "edit.track_lock",
                json!({"track":track,"on":true}),
                Actor::system(),
                None,
            )
            .unwrap();
    }
    assert_eq!(render_plan, cut_core::edl_from_project(&store.project));
    for (verb, args) in [
        ("edit.track_visible", json!({"track":"v1","on":false})),
        ("edit.mute", json!({"track":"a1t","on":true})),
        ("edit.solo", json!({"track":"a1t","on":true})),
        ("edit.track_lock", json!({"track":"v1","on":false})),
    ] {
        store
            .apply(verb, args, Actor::system(), None)
            .unwrap_or_else(|error| panic!("{verb}: {error}"));
    }
}

#[test]
fn deleting_an_inactive_sequence_allows_locked_clips() {
    for locked in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = session(dir.path());
        if locked {
            store
                .apply(
                    "edit.track_lock",
                    json!({"track":"v1","on":true}),
                    Actor::system(),
                    None,
                )
                .unwrap();
        }
        store
            .sequence_create("Other", false, Actor::system(), None)
            .unwrap();
        store
            .sequence_delete("seq1", Actor::system(), None)
            .expect("inactive sequence can be deleted");
    }
}

#[test]
fn ripple_insert_through_a_locked_clip_refuses_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store
        .apply(
            "edit.track_lock",
            json!({"track":"v1","on":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    assert_ripple_refused(
        &mut store,
        "edit.insert",
        json!({"asset":"a1","track":"a1t","at_ms":5000,"src_range_ms":[0,1000],"ripple":true}),
    );
}

#[test]
fn overwrite_refuses_a_locked_second_destination_without_changing_the_first() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"a1t","at_ms":0,"src_range_ms":[0,5000],"ripple":false}),
            Actor::system(),
            None,
        )
        .unwrap();
    store
        .apply(
            "edit.track_lock",
            json!({"track":"a1t","on":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    let before = serde_json::to_vec(&store.project).unwrap();
    let error = store.apply("edit.overwrite", json!({"asset":"a1","video_track":"v1","audio_track":"a1t","at_ms":0,"src_range_ms":[0,1000]}), Actor::system(), None).expect_err("locked audio destination");
    assert_eq!(error.code, "conflict");
    assert_eq!(error.cause, "Track 'a1t' is locked.");
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
}

#[test]
fn replacing_the_timeline_refuses_locked_clips() {
    for locked in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = session(dir.path());
        if locked {
            store
                .apply(
                    "edit.track_lock",
                    json!({"track":"v1","on":true}),
                    Actor::system(),
                    None,
                )
                .unwrap();
        }
        let before = serde_json::to_vec(&store.project).unwrap();
        let mut tracks = store.project.tracks.clone();
        tracks
            .iter_mut()
            .find(|track| track.id == "v1")
            .unwrap()
            .clips
            .clear();
        let result = store.replace_timeline_from_otio(
            tracks,
            Default::default(),
            "sha256:test".into(),
            Actor::system(),
            None,
        );
        if locked {
            let error = result.expect_err("locked timeline replacement");
            assert_eq!(error.code, "conflict");
            assert_eq!(error.cause, "Track 'v1' is locked.");
            assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
        } else {
            result.expect("unlocked timeline replacement");
        }
    }
}

#[test]
fn ripple_insert_through_a_ramped_locked_clip_refuses_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store.apply("edit.speed_ramp", json!({"clip":"c1","points":[{"at_ms":0,"factor":1.0},{"at_ms":5000,"factor":4.0},{"at_ms":10000,"factor":1.0}],"segments":40}), Actor::system(), None).unwrap();
    store
        .apply(
            "edit.track_lock",
            json!({"track":"v1","on":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    assert_ripple_refused(
        &mut store,
        "edit.insert",
        json!({"asset":"a1","track":"a1t","at_ms":1000,"src_range_ms":[0,1000],"ripple":true}),
    );
}

#[test]
fn shared_caption_style_refuses_when_used_on_locked_track() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    let mut track = store.project.tracks[0].clone();
    track.id = "cap1".into();
    track.kind = TrackKind::Caption;
    track.locked = true;
    track.clips = vec![Clip::Caption(CaptionClip {
        id: "s1".into(),
        text: "hello".into(),
        style_ref: Some("main".into()),
        range_ms: [0, 1000],
    })];
    store.project.tracks.push(track);
    store.project.caption_styles.insert(
        "main".into(),
        serde_json::from_value(json!({"font":"Arial", "size":24, "color":"#fff"})).unwrap(),
    );
    let args = json!({"tracks":store.project.tracks, "markers":store.project.markers, "caption_styles":{"main":{"font":"Arial", "size":36, "color":"#fff"}}});
    let before = serde_json::to_vec(&store.project).unwrap();
    let error = cut_core::apply_edit_verb(&mut store.project, "edit._set_timeline", &args)
        .expect_err("locked caption style");
    assert_eq!(error.code, "conflict");
    assert_eq!(error.cause, "Track 'cap1' is locked.");
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
    store.project.track_mut("cap1").unwrap().locked = false;
    let mut unlocked_args = args;
    unlocked_args["tracks"][2]["locked"] = json!(false);
    cut_core::apply_edit_verb(&mut store.project, "edit._set_timeline", &unlocked_args).unwrap();
}

#[test]
fn default_caption_style_refuses_when_used_on_locked_track() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    let mut track = store.project.tracks[0].clone();
    track.id = "cap1".into();
    track.kind = TrackKind::Caption;
    track.locked = true;
    track.clips = vec![Clip::Caption(CaptionClip {
        id: "s1".into(),
        text: "hello".into(),
        style_ref: None,
        range_ms: [0, 1000],
    })];
    store.project.tracks.push(track);
    store.project.caption_styles.insert(
        "Default".into(),
        serde_json::from_value(json!({"font":"Arial", "size":24, "color":"#fff"})).unwrap(),
    );
    let args = json!({"tracks":store.project.tracks, "markers":store.project.markers, "caption_styles":{"Default":{"font":"Arial", "size":36, "color":"#fff"}}});
    let before = serde_json::to_vec(&store.project).unwrap();
    let error = cut_core::apply_edit_verb(&mut store.project, "edit._set_timeline", &args)
        .expect_err("locked default caption style");
    assert_eq!(error.code, "conflict");
    assert_eq!(error.cause, "Track 'cap1' is locked.");
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
    store.project.track_mut("cap1").unwrap().locked = false;
    let mut unlocked_args = args;
    unlocked_args["tracks"][2]["locked"] = json!(false);
    cut_core::apply_edit_verb(&mut store.project, "edit._set_timeline", &unlocked_args).unwrap();
}

#[test]
fn ripple_insert_refuses_an_unlocked_sibling_speed_ramp_without_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store.apply("edit.speed_ramp", json!({"clip":"c1","points":[{"at_ms":0,"factor":1.0},{"at_ms":5000,"factor":4.0},{"at_ms":10000,"factor":1.0}],"segments":40}), Actor::system(), None).unwrap();
    let before = serde_json::to_vec(&store.project).unwrap();
    let file_before = std::fs::read(store.dir.join("project.json")).unwrap();
    let error = store
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"a1t","at_ms":1000,"src_range_ms":[0,1000],"ripple":true}),
            Actor::system(),
            None,
        )
        .expect_err("ramp must be cleared first");
    assert_eq!(error.code, "invalid_args");
    assert!(error
        .suggested_action
        .unwrap()
        .contains("Clear the speed ramp first"));
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
    assert_eq!(
        file_before,
        std::fs::read(store.dir.join("project.json")).unwrap()
    );
}

#[test]
fn ripple_duplicate_refuses_a_ramped_sibling_without_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"a1t","at_ms":0,"src_range_ms":[0,1000],"ripple":false}),
            Actor::system(),
            None,
        )
        .unwrap();
    store.apply("edit.speed_ramp", json!({"clip":"c1","points":[{"at_ms":0,"factor":1.0},{"at_ms":5000,"factor":4.0},{"at_ms":10000,"factor":1.0}],"segments":40}), Actor::system(), None).unwrap();
    let before = serde_json::to_vec(&store.project).unwrap();
    let error = store
        .apply(
            "edit.duplicate",
            json!({"clip":"c2","ripple":true}),
            Actor::system(),
            None,
        )
        .expect_err("ramped sibling cannot be split");
    assert!(error.cause.to_lowercase().contains("ramp"));
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
}

#[test]
fn ripple_refuses_to_separate_linked_media_on_a_locked_track() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"a1t","at_ms":0,"ripple":false}),
            Actor::system(),
            None,
        )
        .unwrap();
    store
        .apply(
            "edit.track_lock",
            json!({"track":"v1","on":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    let before = serde_json::to_vec(&store.project).unwrap();
    let error = store
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"a1t","at_ms":0,"src_range_ms":[0,1000],"ripple":true}),
            Actor::system(),
            None,
        )
        .expect_err("linked media must stay together");
    assert_eq!(error.code, "guardrail");
    assert!(error.cause.contains("v1") && error.cause.contains("a1t"));
    let action = error.suggested_action.unwrap();
    assert!(action.contains("unlock") && action.contains("ripple"));
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
}

#[test]
fn all_track_ripple_delete_refuses_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store
        .apply(
            "edit.track_lock",
            json!({"track":"v1","on":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    let args = json!({"range_ms":[1000,2000],"ripple":true});
    assert_ripple_refused(&mut store, "edit.ripple_delete", args.clone());
    store
        .apply(
            "edit.track_lock",
            json!({"track":"v1","on":false}),
            Actor::system(),
            None,
        )
        .unwrap();
    store
        .apply("edit.ripple_delete", args, Actor::system(), None)
        .unwrap();
}

#[test]
fn ripple_move_and_duplicate_refuse_and_succeed_when_unlocked() {
    for verb in ["edit.move", "edit.duplicate"] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = session(dir.path());
        store.apply("edit.insert", json!({"asset":"a1","track":"a1t","at_ms":0,"src_range_ms":[0,1000],"ripple":false}), Actor::system(), None).unwrap();
        store
            .apply(
                "edit.track_lock",
                json!({"track":"v1","on":true}),
                Actor::system(),
                None,
            )
            .unwrap();
        let args = if verb == "edit.move" {
            json!({"clip":"c2","to_track":"a1t","at_ms":1000,"ripple":true})
        } else {
            json!({"clip":"c2","ripple":true})
        };
        assert_ripple_refused(&mut store, verb, args.clone());
        store
            .apply(
                "edit.track_lock",
                json!({"track":"v1","on":false}),
                Actor::system(),
                None,
            )
            .unwrap();
        store.apply(verb, args, Actor::system(), None).unwrap();
    }
}

#[test]
fn ripple_insert_ignores_locked_track_ending_before_the_point() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store
        .apply(
            "edit.track_lock",
            json!({"track":"v1","on":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    let before = serde_json::to_vec(store.project.track("v1").unwrap()).unwrap();
    store
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"a1t","at_ms":11000,"src_range_ms":[0,1000],"ripple":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    assert_eq!(
        before,
        serde_json::to_vec(store.project.track("v1").unwrap()).unwrap()
    );
}

#[test]
fn lowered_ripple_refuses_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store
        .apply(
            "edit.track_lock",
            json!({"track":"v1","on":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    let before = serde_json::to_vec(&store.project).unwrap();
    let error = store
        .apply_lowered(
            "edit.insert_linked",
            json!({}),
            Actor::system(),
            None,
            vec![InverseOp {
                verb: "edit._ripple_open_gap".into(),
                args: json!({"exclude_tracks":["a1t"],"at_ms":1000,"duration_ms":1000}),
            }],
            vec![],
        )
        .expect_err("locked track must refuse");
    assert_eq!(error.code, "guardrail");
    assert!(error.cause.contains("v1"));
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
    store
        .apply(
            "edit.track_lock",
            json!({"track":"v1","on":false}),
            Actor::system(),
            None,
        )
        .unwrap();
    store
        .apply_lowered(
            "edit.insert_linked",
            json!({}),
            Actor::system(),
            None,
            vec![InverseOp {
                verb: "edit._ripple_open_gap".into(),
                args: json!({"exclude_tracks":["a1t"],"at_ms":1000,"duration_ms":1000}),
            }],
            vec![],
        )
        .expect("unlocked ripple succeeds");
}

#[test]
fn ripple_refuses_locked_captions_and_gain_windows() {
    for caption in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = session(dir.path());
        if caption {
            let mut track = store.project.track("v1").unwrap().clone();
            track.id = "cap1".into();
            track.kind = TrackKind::Caption;
            track.clips = vec![Clip::Caption(CaptionClip {
                id: "s1".into(),
                text: "Words".into(),
                style_ref: None,
                range_ms: [500, 1500],
            })];
            track.locked = true;
            store.project.tracks.push(track);
        } else {
            let track = store.project.track_mut("v1").unwrap();
            track.gain_windows.push(cut_core::GainWindow {
                range_ms: [500, 1500],
                db: -3.0,
                attack_ms: 0,
            });
            track.locked = true;
        }
        let before = serde_json::to_vec(&store.project).unwrap();
        let error = store.apply("edit.insert", json!({"asset":"a1","track":"a1t","at_ms":1000,"src_range_ms":[0,1000],"ripple":true}), Actor::system(), None).expect_err("locked content");
        assert_eq!(error.code, "guardrail");
        assert!(error.cause.contains(if caption { "cap1" } else { "v1" }));
        assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
    }
}

#[test]
fn lowered_ripple_refuses_a_sibling_speed_ramp() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store.apply("edit.speed_ramp", json!({"clip":"c1","points":[{"at_ms":0,"factor":1.0},{"at_ms":5000,"factor":4.0},{"at_ms":10000,"factor":1.0}],"segments":40}), Actor::system(), None).unwrap();
    let before = serde_json::to_vec(&store.project).unwrap();
    let result = store.apply_lowered(
        "edit.insert_linked",
        json!({}),
        Actor::system(),
        None,
        vec![InverseOp {
            verb: "edit._ripple_open_gap".into(),
            args: json!({"exclude_tracks":["a1t"],"at_ms":1000,"duration_ms":1000}),
        }],
        vec![],
    );
    assert!(result.is_err());
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
}

#[test]
fn all_track_delete_refuses_a_locked_gain_window_without_clips() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    let track = store.project.track_mut("a1t").unwrap();
    track.gain_windows.push(cut_core::GainWindow {
        range_ms: [3000, 4000],
        db: -3.0,
        attack_ms: 0,
    });
    track.locked = true;
    let before = serde_json::to_vec(&store.project).unwrap();
    let error = store
        .apply(
            "edit.ripple_delete",
            json!({"range_ms":[1000,2000]}),
            Actor::system(),
            None,
        )
        .expect_err("gain window would move");
    assert_eq!(error.code, "guardrail");
    assert!(error.cause.contains("a1t"));
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
}

#[test]
fn single_track_delete_refuses_to_separate_locked_linked_media() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"a1t","at_ms":0,"ripple":false}),
            Actor::system(),
            None,
        )
        .unwrap();
    store
        .apply(
            "edit.track_lock",
            json!({"track":"v1","on":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    assert_ripple_refused(
        &mut store,
        "edit.ripple_delete",
        json!({"track":"a1t","range_ms":[1000,2000]}),
    );
}

#[test]
fn duck_refuses_a_locked_music_track() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store
        .apply(
            "edit.track_lock",
            json!({"track":"a1t", "on":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    let before = serde_json::to_vec(&store.project).unwrap();
    let args =
        json!({"music_track":"a1t", "windows":[{"range_ms":[0,1000], "db":-6.0, "attack_ms":100}]});
    let error = cut_core::apply_edit_verb(&mut store.project, "edit.duck", &args)
        .expect_err("locked music track");
    assert_eq!(error.code, "conflict");
    assert!(error.cause.contains("a1t"));
    assert!(error.suggested_action.unwrap().contains("edit.track_lock"));
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
    store.project.track_mut("a1t").unwrap().locked = false;
    cut_core::apply_edit_verb(&mut store.project, "edit.duck", &args).unwrap();
}

#[test]
fn gain_refuses_a_locked_audio_track() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store
        .apply(
            "edit.track_lock",
            json!({"track":"a1t", "on":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    let before = serde_json::to_vec(&store.project).unwrap();
    let args = json!({"track":"a1t", "db":-6.0});
    let error = cut_core::apply_edit_verb(&mut store.project, "edit.gain", &args)
        .expect_err("locked audio track");
    assert_eq!(error.code, "conflict");
    assert!(error.cause.contains("a1t"));
    assert!(error.suggested_action.unwrap().contains("edit.track_lock"));
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
    store.project.track_mut("a1t").unwrap().locked = false;
    cut_core::apply_edit_verb(&mut store.project, "edit.gain", &args).unwrap();
}

fn assert_snapshot_refused(change: &str) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store.project.tracks[0].locked = true;
    let mut nested = store.project.tracks[0].clone();
    nested.id = "nested-track".into();
    store.project.nests.push(cut_core::Nest {
        id: "nest1".into(),
        name: Some("Nested".into()),
        tracks: vec![nested],
    });
    let mut tracks = store.project.tracks.clone();
    let mut nests = store.project.nests.clone();
    match change {
        "gain" => tracks[0].gain_db = 3.0,
        "unlock" => tracks[0].locked = false,
        "lock" => tracks[1].locked = true,
        "order" => tracks.swap(0, 1),
        "nested" => nests[0].tracks[0].gain_db = 3.0,
        "mute" => tracks[0].muted = true,
        "visible" => tracks[0].visible = false,
        "solo" => tracks[0].solo = true,
        _ => unreachable!(),
    }
    let args = json!({"tracks":tracks, "markers":store.project.markers, "nests":nests});
    let before = serde_json::to_vec(&store.project).unwrap();
    let error = cut_core::apply_edit_verb(&mut store.project, "edit._set_timeline", &args)
        .expect_err(change);
    assert_eq!(error.code, "conflict", "{change}");
    if change == "lock" {
        assert!(error.cause.contains("would lock"));
        assert!(error
            .suggested_action
            .as_deref()
            .unwrap_or("")
            .contains("edit.track_lock"));
    }
    assert_eq!(
        before,
        serde_json::to_vec(&store.project).unwrap(),
        "{change}"
    );
}

#[test]
fn snapshot_refuses_locked_track_gain() {
    assert_snapshot_refused("gain");
}
#[test]
fn snapshot_refuses_unlock() {
    assert_snapshot_refused("unlock");
}
#[test]
fn snapshot_refuses_lock() {
    assert_snapshot_refused("lock");
}
#[test]
fn snapshot_refuses_locked_track_order() {
    assert_snapshot_refused("order");
}
#[test]
fn snapshot_refuses_nested_locked_track() {
    assert_snapshot_refused("nested");
}
#[test]
fn snapshot_refuses_locked_track_flags() {
    for change in ["mute", "visible", "solo"] {
        assert_snapshot_refused(change);
    }
}

#[test]
fn locked_track_refusal_bounds_untrusted_identifier() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    let id = format!("head\n\u{1b}{}", "x".repeat(4994));
    assert_eq!(id.chars().count(), 5000);
    store.project.tracks[0].id = id.clone();
    store.project.tracks[0].locked = true;
    let error = cut_core::apply_edit_verb(
        &mut store.project,
        "edit.remove_track",
        &json!({"track":id}),
    )
    .unwrap_err();
    assert!(error.cause.contains('…'));
    for text in [error.cause, error.suggested_action.unwrap()] {
        assert!(!text.contains('\n') && !text.contains('\u{1b}'));
        assert!(text.chars().count() < 300, "unbounded refusal");
    }
}

#[test]
fn duck_checks_lock_before_resolving_invalid_windows() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store.project.track_mut("a1t").unwrap().locked = true;
    let before = serde_json::to_vec(&store.project).unwrap();
    let error = cut_core::apply_edit_verb(
        &mut store.project,
        "edit.duck",
        &json!({"music_track":"a1t", "against_track":"missing", "windows":"invalid"}),
    )
    .unwrap_err();
    assert_eq!(error.code, "conflict");
    assert!(error.cause.contains("a1t"));
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
}

#[test]
fn removing_media_refuses_nested_clips_in_the_committed_path() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    let mut nested = store.project.tracks[0].clone();
    nested.locked = true;
    nested.id = "nested-video".into();
    store.project.tracks[0].clips.clear();
    store.project.nests.push(cut_core::Nest {
        id: "nest1".into(),
        name: Some("Interview".into()),
        tracks: vec![nested],
    });
    let before = serde_json::to_vec(&store.project).unwrap();
    let error = store
        .record_remove_asset("a1", Actor::system(), None)
        .unwrap_err();
    assert_eq!(error.code, "conflict");
    assert!(
        error.cause.contains("1 clip")
            && error.cause.contains("nested-video")
            && error
                .cause
                .contains("inside the nested sequence 'Interview'")
    );
    assert!(error.suggested_action.unwrap().contains("media.remove"));
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
}

#[test]
fn relink_tracks_list_counts_nested_and_unlocked_uses() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    assert!(cut_core::asset_references::locked_tracks_affected(&store.project, &["a1"]).is_empty());
    let mut nested = store.project.tracks[0].clone();
    nested.id = "inside".into();
    nested.locked = true;
    store.project.nests.push(cut_core::Nest {
        id: "nest1".into(),
        name: Some("Interview".into()),
        tracks: vec![nested],
    });
    assert_eq!(
        cut_core::asset_references::locked_tracks_affected(&store.project, &["a1"]),
        vec![json!({"id":"inside","name":"inside","clip_count":1})]
    );
}

#[test]
fn snapshot_refuses_changes_when_locked_track_ids_repeat() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store.project.tracks[0].locked = true;
    store.project.tracks[1] = store.project.tracks[0].clone();
    let mut tracks = store.project.tracks.clone();
    tracks[1].gain_db = 6.0;
    let before = serde_json::to_vec(&store.project).unwrap();
    let args = json!({"tracks":tracks,"markers":store.project.markers});
    let error =
        cut_core::apply_edit_verb(&mut store.project, "edit._set_timeline", &args).unwrap_err();
    assert_eq!(error.code, "conflict");
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
}

#[test]
fn snapshot_refuses_changes_when_nested_ids_repeat() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    let mut nested = store.project.tracks[0].clone();
    nested.locked = true;
    let nest = cut_core::Nest {
        id: "repeated".into(),
        name: None,
        tracks: vec![nested],
    };
    store.project.nests = vec![nest.clone(), nest];
    let mut nests = store.project.nests.clone();
    nests[1].tracks[0].gain_db = 6.0;
    let before = serde_json::to_vec(&store.project).unwrap();
    let args = json!({"tracks":store.project.tracks,"markers":store.project.markers,"nests":nests});
    let error =
        cut_core::apply_edit_verb(&mut store.project, "edit._set_timeline", &args).unwrap_err();
    assert_eq!(error.code, "conflict");
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
}

#[test]
fn media_reference_walk_keeps_repeated_inactive_sequence_ids() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store.project.ensure_sequence_bank();
    let inactive = store.project.sequences[0].clone();
    store.project.sequences.push(inactive);
    store.project.tracks[0].clips.clear();
    let references = cut_core::asset_references::references(&store.project, "a1");
    assert_eq!(references.len(), 1);
    assert_eq!(references[0].track.id, "v1");
}

#[test]
fn undo_refuses_removing_an_asset_used_only_inside_an_inactive_nest() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = ProjectStore::create(dir.path(), "motion-nest", None).unwrap();
    let asset = Asset {
        path: "/testdata/clip.mp4".into(),
        hash: "sha256:test".into(),
        probe: Some(json!({"duration_ms":10000, "width":1920, "height":1080})),
        transcript: None,
        perception: None,
        proxy: None,
        filmstrip: None,
    };
    store
        .apply_atomic_media_insert_plan(
            &"d".repeat(64),
            vec![asset],
            vec![json!({"track":"v1","at_ms":0,"src_range_ms":[0,1000]})],
            Actor::system(),
            None,
        )
        .unwrap();
    store
        .sequence_create("Nested use", true, Actor::system(), None)
        .unwrap();
    store
        .apply(
            "edit.nest",
            json!({"clips":["c1"], "name":"Interview"}),
            Actor::system(),
            None,
        )
        .unwrap();
    store
        .sequence_switch("seq1", Actor::system(), None)
        .unwrap();
    let before = serde_json::to_vec(&store.project).unwrap();
    let before_log = std::fs::read(store.dir.join("ops.jsonl")).unwrap();
    let error = store
        .undo(Actor::system())
        .expect_err("an inactive nested clip still uses the asset");
    assert_eq!(error.code, "guardrail");
    assert!(error.message.contains("cannot remove Motion asset"));
    assert_eq!(before, serde_json::to_vec(&store.project).unwrap());
    assert_eq!(
        before_log,
        std::fs::read(store.dir.join("ops.jsonl")).unwrap()
    );
}

#[test]
fn nested_matte_background_is_a_live_reference() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    let background = store.project.assets["a1"].clone();
    store.project.assets.insert("background".into(), background);
    let mut nested = store.project.tracks[0].clone();
    nested.id = "inside".into();
    nested.locked = true;
    if let Clip::Media(clip) = &mut nested.clips[0] {
        clip.matte = Some(
            serde_json::from_value(
                json!({"mode":"replace","bg":{"type":"asset","asset":"background"}}),
            )
            .unwrap(),
        );
    } else {
        panic!("expected media");
    }
    store.project.tracks[0].clips.clear();
    store.project.nests.push(cut_core::Nest {
        id: "nest".into(),
        name: Some("Interview".into()),
        tracks: vec![nested],
    });
    let error = store
        .record_remove_asset("background", Actor::system(), None)
        .unwrap_err();
    assert!(
        error.cause.contains("replaced background") && error.cause.contains("inside"),
        "{}",
        error.cause
    );
    assert_eq!(
        cut_core::asset_references::locked_tracks_affected(&store.project, &["background"]),
        vec![json!({"id":"inside","name":"inside","clip_count":1})]
    );
}

#[test]
fn media_removal_cause_has_a_total_bound() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    let track = store.project.tracks[0].clone();
    store.project.tracks = (0..30)
        .map(|i| {
            let mut t = track.clone();
            t.id = format!("{i:03}{}", "x".repeat(200));
            t
        })
        .collect();
    let error = store
        .record_remove_asset("a1", Actor::system(), None)
        .unwrap_err();
    assert!(error.cause.len() < 600, "{} bytes", error.cause.len());
    assert!(error.cause.contains("and 25 more"), "{}", error.cause);
}

#[test]
fn locked_track_disclosure_caps_rows_and_cleans_names() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    let track = store.project.tracks[0].clone();
    store.project.tracks = (0..205)
        .map(|i| {
            let mut track = track.clone();
            track.id = format!("{i:03}\n{}", "x".repeat(200));
            track.locked = true;
            track
        })
        .collect();
    let rows = cut_core::asset_references::locked_tracks_affected(&store.project, &["a1"]);
    assert_eq!(rows.len(), 200);
    assert!(rows[0]["id"].as_str().unwrap().contains('\n'));
    let name = rows[0]["name"].as_str().unwrap();
    assert!(!name.contains('\n') && name.chars().count() <= 80);
}

#[test]
fn ripple_refusal_bounds_many_locked_track_names() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    let original = store.project.tracks[0].clone();
    for i in 0..30 {
        let mut track = original.clone();
        track.id = format!("locked-{i:02}-{}", "x".repeat(100));
        track.locked = true;
        store.project.tracks.push(track);
    }
    let error = store.apply("edit.insert", json!({"asset":"a1", "track":"a1t", "at_ms":5000, "src_range_ms":[0,1000], "ripple":true}), Actor::system(), None).unwrap_err();
    assert!(error.cause.len() < 600, "{} bytes", error.cause.len());
    assert!(error.cause.contains("and 25 more"), "{}", error.cause);
    assert!(error.suggested_action.unwrap().len() < 600);
}

#[test]
fn removal_keeps_assets_used_by_recordings_and_transcript_ranges() {
    for field in ["recording", "camera", "transcript", "inactive transcript"] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = session(dir.path());
        store.project.tracks[0].clips.clear();
        if field == "recording" || field == "camera" {
            let take = json!({"id":"take", "capture_folder":"capture", "source":"source", "events":"events", "pending_plan":"p", "applied_plan":"p", "clip_ids":[], "asset": if field == "recording" {"a1"} else {"other"}, "camera_asset": if field == "camera" {Some("a1")} else {None}, "segments":[]});
            store
                .project
                .recordings
                .push(serde_json::from_value(take).unwrap());
        } else {
            let ignore = cut_core::TranscriptIgnore {
                asset: "a1".into(),
                word_range: [0, 1],
            };
            if field == "transcript" {
                store.project.transcript_ignores.push(ignore);
            } else {
                store.project.ensure_sequence_bank();
                let mut sequence = store.project.sequences[0].clone();
                sequence.id = "inactive".into();
                sequence.transcript_ignores.push(ignore);
                store.project.sequences.push(sequence);
            }
        }
        assert!(
            store
                .record_remove_asset("a1", Actor::system(), None)
                .is_err(),
            "{field} must keep its asset"
        );
    }
}

#[test]
fn project_model_changes_require_an_asset_reference_census() {
    use sha2::{Digest, Sha256};
    // All source files defining persistent project-model types are pinned.
    // Even a newly added optional field or a new module reference requires a
    // renewed census and marker coverage before this test can be updated.
    let models = [
        (
            "types.rs",
            include_str!("../src/types.rs"),
            "cf85b07a0f582c3541c3b9e409005186d6d51cd9a2c36214b1aaaca7936cfb3f",
        ),
        (
            "types/speed_ramp.rs",
            include_str!("../src/types/speed_ramp.rs"),
            "0198349bada6f3082353da133079507c47d95c13ed9f94cdceb444d15fe9a12c",
        ),
        (
            "recording.rs",
            include_str!("../src/recording.rs"),
            "9507015ab972d30b8d2fa4616f3dd9739d27f2f1fbf1dda089448dad7ba445f8",
        ),
        (
            "clip_markers.rs",
            include_str!("../src/clip_markers.rs"),
            "5e532c80c48fe5872b628fce7640e162c516cf8a054c7e697a9239c2012d2899",
        ),
        (
            "keyframe_window.rs",
            include_str!("../src/keyframe_window.rs"),
            "a69142d74c38222b4923a3e7c0a466b230e7875146dd2a4b8cc185455e034ce3",
        ),
        (
            "record-core/camera.rs",
            include_str!("../../recorder/record-core/src/camera.rs"),
            "0fb6b046fae22c569ae8e49f2959ca4240e4111ab34937728c09f25411e8220e",
        ),
    ];
    for (name, source, expected) in models {
        assert_eq!(format!("{:x}", Sha256::digest(source.as_bytes())), expected, "Project model {name} changed: recensus asset references and update the marker tests before updating this fingerprint");
    }
}

#[test]
fn inactive_sequence_nested_matte_background_is_live() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    let background = store.project.assets["a1"].clone();
    store.project.assets.insert("background".into(), background);
    let mut nested = store.project.tracks[0].clone();
    nested.id = "inactive-nested".into();
    nested.locked = true;
    if let Clip::Media(clip) = &mut nested.clips[0] {
        clip.matte = Some(
            serde_json::from_value(
                json!({"mode":"replace","bg":{"type":"asset","asset":"background"}}),
            )
            .unwrap(),
        );
    } else {
        panic!("expected media");
    }
    store.project.tracks[0].clips.clear();
    store.project.ensure_sequence_bank();
    let mut inactive = store.project.sequences[0].clone();
    inactive.id = "inactive".into();
    inactive.nests.push(cut_core::Nest {
        id: "nest".into(),
        name: None,
        tracks: vec![nested],
    });
    store.project.sequences.push(inactive);
    let error = store
        .record_remove_asset("background", Actor::system(), None)
        .unwrap_err();
    assert!(error.cause.contains("replaced background") && error.cause.contains("inactive-nested"));
    assert_eq!(
        cut_core::asset_references::locked_tracks_affected(&store.project, &["background"]),
        vec![json!({"id":"inactive-nested","name":"inactive-nested","clip_count":1})]
    );
}

#[test]
fn relinking_multiple_assets_counts_each_clip_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    store.project.tracks[0].locked = true;
    if let Clip::Media(clip) = &mut store.project.tracks[0].clips[0] {
        clip.matte = Some(
            serde_json::from_value(
                json!({"mode":"replace","bg":{"type":"asset","asset":"background"}}),
            )
            .unwrap(),
        );
    }
    assert_eq!(
        cut_core::asset_references::locked_tracks_affected(&store.project, &["a1", "background"]),
        vec![json!({"id":"v1","name":"v1","clip_count":1})]
    );
}

#[test]
fn serialized_project_keeps_every_asset_use_in_the_census() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    if let Clip::Media(clip) = &mut store.project.tracks[0].clips[0] {
        clip.asset = "source-marker".into();
        clip.matte = Some(
            serde_json::from_value(
                json!({"mode":"replace", "bg":{"type":"asset", "asset":"background-marker"}}),
            )
            .unwrap(),
        );
    }
    store.project.recordings.push(serde_json::from_value(json!({
        "id":"take", "capture_folder":"capture", "source":"source", "events":"events", "pending_plan":"p", "applied_plan":"p", "clip_ids":[], "asset":"recording-marker", "camera_asset":"camera-marker", "segments":[]
    })).unwrap());
    store
        .project
        .transcript_ignores
        .push(cut_core::TranscriptIgnore {
            asset: "transcript-marker".into(),
            word_range: [0, 1],
        });
    let roundtrip: cut_core::Project =
        serde_json::from_slice(&serde_json::to_vec(&store.project).unwrap()).unwrap();
    for id in [
        "source-marker",
        "background-marker",
        "recording-marker",
        "camera-marker",
        "transcript-marker",
    ] {
        assert!(
            cut_core::asset_references::require_unused(&roundtrip, id).is_err(),
            "{id} was missed"
        );
    }
}

#[test]
fn removal_cause_bounds_multibyte_track_and_nest_names() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    let mut track = store.project.tracks[0].clone();
    track.id = "画".repeat(300);
    store.project.tracks[0].clips.clear();
    store.project.nests = (0..10)
        .map(|i| cut_core::Nest {
            id: format!("nest-{i}"),
            name: Some(format!("{i}{}", "映".repeat(300))),
            tracks: vec![track.clone()],
        })
        .collect();
    let error = store
        .record_remove_asset("a1", Actor::system(), None)
        .unwrap_err();
    assert!(error.cause.len() < 600, "{} bytes", error.cause.len());
    assert!(error.cause.contains("more"), "{}", error.cause);
}
