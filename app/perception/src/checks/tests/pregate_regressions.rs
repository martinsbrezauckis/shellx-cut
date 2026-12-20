use super::*;
use crate::types::SceneCut;

#[test]
fn pregate_counts_only_scene_cuts_inside_the_used_source() {
    let mut p = Project::new("t", ProjectSettings::default());
    push_media(&mut p, "v1", "c1", 10_000, 40_000);
    let edl = edl_from_project(&p);
    let mut report = empty_report();
    report.scenes = [
        0, 10_000, 12_000, 17_000, 22_000, 27_000, 32_000, 37_000, 40_000,
    ]
    .into_iter()
    .map(|at_ms| SceneCut { at_ms, score: None })
    .collect();
    let mut reports = no_reports();
    reports.insert("a1".into(), report);
    let measured = pregate(&edl, 30.0, &reports, PregateOpts::default());
    assert!(risk(&measured, "slideshow_risk").is_none());

    reports.get_mut("a1").unwrap().scenes = vec![SceneCut {
        at_ms: 10_000,
        score: None,
    }];
    let boundary_only = pregate(&edl, 30.0, &reports, PregateOpts::default());
    assert!(risk(&boundary_only, "slideshow_risk").is_some());
    assert!(risk(
        &pregate(&edl, 30.0, &no_reports(), PregateOpts::default()),
        "slideshow_risk"
    )
    .is_some());
}

#[test]
fn pregate_counts_overlapping_black_and_frozen_source_once_after_trim_and_speed() {
    let mut p = Project::new("t", ProjectSettings::default());
    push_media(&mut p, "v1", "c1", 1_000, 1_600);
    if let Clip::Media(clip) = &mut p.track_mut("v1").unwrap().clips[0] {
        clip.speed = 2.0;
    }
    let edl = edl_from_project(&p);
    let mut report = empty_report();
    report.black_spans = vec![VideoSpan {
        start_ms: 900,
        end_ms: 1_500,
    }];
    report.frozen_spans = vec![VideoSpan {
        start_ms: 1_200,
        end_ms: 1_700,
    }];
    let mut reports = no_reports();
    reports.insert("a1".into(), report);
    // The clipped union is [1000,1600), below the customized 650 ms floor.
    let opts = PregateOpts {
        black_frozen_min_ms: 650,
        ..PregateOpts::default()
    };
    assert!(risk(&pregate(&edl, 30.0, &reports, opts), "black_or_frozen").is_none());
    let opts = PregateOpts {
        black_frozen_min_ms: 500,
        ..opts
    };
    let measured = pregate(&edl, 30.0, &reports, opts);
    let defect = risk(&measured, "black_or_frozen").unwrap();
    assert!(defect.detail.contains("~300ms"), "{}", defect.detail);
    assert!(
        defect.detail.contains("600ms distinct"),
        "{}",
        defect.detail
    );
}

#[test]
fn affected_source_union_handles_disjoint_and_adjacent_spans() {
    let spans = [
        VideoSpan {
            start_ms: 0,
            end_ms: 100,
        },
        VideoSpan {
            start_ms: 100,
            end_ms: 200,
        },
        VideoSpan {
            start_ms: 150,
            end_ms: 250,
        },
        VideoSpan {
            start_ms: 400,
            end_ms: 500,
        },
    ];
    assert_eq!(covered_source_ms(&spans, 50, 450), 250);
    assert_eq!(covered_source_ms(&spans, 250, 400), 0);
}

#[test]
fn pregate_distinguishes_a_preedited_music_video_from_one_static_take() {
    // Match the field report's single 224.25 s timeline clip with 52 scenes.
    let mut project = Project::new("music", ProjectSettings::default());
    push_media(&mut project, "v1", "c1", 0, 224_250);
    let edl = edl_from_project(&project);
    let check = |times: Vec<u64>| {
        let mut report = empty_report();
        report.scenes = times
            .into_iter()
            .map(|at_ms| SceneCut { at_ms, score: None })
            .collect();
        let reports = BTreeMap::from([("a1".into(), report)]);
        pregate_with_project(&project, &edl, 30.0, &reports, PregateOpts::default())
    };
    let edited = check((0..52).map(|i| i * 4_300).collect());
    assert!(risk(&edited, "slideshow_risk").is_none());
    let duplicate = check(vec![4_300; 52]);
    let warning = risk(&duplicate, "slideshow_risk").expect("one distinct cut is a long hold");
    assert!(warning
        .detail
        .contains("1 detected source cut(s) over 224250ms"));
    assert!(risk(&check(vec![]), "slideshow_risk").is_some());
}
