//! Serialized media dependencies and derived settings that describe them.
use super::session;
use cut_core::{
    asset_references, edit, rebuild_from_log, Actor, Asset, Clip, InverseOp, Project, ProjectStore,
    TrackKind,
};
use serde_json::json;

#[test]
fn serialized_project_keeps_every_asset_use_in_the_census() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    let camera_radius = cut_core::Keyframe {
        param: cut_core::KfParam::CornerRadius,
        lead_in: None,
        points: vec![cut_core::KfPoint {
            t_ms: 0,
            value: 0.125,
        }],
        interp: cut_core::KfInterp::Hold,
    };
    if let Clip::Media(clip) = &mut store.project.tracks[0].clips[0] {
        clip.asset = "source-marker".into();
        clip.keyframes.push(camera_radius.clone());
        clip.transform = Some(
            serde_json::from_value(json!({
                "x":0.1,"y":0.2,"scale":0.3,"shape":"circle",
                "ring":{"width":0.02,"colour":"#ffffffe6"}
            }))
            .unwrap(),
        );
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
    let Clip::Media(clip) = &roundtrip.tracks[0].clips[0] else {
        panic!("the camera mask belongs to the serialized media clip");
    };
    assert_eq!(clip.keyframes.as_slice(), &[camera_radius]);
    let ring = clip.transform.as_ref().unwrap().ring.as_ref().unwrap();
    assert_eq!(ring.colour, "#ffffffe6");
    asset_references::require_unused(&roundtrip, &ring.colour).unwrap();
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
fn sync_links_describe_clip_pairs_without_owning_the_media() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = session(dir.path());
    edit::insert(&mut store.project, "a1", "a1t", 0, Some([0, 10000]), false).unwrap();
    store.project.sync_links = serde_json::from_value(json!([
        {"video_clip":"c1","audio_clip":"c2","asset":"a1"}
    ]))
    .unwrap();
    let mut project: Project =
        serde_json::from_slice(&serde_json::to_vec(&store.project).unwrap()).unwrap();
    assert_eq!(project.sync_links.len(), 1);
    assert_eq!(asset_references::references(&project, "a1").len(), 2);

    // A stale link in a snapshot cannot make deleted clips consumers again.
    project.track_mut("v1").unwrap().clips.clear();
    project.track_mut("a1t").unwrap().clips.clear();
    asset_references::require_unused(&project, "a1").unwrap();
}

fn movie(hex: &str) -> Asset {
    let digest = hex.repeat(64);
    serde_json::from_value(json!({
        "path": format!("media/sha256/{digest}.mov"),
        "hash": format!("sha256:{digest}"),
    }))
    .unwrap()
}

fn packaged_overlays(dir: &std::path::Path) -> ProjectStore {
    let mut store = ProjectStore::create(dir, "copy", None).unwrap();
    let mut project = store.project.clone();
    for (track, id, hex) in [
        ("title1", "title-marker", "a"),
        ("title2", "shape-marker", "b"),
    ] {
        project.assets.insert(id.into(), movie(hex));
        edit::add_track(&mut project, TrackKind::Video, Some(track)).unwrap();
        edit::insert(&mut project, id, track, 0, Some([0, 400]), false).unwrap();
    }
    project.portable_overlays = serde_json::from_value(json!({
        "c1": {"asset":"title-marker","args":{"text":"text-marker","range_ms":[0,400]}},
        "c2": {"asset":"shape-marker","args":{"shape":"rect","text":"label-marker","range_ms":[0,400]}}
    })).unwrap();
    store
        .record_portable_snapshot(project, "package.manifest.json", Actor::system())
        .unwrap();
    store
}

fn assert_primary(project: &Project, id: &str, clip: &str, track: &str) {
    let refs = asset_references::references(project, id);
    assert_eq!(refs.len(), 1, "{id}");
    assert!(refs[0].primary);
    assert_eq!(refs[0].clip.id, clip);
    assert_eq!(refs[0].track.id, track);
    assert!(asset_references::require_unused(project, id).is_err());
}

#[test]
fn portable_settings_annotate_each_primary_movie_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = packaged_overlays(dir.path());
    let mut project: Project =
        serde_json::from_slice(&serde_json::to_vec(&store.project).unwrap()).unwrap();
    for (id, clip, track, text) in [
        ("title-marker", "c1", "title1", "text-marker"),
        ("shape-marker", "c2", "title2", "label-marker"),
    ] {
        project.track_mut(track).unwrap().locked = true;
        let overlay = &project.portable_overlays[clip];
        assert_eq!(overlay.asset, id);
        assert_eq!(overlay.args["text"], text);
        let digest = overlay.source_sha256.as_deref().unwrap();
        assert_eq!(digest, project.assets[id].hash);
        assert!(project.is_portable_overlay(id));
        assert_primary(&project, id, clip, track);
        assert_eq!(
            asset_references::locked_tracks_affected(&project, &[id]),
            vec![json!({"id":track,"name":track,"clip_count":1})]
        );
        for marker in [clip, text, digest] {
            asset_references::require_unused(&project, marker).unwrap();
        }
    }
}

#[test]
fn portable_history_does_not_retain_a_replaced_or_deleted_movie() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = packaged_overlays(dir.path());
    let baseline = store.project.portable_overlays.clone();
    store
        .record_import(
            Some("updated-marker".into()),
            movie("c"),
            Actor::system(),
            None,
        )
        .unwrap();
    store
        .apply_lowered(
            "title.update",
            json!({"clip":"c1","text":"Updated"}),
            Actor::system(),
            None,
            vec![InverseOp {
                verb: "edit.set_asset".into(),
                args: json!({"clip":"c1","asset":"updated-marker"}),
            }],
            vec![],
        )
        .unwrap();
    assert_primary(&store.project, "updated-marker", "c1", "title1");
    store
        .record_remove_asset("title-marker", Actor::system(), None)
        .unwrap();

    // A changed relink invalidates the settings but keeps the live clip's dependency.
    store
        .record_relink_asset(
            "shape-marker",
            "changed.mov",
            &movie("d").hash,
            true,
            Actor::system(),
            None,
        )
        .unwrap();
    assert!(!store.project.is_portable_overlay("shape-marker"));
    assert_primary(&store.project, "shape-marker", "c2", "title2");
    assert!(store
        .record_remove_asset("shape-marker", Actor::system(), None)
        .is_err());
    store
        .apply(
            "edit.ripple_delete",
            json!({"track":"title2","range_ms":[0,400]}),
            Actor::system(),
            None,
        )
        .unwrap();
    store
        .record_remove_asset("shape-marker", Actor::system(), None)
        .unwrap();
    let replay = rebuild_from_log(&store.log.read_all().unwrap()).unwrap();
    assert_eq!(replay, store.project);
    assert_eq!(replay.portable_overlays, baseline);
    for id in ["title-marker", "shape-marker"] {
        assert!(!replay.assets.contains_key(id));
        asset_references::require_unused(&replay, id).unwrap();
    }
    assert_primary(&replay, "updated-marker", "c1", "title1");
}
