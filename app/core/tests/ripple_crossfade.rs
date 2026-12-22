use cut_core::{edit, edl, Clip, Project, ProjectSettings};

fn project() -> Project {
    let mut project = Project::new("crossfade cut", ProjectSettings::default());
    for (track_id, prefix) in [("v1", "v"), ("a1t", "a")] {
        let track = project.track_mut(track_id).unwrap();
        for (suffix, start, end) in [
            ("before", 0, 5000),
            ("crossfaded", 5000, 8000),
            ("after", 8000, 9000),
        ] {
            track.clips.push(Clip::Media(edit::make_media_clip(
                &format!("{prefix}-{suffix}"),
                "asset",
                start,
                end,
            )));
        }
        let style = (track_id == "v1").then_some("wipeleft");
        edit::crossfade(&mut project, track_id, 5000, 1000, style).unwrap();
    }
    project
}

fn media_at<'a>(project: &'a Project, track: &str, index: usize) -> &'a cut_core::MediaClip {
    let Clip::Media(clip) = &project.track(track).unwrap().clips[index] else {
        panic!("expected media clip")
    };
    clip
}

fn after_start(project: &Project) -> u64 {
    edl::edl_from_project(project)
        .segments
        .iter()
        .find(|segment| segment.clip_id.as_deref() == Some("v-after"))
        .unwrap()
        .timeline_in_ms
}

#[test]
fn ripple_inside_crossfaded_clip_makes_a_hard_join_and_preserves_downstream_time() {
    let mut project = project();
    assert_eq!(after_start(&project), 7000);
    edit::ripple_delete(&mut project, None, [6000, 6500], true).unwrap();
    for track in ["v1", "a1t"] {
        let left = media_at(&project, track, 1);
        let right = media_at(&project, track, 2);
        assert_eq!((left.src_in_ms, left.src_out_ms), (5000, 6000));
        assert_eq!((right.src_in_ms, right.src_out_ms), (6500, 8000));
        assert_eq!(left.xfade_in_ms, 1000, "the original lead-in remains");
        if track == "v1" {
            assert_eq!(left.xfade_kind.as_deref(), Some("wipeleft"));
        }
        assert_eq!(right.xfade_in_ms, 0, "the new seam is a hard cut");
        assert_eq!(right.xfade_kind, None);
    }
    assert_eq!(
        after_start(&project),
        6500,
        "following clip shifts by the removed 500 ms"
    );
    assert_eq!(edl::edl_from_project(&project).duration_ms, 7500);
}

#[test]
fn lift_and_head_trim_keep_their_existing_crossfade_rules() {
    let mut lifted = project();
    edit::ripple_delete(&mut lifted, None, [6000, 6500], false).unwrap();
    assert_eq!(media_at(&lifted, "v1", 3).xfade_in_ms, 0);
    assert_eq!(after_start(&lifted), 7000);

    let mut head = project();
    edit::ripple_delete(&mut head, None, [5000, 5500], true).unwrap();
    assert_eq!(media_at(&head, "v1", 1).xfade_in_ms, 1000);
    assert_eq!(
        media_at(&head, "v1", 1).xfade_kind.as_deref(),
        Some("wipeleft")
    );
    assert_eq!(after_start(&head), 6500);
}

#[test]
fn removing_the_left_neighbor_clears_the_crossfade_and_its_style() {
    for (range, ripple, index) in [
        ([0, 5000], true, 0),
        ([0, 5500], true, 0),
        ([0, 5000], false, 1),
        ([4000, 5000], false, 2),
    ] {
        let mut p = project();
        edit::ripple_delete(&mut p, None, range, ripple).unwrap();
        for track in ["v1", "a1t"] {
            let right = media_at(&p, track, index);
            assert_eq!(right.xfade_in_ms, 0, "{track} {range:?}");
            assert_eq!(right.xfade_kind, None);
        }
    }
}

#[test]
fn a_new_left_neighbor_does_not_inherit_the_removed_cut() {
    let mut p = project();
    edit::crossfade(&mut p, "v1", 8000, 300, Some("wipeleft")).unwrap();
    edit::ripple_delete(&mut p, Some("v1"), [5000, 8000], true).unwrap();
    assert_eq!(media_at(&p, "v1", 1).xfade_in_ms, 0);
    assert_eq!(media_at(&p, "v1", 1).xfade_kind, None);
    assert_eq!(after_start(&p), 5000);
    assert_eq!(media_at(&p, "a1t", 1).xfade_in_ms, 1000);
}
