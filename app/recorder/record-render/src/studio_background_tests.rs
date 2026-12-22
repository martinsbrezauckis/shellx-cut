use crate::{compose_frame, Compositor};
use record_core::{Background, EditPlan, Rgba};
use tiny_skia::{Color, Pixmap};

fn source() -> Pixmap {
    let mut image = Pixmap::new(160, 90).unwrap();
    image.fill(Color::from_rgba8(167, 75, 35, 255));
    image
}

fn with_changes(plan: &EditPlan) -> EditPlan {
    let mut json = serde_json::to_value(plan).unwrap();
    json["background_timeline"] = serde_json::json!([
        {"t_ms": 0, "style": "gradient"},
        {"t_ms": 17965, "style": "solid"},
        {"t_ms": 19000, "style": "none"},
        {"t_ms": 22000, "style": "blur_screen"},
        {"t_ms": 25000, "style": "gradient"}
    ]);
    serde_json::from_value(json).unwrap()
}

#[test]
fn studio_background_replays_on_the_recorded_frame_and_survives_seeking() {
    let plan = EditPlan::empty(160, 90, 28467, 30.);
    let timed = with_changes(&plan);
    let src = source();
    let compositor = Compositor::with_bg(&timed, Some(&src)).unwrap();
    let gradient = compose_frame(&src, &plan, 0).unwrap();
    let mut solid = plan.clone();
    solid.background = Background::Solid {
        color: Rgba::rgb(18, 20, 28),
    };
    let dark = compose_frame(&src, &solid, 0).unwrap();
    let mut blur = plan.clone();
    blur.background = Background::BlurScreen { sigma: 8. };
    let blurred = Compositor::with_bg(&blur, Some(&src))
        .unwrap()
        .frame(&src, 0);
    let mut none = plan.clone();
    none.frame.enabled = false;
    none.background = Background::Transparent;
    let bare = compose_frame(&src, &none, 0).unwrap();
    assert!(dark != gradient && blurred != gradient && bare != dark);
    for (time, expected) in [
        (10000, &gradient),
        (17964, &gradient),
        (17965, &dark),
        (19000, &bare),
        (22000, &blurred),
        (25000, &gradient),
        (18000, &dark),
        (0, &gradient),
    ] {
        assert!(
            compositor.frame(&src, time) == *expected,
            "incorrect studio frame at {time} ms"
        );
    }
}
