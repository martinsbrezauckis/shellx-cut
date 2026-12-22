//! Linked paste and replacement regression cases.

use super::linked_insert::{linked_args, linked_insert_state, muxed_asset};
use super::*;

#[tokio::test]
async fn paste_subrange_keeps_linked_audio_window_and_one_undo() {
    let state = linked_insert_state("linked-paste-subrange").await;
    let inserted = dispatch(
        &state,
        "edit.insert_linked",
        linked_args("v1", "a1t"),
        test_actor(),
    )
    .await;
    assert!(inserted.ok, "{:?}", inserted.error);
    let video_id = inserted.result.unwrap()["video_clip_id"]
        .as_str()
        .unwrap()
        .to_string();
    let pasted = dispatch(
        &state,
        "edit.paste",
        json!({
            "clip": video_id, "to_track": "v1", "at_ms": 3_000,
            "src_range_ms": [300, 600], "ripple": false, "link_audio": true,
        }),
        test_actor(),
    )
    .await;
    assert!(pasted.ok, "{:?}", pasted.error);
    let guard = state.project.read().await;
    let project = &guard.as_ref().unwrap().project;
    for track in ["v1", "a1t"] {
        let ranges: Vec<_> = project
            .track(track)
            .unwrap()
            .clips
            .iter()
            .filter_map(|clip| match clip {
                cut_core::Clip::Media(m) => Some((m.src_in_ms, m.src_out_ms)),
                _ => None,
            })
            .collect();
        assert_eq!(ranges, vec![(100, 1_100), (300, 600)], "{track}");
    }
    drop(guard);
    let undone = dispatch(&state, "project.undo", json!({}), test_actor()).await;
    assert!(undone.ok, "{:?}", undone.error);
    let guard = state.project.read().await;
    for track in ["v1", "a1t"] {
        assert_eq!(
            guard
                .as_ref()
                .unwrap()
                .project
                .track(track)
                .unwrap()
                .clips
                .iter()
                .filter(|c| matches!(c, cut_core::Clip::Media(_)))
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn replace_linked_pair_refuses_locked_audio_before_video_changes() {
    let state = linked_insert_state("linked-replace-locked").await;
    {
        let mut guard = state.project.write().await;
        let mut replacement = muxed_asset();
        replacement.path = "/fixture/replacement.mp4".into();
        replacement.hash = "sha256:replacement".into();
        guard
            .as_mut()
            .unwrap()
            .record_import(Some("a2".into()), replacement, test_actor(), None)
            .unwrap();
    }
    let inserted = dispatch(
        &state,
        "edit.insert_linked",
        linked_args("v1", "a1t"),
        test_actor(),
    )
    .await;
    assert!(inserted.ok, "{:?}", inserted.error);
    let video_id = inserted.result.unwrap()["video_clip_id"]
        .as_str()
        .unwrap()
        .to_string();
    let locked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"a1t", "on":true}),
        test_actor(),
    )
    .await;
    assert!(locked.ok, "{:?}", locked.error);
    let before_ops = state
        .project
        .read()
        .await
        .as_ref()
        .unwrap()
        .log
        .read_all()
        .unwrap()
        .len();
    let refused = dispatch(
        &state,
        "edit.replace",
        json!({"target_clip":video_id,"asset":"a2","link_audio":true}),
        test_actor(),
    )
    .await;
    assert!(!refused.ok, "locked linked audio was partially replaced");
    let guard = state.project.read().await;
    assert_eq!(
        guard.as_ref().unwrap().log.read_all().unwrap().len(),
        before_ops
    );
    for track in ["v1", "a1t"] {
        let asset = guard
            .as_ref()
            .unwrap()
            .project
            .track(track)
            .unwrap()
            .clips
            .iter()
            .find_map(|c| match c {
                cut_core::Clip::Media(m) => Some(m.asset.as_str()),
                _ => None,
            })
            .unwrap();
        assert_eq!(asset, "a1");
    }
    drop(guard);
    let unlocked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"a1t", "on":false}),
        test_actor(),
    )
    .await;
    assert!(unlocked.ok, "{:?}", unlocked.error);
    let replaced = dispatch(
        &state,
        "edit.replace",
        json!({"target_clip":video_id,"asset":"a2","link_audio":true}),
        test_actor(),
    )
    .await;
    assert!(replaced.ok, "{:?}", replaced.error);
    assert!(replaced.result.unwrap()["linked_audio"].is_object());
    let undone = dispatch(&state, "project.undo", json!({}), test_actor()).await;
    assert!(undone.ok, "{:?}", undone.error);
    let guard = state.project.read().await;
    for track in ["v1", "a1t"] {
        let asset = guard
            .as_ref()
            .unwrap()
            .project
            .track(track)
            .unwrap()
            .clips
            .iter()
            .find_map(|c| match c {
                cut_core::Clip::Media(m) => Some(m.asset.as_str()),
                _ => None,
            })
            .unwrap();
        assert_eq!(asset, "a1", "{track} should undo with its linked partner");
    }
}

#[tokio::test]
async fn paste_whole_linked_pair_and_video_only_keep_existing_contract() {
    let state = linked_insert_state("linked-paste-whole").await;
    let inserted = dispatch(
        &state,
        "edit.insert_linked",
        linked_args("v1", "a1t"),
        test_actor(),
    )
    .await;
    assert!(inserted.ok, "{:?}", inserted.error);
    let clip = inserted.result.unwrap()["video_clip_id"]
        .as_str()
        .unwrap()
        .to_string();
    for (at, linked) in [(3_000, true), (5_000, false)] {
        let pasted = dispatch(
            &state,
            "edit.paste",
            json!({"clip":clip,"to_track":"v1","at_ms":at,"ripple":false,"link_audio":linked}),
            test_actor(),
        )
        .await;
        assert!(pasted.ok, "{:?}", pasted.error);
    }
    let guard = state.project.read().await;
    let project = &guard.as_ref().unwrap().project;
    let v: Vec<_> = project
        .track("v1")
        .unwrap()
        .clips
        .iter()
        .filter_map(|c| match c {
            cut_core::Clip::Media(m) => Some((m.src_in_ms, m.src_out_ms)),
            _ => None,
        })
        .collect();
    let a: Vec<_> = project
        .track("a1t")
        .unwrap()
        .clips
        .iter()
        .filter_map(|c| match c {
            cut_core::Clip::Media(m) => Some((m.src_in_ms, m.src_out_ms)),
            _ => None,
        })
        .collect();
    assert_eq!(v, vec![(100, 1_100); 3]);
    assert_eq!(a, vec![(100, 1_100); 2]);
}
