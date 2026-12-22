use super::*;

fn background_event(t_ms: u64, logical_ts: Option<u64>, background: &str) -> StudioEvent {
    StudioEvent {
        logical_ts,
        t_ms,
        source: "background".into(),
        kind: "style".into(),
        visible: None,
        x: None,
        y: None,
        size: None,
        shape: None,
        radius: None,
        label: None,
        background: Some(background.into()),
    }
}

#[test]
fn studio_background_changes_follow_media_time_not_last_log_entry() {
    let mut plan = record_core::EditPlan::empty(320, 180, 1_000, 30.0);
    let original_background = plan.background.clone();
    let original_frame = plan.frame.clone();
    let log = StudioEventLog {
        version: STUDIO_EVENTS_VERSION,
        events: vec![
            background_event(600, Some(4), "gradient"),
            background_event(300, Some(3), "none"),
            background_event(150, Some(1), "solid"),
            background_event(1_001, Some(5), "blur_screen"),
        ],
    };
    assert_eq!(
        apply_studio_events_to_plan(&mut plan, None, None, &log).unwrap(),
        0
    );
    assert_eq!(plan.background, original_background);
    assert_eq!(plan.frame, original_frame);
    assert_eq!(plan.background_timeline.len(), 3);
    assert_eq!(plan.background_timeline[0].t_ms, 150);
    assert_eq!(
        plan.background_timeline[0].style,
        record_core::StudioBackground::Solid
    );
    assert_eq!(plan.background_timeline[1].t_ms, 300);
    assert_eq!(
        plan.background_timeline[1].style,
        record_core::StudioBackground::None
    );
    assert_eq!(plan.background_timeline[2].t_ms, 600);
    assert_eq!(
        plan.background_timeline[2].style,
        record_core::StudioBackground::Gradient
    );
    plan.validate().unwrap();
}

#[test]
fn studio_camera_only_projection_preserves_existing_background_keys() {
    let mut plan = record_core::EditPlan::empty(320, 180, 1_000, 30.0);
    let log = StudioEventLog {
        version: STUDIO_EVENTS_VERSION,
        events: vec![
            background_event(200, None, "none"),
            background_event(600, None, "solid"),
        ],
    };
    apply_studio_events_to_plan(&mut plan, None, None, &log).unwrap();
    let keys = plan.background_timeline.clone();
    assert_eq!(keys.len(), 2);

    // Camera Look supplies an empty journal when it adds an omitted webcam.
    for journal in [
        StudioEventLog::default(),
        StudioEventLog {
            version: STUDIO_EVENTS_VERSION,
            events: vec![background_event(1_001, None, "gradient")],
        },
    ] {
        apply_studio_events_to_plan(&mut plan, Some("camera.mp4".into()), None, &journal).unwrap();
        assert!(plan.webcam.is_some());
        assert_eq!(plan.background_timeline, keys);
    }
}

#[test]
fn studio_none_then_framed_style_keeps_baseline_frame() {
    let mut plan = record_core::EditPlan::empty(320, 180, 1_000, 30.0);
    let original_frame = plan.frame.clone();
    let original_background = plan.background.clone();
    let log = StudioEventLog {
        version: STUDIO_EVENTS_VERSION,
        events: vec![
            background_event(0, Some(1), "none"),
            background_event(500, Some(2), "solid"),
        ],
    };
    apply_studio_events_to_plan(&mut plan, None, None, &log).unwrap();
    assert_eq!(plan.background, original_background);
    assert_eq!(plan.frame, original_frame);
    assert_eq!(plan.background_timeline.len(), 2);
    assert_eq!(
        plan.background_timeline[0].style,
        record_core::StudioBackground::None
    );
    assert_eq!(
        plan.background_timeline[1].style,
        record_core::StudioBackground::Solid
    );
    plan.validate().unwrap();
}

#[test]
fn studio_background_same_time_uses_logical_then_ordinal_order() {
    let mut plan = record_core::EditPlan::empty(320, 180, 1_000, 30.0);
    let log = StudioEventLog {
        version: STUDIO_EVENTS_VERSION,
        events: vec![
            background_event(250, Some(9), "none"),
            background_event(250, Some(3), "solid"),
            background_event(250, Some(9), "blur_screen"),
            background_event(700, Some(10), "gradient"),
        ],
    };
    apply_studio_events_to_plan(&mut plan, None, None, &log).unwrap();
    assert_eq!(plan.background_timeline.len(), 2);
    assert_eq!(plan.background_timeline[0].t_ms, 250);
    assert_eq!(
        plan.background_timeline[0].style,
        record_core::StudioBackground::BlurScreen
    );
    assert_eq!(plan.background_timeline[1].t_ms, 700);
    plan.validate().unwrap();
}

#[test]
fn studio_background_rejects_bad_style_without_changing_camera_count() {
    let mut plan = record_core::EditPlan::empty(320, 180, 1_000, 30.0);
    let mut bad = background_event(100, None, "unsupported");
    let log = StudioEventLog {
        version: STUDIO_EVENTS_VERSION,
        events: vec![bad.clone()],
    };
    assert!(apply_studio_events_to_plan(&mut plan, None, None, &log).is_err());
    bad.background = Some("solid".into());
    bad.x = Some(0.5);
    let log = StudioEventLog {
        version: STUDIO_EVENTS_VERSION,
        events: vec![bad],
    };
    assert!(apply_studio_events_to_plan(&mut plan, None, None, &log).is_err());

    let camera = StudioEvent {
        logical_ts: Some(3),
        t_ms: 200,
        source: "camera".into(),
        kind: "visibility".into(),
        visible: Some(false),
        x: None,
        y: None,
        size: None,
        shape: None,
        radius: None,
        label: None,
        background: None,
    };
    let log = StudioEventLog {
        version: STUDIO_EVENTS_VERSION,
        events: vec![background_event(100, Some(2), "solid"), camera],
    };
    assert_eq!(
        apply_studio_events_to_plan(&mut plan, Some("camera.mp4".into()), None, &log).unwrap(),
        1
    );
    assert_eq!(plan.background_timeline.len(), 1);
    assert_eq!(
        plan.webcam
            .as_ref()
            .unwrap()
            .timeline
            .last()
            .unwrap()
            .visible,
        Some(false)
    );
}

#[test]
fn studio_autoedit_accepts_camera_tail_past_screen_stop() {
    let mut plan = record_core::EditPlan::empty(320, 180, 1_000, 30.0);
    let measured_clock = record_core::CameraClockRange {
        first_frame_offset_ms: 200,
        end_frame_offset_ms: 1_033,
    };
    apply_studio_events_to_plan(
        &mut plan,
        Some("camera/camera.mp4".into()),
        Some(measured_clock),
        &StudioEventLog::default(),
    )
    .unwrap();
    assert_eq!(
        plan.webcam.as_ref().unwrap().camera_clock,
        Some(measured_clock.clipped_to_plan(plan.duration_ms)),
    );
    plan.validate().unwrap();
}

#[test]
fn studio_none_removes_the_backdrop_and_decorative_frame() {
    let mut plan = record_core::EditPlan::empty(320, 180, 1_000, 30.0);
    let log = StudioEventLog {
        version: STUDIO_EVENTS_VERSION,
        events: vec![StudioEvent {
            logical_ts: Some(1),
            t_ms: 0,
            source: "background".into(),
            kind: "style".into(),
            visible: None,
            x: None,
            y: None,
            size: None,
            shape: None,
            radius: None,
            label: None,
            background: Some("none".into()),
        }],
    };
    apply_studio_events_to_plan(&mut plan, None, None, &log).unwrap();
    assert!(matches!(
        plan.background,
        record_core::Background::Transparent
    ));
    assert!(!plan.frame.enabled);
    assert_eq!(plan.frame.padding, 0.0);
    assert_eq!(plan.frame.corner_radius, 0.0);
    assert!(plan.frame.shadow.is_none());
    assert!(matches!(
        studio_background_to_record_background("solid").unwrap(),
        record_core::Background::Solid { .. }
    ));
}

#[test]
fn studio_layout_survives_scene_switch_until_explicit_camera_reset() {
    let mut plan = record_core::EditPlan::empty(320, 180, 2_000, 30.0);
    // This is the plan just produced by Recording Scenes: its initial
    // composition is followed by a live scene activation at 1s.
    plan.webcam = Some(record_core::WebcamOverlay {
        source: "scene-camera.mp4".into(),
        shape: record_core::WebcamShape::Circle,
        anchor: record_core::Anchor::TopRight,
        margin: 0.04,
        size: 0.25,
        camera_clock: None,
        timeline: vec![
            record_core::WebcamKeyframe {
                t_ms: 0,
                visible: Some(true),
                x: Some(0.70),
                y: Some(0.04),
                size: Some(0.25),
                shape: Some(record_core::WebcamShape::Circle),
            },
            record_core::WebcamKeyframe {
                t_ms: 1_000,
                visible: Some(true),
                x: Some(0.04),
                y: Some(0.04),
                size: Some(0.20),
                shape: Some(record_core::WebcamShape::RoundedRect { radius: 18.0 }),
            },
            record_core::WebcamKeyframe {
                t_ms: 1_800,
                visible: Some(true),
                x: Some(0.70),
                y: Some(0.70),
                size: Some(0.25),
                shape: Some(record_core::WebcamShape::Circle),
            },
        ],
    });
    let log = StudioEventLog {
        version: STUDIO_EVENTS_VERSION,
        events: vec![
            // The initial Studio configuration is accepted after the
            // capture-start scene snapshot, so it wins at t=0.
            StudioEvent {
                logical_ts: Some(1),
                t_ms: 0,
                source: "camera".into(),
                kind: "transform".into(),
                visible: None,
                x: Some(0.04),
                y: Some(0.46),
                size: Some(0.50),
                shape: Some("circle".into()),
                radius: None,
                label: None,
                background: None,
            },
            // A later direct Studio choice replaces the carried layout.
            StudioEvent {
                logical_ts: Some(2),
                t_ms: 1_200,
                source: "camera".into(),
                kind: "transform".into(),
                visible: None,
                x: Some(0.80),
                y: Some(0.20),
                size: Some(0.28),
                shape: Some("circle".into()),
                radius: None,
                label: None,
                background: None,
            },
            // A manual live edit after the later scene activation wins
            // from its own timestamp without deleting the scene history.
            StudioEvent {
                logical_ts: Some(3),
                t_ms: 1_500,
                source: "camera".into(),
                kind: "transform".into(),
                visible: None,
                x: Some(0.60),
                y: Some(0.50),
                size: Some(0.35),
                shape: Some("rounded_rect".into()),
                radius: Some(12.0),
                label: None,
                background: None,
            },
            StudioEvent {
                logical_ts: Some(4),
                t_ms: 1_600,
                source: "camera".into(),
                kind: "reset".into(),
                visible: None,
                x: None,
                y: None,
                size: None,
                shape: None,
                radius: None,
                label: None,
                background: None,
            },
        ],
    };

    assert_eq!(
        apply_studio_events_to_plan(&mut plan, None, None, &log).unwrap(),
        4
    );
    let timeline = &plan.webcam.as_ref().unwrap().timeline;
    assert_eq!(timeline.len(), 7);
    assert_eq!(timeline[0].t_ms, 0);
    assert_eq!(timeline[0].x, Some(0.70));
    assert_eq!(timeline[1].t_ms, 0);
    assert_eq!(timeline[1].x, Some(0.04));
    assert_eq!(timeline[2].t_ms, 1_000);
    assert_eq!(timeline[2].x, Some(0.04));
    assert_eq!(timeline[2].y, Some(0.46));
    assert_eq!(timeline[2].size, Some(0.50));
    assert_eq!(timeline[2].shape, Some(record_core::WebcamShape::Circle));
    assert_eq!(timeline[3].t_ms, 1_200);
    assert_eq!(timeline[3].x, Some(0.80));
    assert_eq!(timeline[4].t_ms, 1_500);
    assert_eq!(timeline[4].x, Some(0.60));
    assert_eq!(timeline[5].t_ms, 1_600);
    assert_eq!(timeline[5].x, Some(0.04));
    assert_eq!(timeline[5].size, Some(0.20));
    assert_eq!(
        timeline[5].shape,
        Some(record_core::WebcamShape::RoundedRect { radius: 18.0 })
    );
    assert_eq!(timeline[6].t_ms, 1_800);
    assert_eq!(timeline[6].x, Some(0.70));
    assert_eq!(
        plan.webcam
            .as_ref()
            .unwrap()
            .placement_at(1_250, 320, 180)
            .x,
        0.80
    );
    let retained = plan.webcam.as_ref().unwrap().placement_at(1_100, 320, 180);
    assert_eq!((retained.x, retained.y, retained.size), (0.04, 0.46, 0.50));
    assert_eq!(retained.shape, record_core::WebcamShape::Circle);
    assert_eq!(
        plan.webcam
            .as_ref()
            .unwrap()
            .placement_at(1_550, 320, 180)
            .x,
        0.60
    );
    assert_eq!(
        plan.webcam
            .as_ref()
            .unwrap()
            .placement_at(1_650, 320, 180)
            .x,
        0.04
    );
    assert!(plan.validate().is_ok());
}

#[test]
fn camera_layout_reset_rejects_payload_fields() {
    let mut event = StudioEvent {
        logical_ts: None,
        t_ms: 50,
        source: "camera".into(),
        kind: "reset".into(),
        visible: None,
        x: None,
        y: None,
        size: None,
        shape: None,
        radius: None,
        label: None,
        background: None,
    };
    assert!(validate_studio_event(&event).is_ok());
    event.x = Some(0.2);
    let error = validate_studio_event(&event).unwrap_err();
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("Remove the extra fields from the camera reset.")
    );
    event.x = None;
    event.visible = Some(false);
    assert!(validate_studio_event(&event).is_err());
}

#[test]
fn camera_layout_reset_without_scenes_restores_static_camera_layout() {
    let mut plan = record_core::EditPlan::empty(320, 180, 1_000, 30.0);
    let log = StudioEventLog {
        version: STUDIO_EVENTS_VERSION,
        events: vec![
            StudioEvent {
                logical_ts: Some(1),
                t_ms: 100,
                source: "camera".into(),
                kind: "transform".into(),
                visible: None,
                x: Some(0.04),
                y: Some(0.04),
                size: Some(0.35),
                shape: Some("rounded_rect".into()),
                radius: None,
                label: None,
                background: None,
            },
            StudioEvent {
                logical_ts: Some(2),
                t_ms: 200,
                source: "camera".into(),
                kind: "reset".into(),
                visible: None,
                x: None,
                y: None,
                size: None,
                shape: None,
                radius: None,
                label: None,
                background: None,
            },
        ],
    };
    apply_studio_events_to_plan(&mut plan, Some("camera.mp4".into()), None, &log).unwrap();
    let webcam = plan.webcam.as_ref().unwrap();
    let selected = webcam.placement_at(150, 320, 180);
    assert_eq!((selected.x, selected.y, selected.size), (0.04, 0.04, 0.35));
    assert!(matches!(
        selected.shape,
        record_core::WebcamShape::RoundedRect { .. }
    ));
    let reset = webcam.placement_at(250, 320, 180);
    assert!(reset.x > 0.8 && reset.y > 0.7);
    assert_eq!(reset.size, 0.22);
    assert_eq!(reset.shape, record_core::WebcamShape::Circle);
}
