use super::*;

/// Keep the test process's real temporary directory usable for parallel
/// tests. In the child, the old tempfile-backed raw frame stream cannot open.
#[test]
fn title_overlay_streams_six_minutes_of_words() {
    const CHILD: &str = "CUT_TEST_TITLE_STREAM_ROOT";
    let Some(root) = std::env::var_os(CHILD) else {
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, b"regular file").unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "title_overlay::title_overlay_streams_six_minutes_of_words",
            ])
            .env(CHILD, dir.path())
            .env("SHELLX_CUT_HOME", dir.path())
            .env("TMPDIR", blocked)
            .output()
            .unwrap();
        assert!(child.status.success(), "{child:?}");
        let mut staging = std::fs::read_dir(dir.path().join("export-staging")).unwrap();
        assert!(staging.next().is_none());
        return;
    };
    let dir = ::tempfile::tempdir_in(root).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(std::env::temp_dir().is_file());
    }
    let out = dir.path().join("words.mov");
    let words: Vec<_> = (0..360)
        .map(|i| {
            (
                f64::from(i) / 360.0,
                f64::from(i + 1) / 360.0,
                format!("w{i}"),
            )
        })
        .collect();
    let spec = cut_media::title::kinetic(&words, 128, 72, 4, 360_000, "#FFFFFF", 18.0, 0.6);
    cut_media::render::encode_title_overlay(&spec, &out).expect("six-minute title");
    let probe = std::process::Command::new(cut_media::ffmpeg::ffprobe_bin())
        .args([
            "-v",
            "error",
            "-count_frames",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,pix_fmt,nb_read_frames,avg_frame_rate",
            "-of",
            "json",
        ])
        .arg(&out)
        .output()
        .unwrap();
    assert!(probe.status.success(), "{probe:?}");
    let info: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
    let stream = &info["streams"][0];
    assert_eq!(stream["codec_name"], "qtrle");
    assert_eq!(stream["pix_fmt"], "argb");
    assert_eq!(stream["avg_frame_rate"], "4/1");
    assert_eq!(stream["nb_read_frames"], "1440");
}

/// Native motion-graphics title regression: a TitleSpec encodes to a transparent
/// qtrle .mov (encode_title_overlay) that composites through the EXISTING
/// overlay pipeline with its ALPHA intact — proven at the pixel level. A red
/// rect title over a green base: inside the rect = red (title), OUTSIDE the
/// rect = green (the base shows through the transparent area — the alpha
/// survived). This is the whole load-bearing assumption of the title feature.
#[test]
fn title_overlay_composites_with_alpha() {
    use cut_media::title::{Easing, Keyframe, LayerContent, TitleLayer, TitleSpec};
    let dir = tempfile::tempdir().unwrap();
    // Base: 2s solid green.
    let base = dir.path().join("base.mp4");
    let args: Vec<String> = [
        "-f",
        "lavfi",
        "-i",
        "color=c=green:s=320x240:r=30:d=2",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
    ]
    .iter()
    .map(|s| s.to_string())
    .chain([base.display().to_string()])
    .collect();
    cut_media::ffmpeg::run_ffmpeg(&args).expect("base generation");

    // Title: a fully-opaque red rect covering the MIDDLE of the frame; the rest
    // of the canvas is transparent (resvg draws nothing there).
    let spec = TitleSpec {
        width: 320,
        height: 240,
        fps: 30,
        duration_ms: 2000,
        layers: vec![TitleLayer {
            content: LayerContent::Rect {
                color: "#FF0000".into(),
                opacity: 1.0,
                radius_px: 0.0,
            },
            x: 0.25,
            y: 0.375,
            w: 0.5,
            h: 0.25,
            keyframes: vec![Keyframe {
                t: 0.0,
                opacity: 1.0,
                tx: 0.0,
                ty: 0.0,
                scale: 1.0,
            }],
            easing: Easing::Linear,
        }],
    };
    let title_mov = dir.path().join("title.mov");
    cut_media::render::encode_title_overlay(&spec, &title_mov).expect("title encode");
    // The .mov must carry a real alpha channel (qtrle).
    let pf = std::process::Command::new(cut_media::ffmpeg::ffprobe_bin())
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=pix_fmt",
            "-of",
            "csv=p=0",
        ])
        .arg(&title_mov)
        .output()
        .expect("ffprobe title");
    let pix = String::from_utf8_lossy(&pf.stdout);
    assert!(
        pix.contains("argb")
            || pix.contains("rgba")
            || pix.contains("bgra")
            || pix.contains("yuva"),
        "title .mov must have an alpha pix_fmt, got {pix:?}"
    );

    let mut p = Project::new(
        "t",
        ProjectSettings {
            width: 320,
            height: 240,
            fps: 30.0,
            audio_rate: 48_000,
            color: cut_core::ColorConfig::default(),
        },
    );
    let mk_asset = |path: &Path, kind: &str| cut_core::Asset {
        full_file_digest: None,
        path: path.display().to_string(),
        hash: "sha256:test".into(),
        probe: Some(serde_json::json!({"kind": kind, "width": 320, "height": 240})),
        transcript: None,
        perception: None,
        proxy: None,
        filmstrip: None,
    };
    p.assets.insert("base".into(), mk_asset(&base, "video"));
    p.assets
        .insert("title".into(), mk_asset(&title_mov, "video"));
    p.track_mut("v1").unwrap().clips = vec![Clip::Media(MediaClip {
        id: "c1".into(),
        asset: "base".into(),
        src_in_ms: 0,
        src_out_ms: 2000,
        effects: vec![],
        gain_db: 0.0,
        transform: None,
        crop: None,
        fade: None,
        xfade_in_ms: 0,
        xfade_kind: None,
        speed: 1.0,
        grade: None,
        matte: None,
        mask: None,
        reverse: false,
        freeze: None,
        animation: None,
        keyframes: vec![],
        eq: None,
        mute_ranges: vec![],
        stabilize: None,
        speed_ramp: None,
        input_color_space: None,
        nest: None,
        grade_stack: vec![],
        grade_windows: vec![],
        markers: vec![],
    })];
    // Title on a full-frame overlay track (no transform — it's already canvas-sized).
    p.tracks.push(Track {
        id: "v2".into(),
        kind: TrackKind::Video,
        clips: vec![Clip::Media(MediaClip {
            id: "t1".into(),
            asset: "title".into(),
            src_in_ms: 0,
            src_out_ms: 2000,
            effects: vec![],
            gain_db: 0.0,
            transform: None,
            crop: None,
            fade: None,
            xfade_in_ms: 0,
            xfade_kind: None,
            speed: 1.0,
            grade: None,
            matte: None,
            mask: None,
            reverse: false,
            freeze: None,
            animation: None,
            keyframes: vec![],
            eq: None,
            mute_ranges: vec![],
            stabilize: None,
            speed_ramp: None,
            input_color_space: None,
            nest: None,
            grade_stack: vec![],
            grade_windows: vec![],
            markers: vec![],
        })],
        gain_db: 0.0,
        gain_windows: vec![],
        blend_mode: None,
        visible: true,
        locked: false,
        muted: false,
        solo: false,
        pan: 0.0,
    });
    let edl = edl_from_project(&p);
    let fence = PathFence::new(dir.path()).unwrap();
    let out = render_final(
        &p,
        &edl,
        &fence,
        Path::new("titled.mp4"),
        &RenderPreset::default(),
        RenderOptions::default(),
        None,
    )
    .expect("title render");
    // Centre (inside the rect) = red title; corner (outside) = green base through alpha.
    let rgb = frame_rgb(&out.path, 1.0, 320, 240);
    let (r, g, _b) = px(&rgb, 320, 160, 120);
    assert!(r > 150 && g < 110, "title rect centre is red: ({r},{g},_)");
    let (r, g, _b) = px(&rgb, 320, 20, 20);
    assert!(
        g > 100 && r < 110,
        "outside the title: green base shows through the alpha ({r},{g},_)"
    );

    // Contain the whole edit when the output changes aspect. The title must
    // stay centered and a translucent PiP must stay in the lower right of the
    // picture, leaving both letterbox and pillarbox bars untouched.
    let red = matte_color_video(dir.path(), "red.mp4", "red");
    add_matte_video_asset(&mut p, "red", &red);
    let mut pip = matte_media_clip("pip", "red", None);
    pip.transform = Some(cut_core::ClipTransform {
        x: 0.5,
        y: 0.5,
        scale: 0.5,
        opacity: 0.5,
        ..cut_core::ClipTransform::identity()
    });
    let mut track = p.track("v2").unwrap().clone();
    track.id = "pip".into();
    track.clips = vec![Clip::Media(pip)];
    p.tracks.insert(1, track);
    let edl = edl_from_project(&p);
    for (width, height, x, y) in [(216, 384, 0, 110), (216, 216, 0, 26), (384, 216, 48, 0)] {
        let out = render_final(
            &p,
            &edl,
            &fence,
            Path::new(&format!("contain-{width}-{height}.mp4")),
            &RenderPreset::default(),
            RenderOptions {
                resolution: cut_media::Resolution::Explicit { width, height },
                ..Default::default()
            },
            None,
        )
        .unwrap();
        let frame = frame_rgb(&out.path, 0.5, width, height);
        let sample = |x, y| px(&frame, width, x, y);
        assert_near("title", sample(width / 2, height / 2), (255, 0, 0), 10);
        assert_near("base", sample(x + 12, y + 12), (0, 128, 0), 10);
        assert_near(
            "PiP",
            sample(width - x - 12, height - y - 12),
            (128, 64, 0),
            10,
        );
        assert_near("bar", sample(width - 8, height - 8), (0, 0, 0), 8);
    }
}
