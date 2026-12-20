use super::*;

#[test]
fn free_title_backing_tracks_text_alignment_and_clamps_near_edges() {
    let text = "Summer sky";
    for (align, cx) in [
        (TextAlign::Left, 0.2),
        (TextAlign::Center, 0.5),
        (TextAlign::Right, 0.8),
        (TextAlign::Left, 0.98),
        (TextAlign::Right, 0.02),
    ] {
        let spec = free_title(
            text, 1280, 720, 30, 3000, "#FFFFFF", 84.0, cx, 0.85, align, true,
        );
        validate(&spec).expect("free title validates at the edge");
        let backing = &spec.layers[0];
        let title = &spec.layers[1];
        let anchor = match align {
            TextAlign::Left => title.x,
            TextAlign::Center => title.x + title.w / 2.0,
            TextAlign::Right => title.x + title.w,
        };
        assert!(
            (anchor - cx).abs() < 1e-9,
            "text anchor moved for {align:?}"
        );
        let LayerContent::Text { font_px, .. } = &title.content else {
            panic!("expected text layer")
        };
        let text_width = measure_text_width(text, "DejaVu Sans", *font_px, 700) / 1280.0;
        let text_start = match align {
            TextAlign::Left => cx,
            TextAlign::Center => cx - text_width / 2.0,
            TextAlign::Right => cx - text_width,
        };
        let visible_start = text_start.max(0.0);
        let visible_end = (text_start + text_width).min(1.0);
        assert!(
            backing.x <= visible_start + 1e-9,
            "unbacked left text for {align:?} at {cx}"
        );
        assert!(
            backing.x + backing.w >= visible_end - 1e-9,
            "unbacked right text for {align:?} at {cx}"
        );
        assert!(backing.x >= 0.0 && backing.x + backing.w <= 1.0 + 1e-9);
        if align == TextAlign::Center {
            assert!((backing.x - (cx - backing.w / 2.0)).abs() < 1e-9);
        }
    }
}

fn rect_layer() -> TitleLayer {
    TitleLayer {
        content: LayerContent::Rect {
            color: "#FFFFFF".to_string(),
            opacity: 0.5,
            radius_px: 0.0,
        },
        x: 0.1,
        y: 0.1,
        w: 0.2,
        h: 0.2,
        keyframes: vec![Keyframe {
            t: 0.0,
            opacity: 0.0,
            tx: 0.0,
            ty: 0.0,
            scale: 1.0,
        }],
        easing: Easing::Linear,
    }
}

fn text_spec(text: String, font_px: f64) -> TitleSpec {
    TitleSpec {
        width: 320,
        height: 180,
        fps: 30,
        duration_ms: 1000,
        layers: vec![TitleLayer {
            content: LayerContent::Text {
                text,
                font_family: "DejaVu Sans".to_string(),
                font_px,
                color: "#FFFFFF".to_string(),
                align: TextAlign::Center,
                weight: 700,
            },
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
            keyframes: vec![Keyframe {
                t: 0.0,
                opacity: 1.0,
                tx: 0.0,
                ty: 0.0,
                scale: 1.0,
            }],
            easing: Easing::Linear,
        }],
    }
}

fn sequential_text_spec(count: usize, chars_per_layer: usize, extra_chars: usize) -> TitleSpec {
    let mut layers = Vec::with_capacity(count + usize::from(extra_chars > 0));
    let total = count + usize::from(extra_chars > 0);
    for i in 0..total {
        let len = if i < count {
            chars_per_layer
        } else {
            extra_chars
        };
        let a = (i as f64) / (total as f64);
        let b = ((i + 1) as f64) / (total as f64);
        let mid = (a + b) * 0.5;
        layers.push(TitleLayer {
            content: LayerContent::Text {
                text: "a".repeat(len),
                font_family: "DejaVu Sans".to_string(),
                font_px: 24.0,
                color: "#FFFFFF".to_string(),
                align: TextAlign::Center,
                weight: 400,
            },
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 0.2,
            keyframes: vec![
                Keyframe {
                    t: 0.0,
                    opacity: 0.0,
                    tx: 0.0,
                    ty: 0.0,
                    scale: 1.0,
                },
                Keyframe {
                    t: a,
                    opacity: 0.0,
                    tx: 0.0,
                    ty: 0.0,
                    scale: 1.0,
                },
                Keyframe {
                    t: mid,
                    opacity: 1.0,
                    tx: 0.0,
                    ty: 0.0,
                    scale: 1.0,
                },
                Keyframe {
                    t: b,
                    opacity: 0.0,
                    tx: 0.0,
                    ty: 0.0,
                    scale: 1.0,
                },
                Keyframe {
                    t: 1.0,
                    opacity: 0.0,
                    tx: 0.0,
                    ty: 0.0,
                    scale: 1.0,
                },
            ],
            easing: Easing::Linear,
        });
    }
    TitleSpec {
        width: 320,
        height: 180,
        fps: 30,
        duration_ms: 1000,
        layers,
    }
}

fn overlapping_visible_spec(count: usize) -> TitleSpec {
    let layers = (0..count).map(|_| rect_layer_visible()).collect();
    TitleSpec {
        width: 64,
        height: 64,
        fps: 30,
        duration_ms: 1000,
        layers,
    }
}

fn rect_layer_visible() -> TitleLayer {
    let mut layer = rect_layer();
    layer.keyframes[0].opacity = 1.0;
    layer
}

#[test]
fn title_limits_accept_boundary_and_reject_oversized_text_font_and_layers() {
    // At exact boundary: 16,000 chars, 512 px, 10,000 culled layers,
    // 128 visible layers per frame, and 200,000 total chars succeed.
    assert!(
        render_frame(&text_spec("a".repeat(16_000), 512.0), 0).is_ok(),
        "16,000-character text at 512 px must render"
    );
    let at_layer_limit = TitleSpec {
        width: 64,
        height: 64,
        fps: 30,
        duration_ms: 1000,
        layers: vec![rect_layer(); 10_000],
    };
    assert!(
        render_frame(&at_layer_limit, 0).is_ok(),
        "10,000 culled layers must render"
    );
    assert!(
        render_frame(&overlapping_visible_spec(128), 0).is_ok(),
        "128 visible layers on a single frame must render"
    );
    assert!(
        render_frame(&sequential_text_spec(200, 1_000, 0), 0).is_ok(),
        "200,000 total characters across sequential layers must render"
    );

    // Over limits: 16,001 chars, 513 px, 10,001 layers, 129 visible layers,
    // and 200,001 total chars must fail validation.
    let err_text = render_frame(&text_spec("a".repeat(16_001), 48.0), 0)
        .expect_err("text over 16,000 characters must refuse");
    assert!(
        err_text.to_string().contains("16,000"),
        "expected 16,000-character refusal, got: {err_text}"
    );

    let err_font = render_frame(&text_spec("Hello".into(), 513.0), 0)
        .expect_err("font_px over 512 must refuse");
    assert!(
        err_font.to_string().contains("512"),
        "expected 512 px refusal, got: {err_font}"
    );

    let over_layers = TitleSpec {
        width: 64,
        height: 64,
        fps: 30,
        duration_ms: 1000,
        layers: vec![rect_layer(); 10_001],
    };
    let err_layers =
        render_frame(&over_layers, 0).expect_err("layer count over 10,000 must refuse");
    assert!(
        err_layers.to_string().contains("10,000"),
        "expected 10,000-layer refusal, got: {err_layers}"
    );

    let err_visible = render_frame(&overlapping_visible_spec(129), 0)
        .expect_err("more than 128 visible layers on a frame must refuse");
    assert!(
        err_visible.to_string().contains("128"),
        "expected 128-visible-layer refusal, got: {err_visible}"
    );

    let err_total = render_frame(&sequential_text_spec(200, 1_000, 1), 0)
        .expect_err("total text over 200,000 characters must refuse");
    assert!(
        err_total.to_string().contains("200,000"),
        "expected 200,000-character total refusal, got: {err_total}"
    );
}

#[test]
fn prepared_title_matches_single_frame_render_and_admits_legacy_remake() {
    let spec = sequential_text_spec(200, 1_000, 0);
    let prepared = PreparedTitle::new(&spec).expect("200k-char sequential spec prepares once");
    assert_eq!(
        prepared.render_frame(100).unwrap(),
        render_frame(&spec, 100).unwrap(),
        "PreparedTitle frame output must match render_frame"
    );

    let legacy_over = text_spec("L".repeat(16_001), 600.0);
    assert!(validate_spec_for_cut(&legacy_over).is_err());
    assert!(validate_spec_for_cut_with_limits(&legacy_over, &TitleLimits::LEGACY_REMAKE).is_ok());
    let prepared_legacy = PreparedTitle::new_with_limits(&legacy_over, &TitleLimits::LEGACY_REMAKE)
        .expect("legacy remake bounds admit saved over-limit title");
    assert!(prepared_legacy.render_frame(0).is_ok());

    let short_cues: Vec<(f64, f64, String)> = (0..200)
        .map(|i| {
            let s = (i as f64 * 50.0) / 10_000.0;
            let e = (i as f64 * 50.0 + 40.0) / 10_000.0;
            (s, e, "k".repeat(1_000))
        })
        .collect();
    let short_spec = kinetic(&short_cues, 320, 180, 10, 10_000, "#FFFFFF", 24.0, 0.78);
    assert!(
        validate(&short_spec).is_ok(),
        "200 non-overlapping short kinetic cues at 200k total chars must validate"
    );
}

fn frames_spec(
    width: u32,
    height: u32,
    fps: u32,
    duration_ms: u64,
    text_chars: usize,
) -> TitleSpec {
    let mut spec = text_spec("w".repeat(text_chars), 24.0);
    spec.width = width;
    spec.height = height;
    spec.fps = fps;
    spec.duration_ms = duration_ms;
    spec
}

/// The 100,000-frame cap (`MAX_OVERLAY_FRAMES` in render.rs) and
/// the shaping budget refuse before any frame is drawn or temporary file is opened,
/// while the raw-frame byte budget is removed.
#[test]
fn title_encode_enforces_frame_count_and_shaping_budget_without_raw_byte_cap() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("title.mov");

    // Over MAX_OVERLAY_FRAMES (120 fps x 900 s = 108,000 frames > 100,000):
    // still refused before any frame is written.
    let too_many_frames = frames_spec(320, 180, 120, 900_000, 10);
    let t0 = std::time::Instant::now();
    let err = crate::render::encode_title_overlay(&too_many_frames, &out)
        .expect_err(">100,000 frames must refuse");
    assert_eq!(err.code, cut_core::error_codes::INVALID_ARGS, "{err:?}");
    assert!(err.message.contains("too many frames"), "{err:?}");
    assert!(err
        .suggested_action
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty()));
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        t0.elapsed()
    );
    assert!(
        !out.exists(),
        "no output may be written for a refused title"
    );

    // Exactly at and over the shaping budget (pure arithmetic on the shared check).
    assert!(limits::validate_draw_budget(MAX_TITLE_SHAPING_WORK).is_ok());
    assert!(limits::validate_draw_budget(MAX_TITLE_SHAPING_WORK + 1).is_err());

    // 16,000 characters x 36,000 frames = 576 M scalar-frames exceeds the shaping budget.
    let long = frames_spec(320, 180, 60, 600_000, 16_000);
    let err = crate::render::encode_title_overlay(&long, &out).expect_err("shaping must refuse");
    assert_eq!(err.code, cut_core::error_codes::INVALID_ARGS, "{err:?}");
    assert!(err.message.contains("too much text"), "{err:?}");
    assert!(!out.exists());

    // The legacy remake bounds refuse excessive shaping work with the same fixed message.
    let err =
        crate::render::encode_title_overlay_with_limits(&long, &out, &TitleLimits::LEGACY_REMAKE)
            .expect_err("legacy remake must refuse shaping overflow too");
    assert!(err.message.contains("too much text"), "{err:?}");
    assert!(!out.exists());

    // An ordinary 1080p, 10 s title still prepares under both bounds.
    let ordinary = frames_spec(1920, 1080, 30, 10_000, 40);
    assert!(PreparedTitle::new(&ordinary).is_ok());
    assert!(PreparedTitle::new_with_limits(&ordinary, &TitleLimits::LEGACY_REMAKE).is_ok());
}

/// Raw-frame byte budget is removed while shaping and layer
/// limits still admit realistic long titles and kinetic captions.
#[test]
fn round4_long_titles_and_kinetic_captions_prepare_without_raw_byte_refusal() {
    // 8192x4320, 120 fps, 600 s = 72,000 frames (< 100,000 MAX_OVERLAY_FRAMES):
    // prepares without a raw-frame byte refusal (do not encode it).
    let huge = frames_spec(8192, 4320, 120, 600_000, 10);
    assert_eq!(frame_count(&huge), 72_000);
    assert!(
        PreparedTitle::new(&huge).is_ok(),
        "8K/120fps/600s (72k frames) must prepare without raw-byte refusal"
    );
    assert!(
        PreparedTitle::new_with_limits(&huge, &TitleLimits::LEGACY_REMAKE).is_ok(),
        "8K/120fps/600s legacy remake must prepare without raw-byte refusal"
    );

    // Ordinary 1080p/30 title of 6 minutes (10,800 frames) prepares and first frames render.
    let six_min = frames_spec(1920, 1080, 30, 360_000, 48);
    assert_eq!(frame_count(&six_min), 10_800);
    let prepared_six = PreparedTitle::new(&six_min).expect("6-min 1080p/30 title must prepare");
    for idx in 0..3 {
        let rgba = prepared_six
            .render_frame(idx)
            .expect("first frames of 6-min title must render");
        assert_eq!(rgba.len(), 1920 * 1080 * 4);
    }

    // 20-minute 1080p/30 per-word kinetic caption (~3,000 words) prepares and renders frame 0.
    let word_cues: Vec<(f64, f64, String)> = (0..3_000)
        .map(|i| {
            (
                (i as f64) / 3_000.0,
                (i as f64 + 0.8) / 3_000.0,
                format!("word{i}"),
            )
        })
        .collect();
    let word_spec = kinetic(&word_cues, 1920, 1080, 30, 1_200_000, "#FFFFFF", 81.0, 0.78);
    let prepared_words =
        PreparedTitle::new(&word_spec).expect("20-min 3,000-word kinetic caption must prepare");
    assert!(prepared_words.shaping_work() <= MAX_TITLE_SHAPING_WORK);
    assert_eq!(
        prepared_words.render_frame(0).unwrap().len(),
        1920 * 1080 * 4
    );

    // 20-minute 1080p/30 line-mode kinetic caption (~400 lines) prepares and renders frame 0.
    let line_cues: Vec<(f64, f64, String)> = (0..400)
        .map(|i| {
            (
                (i as f64) / 400.0,
                (i as f64 + 0.9) / 400.0,
                format!("Caption line {i:03} with realistic spoken sentence text!"),
            )
        })
        .collect();
    let line_spec = kinetic(&line_cues, 1920, 1080, 30, 1_200_000, "#FFFFFF", 54.0, 0.78);
    let prepared_lines =
        PreparedTitle::new(&line_spec).expect("20-min 400-line kinetic caption must prepare");
    assert!(prepared_lines.shaping_work() <= MAX_TITLE_SHAPING_WORK);
    assert_eq!(
        prepared_lines.render_frame(0).unwrap().len(),
        1920 * 1080 * 4
    );

    // 55-minute title right at the 100,000-frame limit with ordinary text prepares and renders frame 0.
    let max_frames_title = frames_spec(1920, 1080, 30, 3_333_333, 80);
    assert_eq!(frame_count(&max_frames_title), 100_000);
    let prepared_max = PreparedTitle::new(&max_frames_title)
        .expect("55-min 100,000-frame ordinary title must prepare");
    assert!(prepared_max.shaping_work() <= MAX_TITLE_SHAPING_WORK);
    eprintln!(
        "round4 shaping_work: words={} lines={} max_frames={}",
        prepared_words.shaping_work(),
        prepared_lines.shaping_work(),
        prepared_max.shaping_work()
    );
    assert_eq!(prepared_max.render_frame(0).unwrap().len(), 1920 * 1080 * 4);
}
