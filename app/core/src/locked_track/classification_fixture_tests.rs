//! Exercise each classified live edit against a project with real locked clips.
use crate::{
    store::apply_edit_verb, Actor, Asset, CaptionClip, Clip, Project, ProjectStore, TrackKind,
};
use serde_json::{json, Value};

fn fixture() -> Project {
    let dir = tempfile::tempdir().unwrap();
    let mut store = ProjectStore::create(dir.path(), "lock-classification", None).unwrap();
    store
        .record_import(
            None,
            Asset {
                full_file_digest: None,
                path: "/testdata/clip.mp4".into(),
                hash: "sha256:test".into(),
                probe: Some(json!({"duration_ms":10000,"width":1920,"height":1080})),
                transcript: None,
                perception: None,
                proxy: None,
                filmstrip: None,
            },
            Actor::system(),
            None,
        )
        .unwrap();
    store
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"v1","at_ms":0,"ripple":false}),
            Actor::system(),
            None,
        )
        .unwrap();
    store
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"a1t","at_ms":0,"src_range_ms":[0,1000],"ripple":false}),
            Actor::system(),
            None,
        )
        .unwrap();
    for at_ms in [3000, 6000] {
        store
            .apply(
                "edit.split",
                json!({"track":"v1","at_ms":at_ms}),
                Actor::system(),
                None,
            )
            .unwrap();
    }
    store
        .apply(
            "edit.add_track",
            json!({"id":"v2","kind":"video"}),
            Actor::system(),
            None,
        )
        .unwrap();
    assert_eq!(store.project.track("v1").unwrap().clips[1].id(), Some("c3"));
    let mut caption = store.project.track("v1").unwrap().clone();
    caption.id = "cap1".into();
    caption.kind = TrackKind::Caption;
    caption.clips = vec![Clip::Caption(CaptionClip {
        id: "s1".into(),
        text: "before".into(),
        style_ref: None,
        range_ms: [0, 1000],
    })];
    store.project.tracks.push(caption);
    store.project
}

// Each case is an actual live-entry input. Publicly required fields are checked
// below; lowered internal verbs use the exact shape their producer commits.
fn cases(name: &str, class: &str, project: &Project) -> Vec<(Value, &'static str)> {
    let ripple = class == "GUARDED-RIPPLE";
    let one = match name {
        "edit.split" => (json!({"track":"v1","at_ms":5000}), "v1"),
        "edit.ripple_delete" => (json!({"range_ms":[500,2000]}), "v1"),
        "edit.trim" => (json!({"clip":"c1","src_in_ms":100}), "v1"),
        "edit.speed" => (json!({"clip":"c1","factor":1.5}), "v1"),
        "edit.speed_ramp" => (json!({"clip":"c1","points":[]}), "v1"),
        "edit.move" if ripple => (
            json!({"clip":"c2","to_track":"a1t","at_ms":1000,"ripple":true}),
            "v1",
        ),
        "edit.move" => (json!({"clip":"c1","to_track":"v2","at_ms":0}), "v1"),
        "edit._ripple_open_gap" => (
            json!({"at_ms":1000,"duration_ms":500,"exclude_tracks":[]}),
            "v1",
        ),
        "edit.insert" if ripple => (
            json!({"asset":"a1","track":"a1t","at_ms":1000,"src_range_ms":[0,1000],"ripple":true}),
            "v1",
        ),
        "edit.insert" => (
            json!({"asset":"a1","track":"v1","at_ms":10000,"src_range_ms":[0,1000],"ripple":false}),
            "v1",
        ),
        "edit.overwrite" => (
            json!({"asset":"a1","video_track":"v1","at_ms":0,"src_range_ms":[0,1000]}),
            "v1",
        ),
        "edit.duplicate" if ripple => (json!({"clip":"c2","ripple":true}), "v1"),
        "edit.duplicate" => (json!({"clip":"c1"}), "v1"),
        "edit.nest" => (json!({"clips":["c1"]}), "v1"),
        "edit.replace" => (
            json!({"target_clip":"c1","clip":"c1","asset":"a1","source_in_ms":0,"source_out_ms":10000}),
            "v1",
        ),
        "edit.fit_to_fill" => (
            json!({"asset":"a1","track":"v1","at_ms":10000,"slot_ms":1000,"src_range_ms":[0,1000]}),
            "v1",
        ),
        "edit.gain" => (json!({"clip":"c2","db":-3.0}), "a1t"),
        "edit.remove_track" => (json!({"track":"v1","force":true}), "v1"),
        "edit.slip" => (json!({"clip":"c1","by_ms":100}), "v1"),
        "edit.roll" => (json!({"track":"v1","at_ms":3000,"by_ms":100}), "v1"),
        "edit.slide_edit" => (json!({"clip":"c3","by_ms":100}), "v1"),
        "edit.transform" => (json!({"clip":"c1","x":0.1,"scale":0.5}), "v1"),
        "edit.crop" => (json!({"clip":"c1","x":0,"y":0,"w":100,"h":100}), "v1"),
        "edit.grade" => (json!({"clip":"c1","brightness":0.2}), "v1"),
        "edit.grade_stack" => (json!({"clip":"c1","grades":[]}), "v1"),
        "edit.grade_window" => (json!({"clip":"c1","enabled":false}), "v1"),
        "edit.color_space" => (json!({"clip":"c1"}), "v1"),
        "edit.matte" => (json!({"clip":"c1","enabled":false}), "v1"),
        "edit.effect" => (json!({"clip":"c1","effects":[]}), "v1"),
        "edit.reverse" => (json!({"clip":"c1"}), "v1"),
        "edit.stabilize" => (json!({"clip":"c1"}), "v1"),
        "edit.freeze" => (json!({"clip":"c1","at_ms":0}), "v1"),
        "edit.animate" => (json!({"clip":"c1","enabled":false}), "v1"),
        "edit.keyframe" => (json!({"clip":"c1","param":"opacity","points":[]}), "v1"),
        "edit.add_mask" => (json!({"clip":"c1","enabled":false}), "v1"),
        "edit.redact" => (json!({"clip":"c1","enabled":false}), "v1"),
        "edit.eq" => (json!({"clip":"c2","enabled":false}), "a1t"),
        "edit.crossfade" => (json!({"track":"v1","at_ms":3000,"duration_ms":500}), "v1"),
        "captions.set_range" => (json!({"clip":"s1","range_ms":[100,2000]}), "cap1"),
        "captions.set_text" => (json!({"clip":"s1","text":"changed"}), "cap1"),
        "edit.set_asset" => (json!({"clip":"c1","asset":"a1"}), "v1"),
        "edit.duck" => (
            json!({"music_track":"a1t","against_track":"v1","db":-6.0,"windows":[{"range_ms":[0,1000],"db":-6.0,"attack_ms":100}]}),
            "a1t",
        ),
        "edit.fade" => (json!({"clip":"c1","in_ms":500}), "v1"),
        "edit.mute_range" => (json!({"clip":"c2","range_ms":[100,500]}), "a1t"),
        "edit._set_timeline" => {
            let mut tracks = project.tracks.clone();
            tracks
                .iter_mut()
                .find(|track| track.id == "v1")
                .unwrap()
                .clips
                .clear();
            (json!({"tracks":tracks,"markers":project.markers}), "v1")
        }
        "edit._set_clip_markers" => (json!({"clip":"c1","markers":[]}), "v1"),
        other => panic!("{other}: guarded live verb has no locked-project fixture"),
    };
    let mut result = vec![one];
    if name == "edit.fade" {
        result.push((json!({"track":"v1","in_ms":500}), "v1"));
    }
    if name == "edit.gain" {
        result.push((json!({"track":"a1t","db":-3.0}), "a1t"));
    }
    if name == "edit.move" {
        result.push((json!({"clip":"c1","to_track":"v2","at_ms":0}), "v2"));
        result.push((
            json!({"clip":"c2","to_track":"a1t","at_ms":1000,"ripple":true}),
            "v1",
        ));
    }
    if name == "edit.overwrite" {
        result.push((
            json!({"asset":"a1","audio_track":"a1t","at_ms":0,"src_range_ms":[0,1000]}),
            "a1t",
        ));
    }
    if name == "edit.insert" {
        result.push((
            json!({"asset":"a1","track":"a1t","at_ms":1000,"src_range_ms":[0,1000],"ripple":true}),
            "v1",
        ));
    }
    if name == "edit.duplicate" {
        result.push((json!({"clip":"c2","ripple":true}), "v1"));
    }
    result
}

fn public_required_fields(name: &str, args: &Value, schema: &Value) {
    if let Some(spec) = schema["verbs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|verb| verb["name"].as_str() == Some(name))
    {
        for field in spec["args"]["required"].as_array().into_iter().flatten() {
            let field = field.as_str().unwrap();
            assert!(
                args.get(field).is_some(),
                "{name}: fixture misses required {field}"
            );
        }
    }
}

#[test]
fn every_live_guarded_verb_preserves_locked_tracks() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let schema: Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("schema/verbs.json")).unwrap())
            .unwrap();
    let rows: Vec<Value> = serde_json::from_str(
        &std::fs::read_to_string(root.join("app/core/src/locked_track/classification.json"))
            .unwrap(),
    )
    .unwrap();
    let live = super::classification_tests::live_verbs();
    let base = fixture();
    for row in rows {
        let name = row["verb"].as_str().unwrap();
        let class = row["class"].as_str().unwrap();
        if !live.contains(name) || !matches!(class, "GUARDED-BY-TARGET" | "GUARDED-RIPPLE") {
            continue;
        }
        for (args, target) in cases(name, class, &base) {
            public_required_fields(name, &args, &schema);
            let mut unlocked = base.clone();
            apply_edit_verb(&mut unlocked, name, &args)
                .unwrap_or_else(|error| panic!("{name}: fixture fails unlocked: {error}"));
            let mut project = base.clone();
            project.track_mut(target).unwrap().locked = true;
            let before = serde_json::to_vec(&project).unwrap();
            let skips_locked_sibling = name == "edit._ripple_open_gap"
                || (name == "edit.ripple_delete" && args["track"].is_null())
                || args["ripple"].as_bool() == Some(true);
            let result = apply_edit_verb(&mut project, name, &args);
            if skips_locked_sibling {
                let effects =
                    result.unwrap_or_else(|error| panic!("{name}: ripple failed: {error}"));
                let mut expected = base.track(target).unwrap().clone();
                expected.locked = true;
                assert_eq!(
                    project.track(target),
                    Some(&expected),
                    "{name}: changed locked track"
                );
                assert!(
                    effects
                        .iter()
                        .any(|effect| effect.detail.get("locked_tracks_unchanged")
                            == Some(&json!([target]))),
                    "{name}: locked track was not named"
                );
                continue;
            }
            let error = match result {
                Err(error) => error,
                Ok(_) => panic!("{name}: edit changed locked track {target}"),
            };
            assert!(
                matches!(error.code.as_str(), "conflict" | "guardrail"),
                "{name}: expected lock refusal, got {}: {}",
                error.code,
                error.cause
            );
            assert!(
                error.cause.contains(target) && error.cause.contains("locked"),
                "{name}: {}",
                error.cause
            );
            let action = error
                .suggested_action
                .unwrap_or_else(|| panic!("{name}: lock refusal needs a next action"));
            assert!(
                action.contains("edit.track_lock")
                    && action.contains(target)
                    && action.contains("on:false"),
                "{name}: {action}"
            );
            assert_eq!(
                before,
                serde_json::to_vec(&project).unwrap(),
                "{name}: refusal changed project"
            );
        }
    }
}
