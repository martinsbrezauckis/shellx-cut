use record_core::{EditPlan, WebcamKeyframe, WebcamShape};
use record_recovery::{
    RecordedCameraPresentation as Presentation, RecordedCameraShape, SettingsCut,
};

pub(super) struct CameraProjection {
    pub(super) picture: EditPlan,
    pub(super) editable: Option<EditPlan>,
}

pub(super) fn project_camera_cuts(
    mut plan: EditPlan,
    cuts: &[SettingsCut],
    initial: Presentation,
    camera_end_ms: u64,
) -> CameraProjection {
    let Some(webcam) = plan.webcam.as_mut() else {
        return CameraProjection {
            picture: plan,
            editable: None,
        };
    };
    let picture_end_ms = plan.duration_ms;
    let takes_end_ms = picture_end_ms.max(camera_end_ms);
    let mut keys = std::mem::take(&mut webcam.timeline).into_iter().peekable();
    let mut cuts = cuts.iter().peekable();
    let mut editable = Vec::new();
    let mut picture = Vec::new();
    let mut mode = initial;
    let mut camera_on = true;
    let mut scene_shows_camera = true;
    let mut full_frame_camera = false;
    let mut has_held_separate_frame = false;
    let mut has_baked_frame = false;
    let mut at_ms = 0;
    while at_ms < takes_end_ms {
        let start = editable.len();
        for key in std::iter::from_fn(|| keys.next_if(|key| key.t_ms == at_ms)) {
            scene_shows_camera = key.visible.unwrap_or(scene_shows_camera);
            let key = WebcamKeyframe {
                visible: None,
                ..key
            };
            picture.push(key);
            editable.push(key);
        }
        let mut layout = None;
        for cut in std::iter::from_fn(|| cuts.next_if(|cut| cut.recorded_ms == at_ms)) {
            mode = cut.camera_presentation.unwrap_or(mode);
            camera_on &= !cut.camera_ended;
            full_frame_camera |= cut.screen_end.is_some() && mode == Presentation::Baked;
            layout = cut.camera_layout.or(layout);
        }
        if editable.len() == start {
            let key = WebcamKeyframe {
                t_ms: at_ms,
                visible: None,
                x: None,
                y: None,
                size: None,
                shape: None,
            };
            picture.push(key);
            editable.push(key);
        }
        let has_overlay = camera_on && scene_shows_camera && !full_frame_camera;
        let baked_visible = has_overlay && mode == Presentation::Baked && at_ms < picture_end_ms;
        let separate_visible =
            has_overlay && mode == Presentation::Separate && at_ms < camera_end_ms;
        has_baked_frame |= baked_visible;
        has_held_separate_frame |= separate_visible;
        for (timeline, visible) in [
            (&mut picture, baked_visible),
            (&mut editable, separate_visible),
        ] {
            let key = timeline.last_mut().expect("camera projection boundary");
            key.visible = Some(visible);
            if let Some(layout) = layout {
                let (x, y, size, shape) = layout.normalized();
                key.x = Some(x);
                key.y = Some(y);
                key.size = Some(size);
                key.shape = Some(match shape {
                    RecordedCameraShape::Circle => WebcamShape::Circle,
                    RecordedCameraShape::RoundedRect => WebcamShape::RoundedRect { radius: 18.0 },
                });
            }
        }
        at_ms = keys
            .peek()
            .map_or(takes_end_ms, |key| key.t_ms)
            .min(cuts.peek().map_or(takes_end_ms, |cut| cut.recorded_ms));
    }
    let editable = has_held_separate_frame.then(|| {
        let mut camera = plan.clone();
        if takes_end_ms > picture_end_ms {
            // The editable camera look spans the verified sidecar, which can
            // outlast the scene journal by a frame. Its keys above already
            // incorporate the original scene choices.
            camera.duration_ms = takes_end_ms;
            camera.scene_timeline = None;
        }
        camera.webcam.as_mut().expect("camera overlay").timeline = editable;
        camera
    });
    let mut picture_plan = plan;
    if has_baked_frame {
        picture.retain(|key| key.t_ms < picture_end_ms);
        picture_plan
            .webcam
            .as_mut()
            .expect("camera overlay")
            .timeline = picture;
        picture_plan.baked_camera_cuts = true;
    } else {
        super::remove_baked_camera(&mut picture_plan);
    }
    CameraProjection {
        picture: picture_plan,
        editable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use record_core::{Anchor, WebcamOverlay};
    use record_recovery::RecordedCameraLayout;

    fn cut(generation: u64, mode: Presentation, x: f64, shape: RecordedCameraShape) -> SettingsCut {
        SettingsCut {
            generation,
            recorded_ms: generation * 1000,
            screen_source: None,
            screen_end: None,
            camera_presentation: Some(mode),
            camera_layout: RecordedCameraLayout::from_normalized(x, 0.1, 0.2, shape),
            camera_ended: false,
            microphone_enabled: None,
            system_audio_enabled: None,
        }
    }

    #[test]
    fn paused_layout_becomes_one_baked_and_one_editable_projection_with_held_edges() {
        let mut plan = EditPlan::empty(640, 360, 3000, 30.0);
        plan.webcam = Some(WebcamOverlay {
            source: "camera.mp4".into(),
            shape: WebcamShape::Circle,
            anchor: Anchor::BottomRight,
            margin: 0.05,
            size: 0.3,
            camera_clock: None,
            timeline: vec![],
        });
        let cuts = [
            cut(
                1,
                Presentation::Baked,
                0.2,
                RecordedCameraShape::RoundedRect,
            ),
            cut(2, Presentation::Separate, 0.6, RecordedCameraShape::Circle),
        ];
        let split = project_camera_cuts(plan, &cuts, Presentation::Separate, 3000);
        assert!(split.picture.baked_camera_cuts);
        let picture = split.picture.webcam.unwrap();
        let editable = split.editable.unwrap().webcam.unwrap();
        for (at, baked) in [
            (0, false),
            (999, false),
            (1000, true),
            (1999, true),
            (2000, false),
        ] {
            assert_eq!(picture.placement_at(at, 640, 360).visible, baked);
            assert_eq!(editable.placement_at(at, 640, 360).visible, !baked);
        }
        let baked = picture.placement_at(1000, 640, 360);
        assert_eq!((baked.x, baked.y, baked.size), (0.2, 0.1, 0.2));
        assert_eq!(baked.shape, WebcamShape::RoundedRect { radius: 18.0 });
        assert_eq!(
            editable.placement_at(2000, 640, 360).shape,
            WebcamShape::Circle
        );
    }

    #[test]
    fn separate_camera_tail_can_outlast_the_picture_scene_journal() {
        use record_core::{
            scene::ScenePreset, scene_projection::EditableSceneTimeline, AcceptedStartSnapshot,
            CameraClockRange, CatalogRevision, PresetRevision, SceneCatalog, SceneComposition,
            SceneId, TimerConfig,
        };

        let id = SceneId::parse("screen").unwrap();
        let screen = ScenePreset::new(
            id.clone(),
            "Screen",
            PresetRevision::new(1).unwrap(),
            SceneComposition::ScreenOnly,
            TimerConfig::Elapsed,
        )
        .unwrap();
        let catalog = SceneCatalog::new(CatalogRevision::new(1).unwrap(), vec![screen]).unwrap();
        let start = AcceptedStartSnapshot::accept(&catalog, &id).unwrap();
        let mut plan = EditPlan::empty(640, 360, 3000, 30.0);
        plan.scene_timeline =
            Some(EditableSceneTimeline::from_replay(&start, &[], 3000, "a".repeat(64)).unwrap());
        plan.webcam = Some(WebcamOverlay {
            source: "camera.mp4".into(),
            shape: WebcamShape::Circle,
            anchor: Anchor::BottomRight,
            margin: 0.05,
            size: 0.3,
            camera_clock: Some(CameraClockRange {
                first_frame_offset_ms: 100,
                end_frame_offset_ms: 3000,
            }),
            timeline: vec![],
        });
        let mut cut = cut(2, Presentation::Separate, 0.2, RecordedCameraShape::Circle);
        cut.screen_end = Some(record_recovery::ScreenEndCause::ChoseCameraOnly);

        let projection = project_camera_cuts(plan, &[cut], Presentation::Separate, 3031);
        assert!(projection.picture.validate().is_ok());
        assert_eq!(projection.picture.duration_ms, 3000);
        assert!(projection.picture.scene_timeline.is_some());
        let camera = projection.editable.unwrap();
        assert_eq!(camera.duration_ms, 3031);
        assert!(super::super::recorded_look(&camera, 100, true).is_ok());
        assert!(camera.webcam.unwrap().placement_at(3000, 640, 360).visible);
    }
}
