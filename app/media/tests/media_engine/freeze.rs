use super::*;

/// edit.freeze integration test: a GREEN(0–1s)→RED(1–2s) clip frozen on a GREEN frame
/// (at_ms=200) renders GREEN across its WHOLE 2s slot (the held frame fills the
/// duration via tpad) — both the early AND late sampled frames are green, where a
/// normal render would have gone red at 1s. Duration is unchanged. Exercises the
/// real trim(1 frame),setpts,tpad,conform chain through render_final.
#[test]
fn render_freeze_holds_one_frame() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("greenred_fz.mp4");
    let args: Vec<String> = [
        "-f",
        "lavfi",
        "-i",
        "color=c=green:s=320x240:r=30:d=1",
        "-f",
        "lavfi",
        "-i",
        "color=c=red:s=320x240:r=30:d=1",
        "-filter_complex",
        "[0:v][1:v]concat=n=2:v=1:a=0[v]",
        "-map",
        "[v]",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
    ]
    .iter()
    .map(|s| s.to_string())
    .chain([src.display().to_string()])
    .collect();
    cut_media::ffmpeg::run_ffmpeg(&args).expect("green→red source generation");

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
    p.assets.insert(
        "a1".into(),
        cut_core::Asset {
            full_file_digest: None,
            path: src.display().to_string(),
            hash: "sha256:greenred_fz".into(),
            probe: Some(serde_json::json!({"kind": "video", "width": 320, "height": 240})),
            transcript: None,
            perception: None,
            proxy: None,
            filmstrip: None,
        },
    );
    p.track_mut("v1").unwrap().clips = vec![Clip::Media(MediaClip {
        id: "c1".into(),
        asset: "a1".into(),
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
        // freeze on a GREEN frame (200ms into the green first second).
        freeze: Some(cut_core::ClipFreeze { at_ms: 200 }),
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
    let fence = PathFence::new(dir.path()).unwrap();
    let edl = edl_from_project(&p);
    let out = render_final(
        &p,
        &edl,
        &fence,
        Path::new("frozen.mp4"),
        &RenderPreset::default(),
        RenderOptions::default(),
        None,
    )
    .expect("freeze render");

    // The held green frame fills BOTH halves of the slot (no red at 1.5s).
    let early = frame_rgb(&out.path, 0.5, 320, 240);
    let late = frame_rgb(&out.path, 1.5, 320, 240);
    let (re, ge, _) = px(&early, 320, 160, 120);
    let (rl, gl, _) = px(&late, 320, 160, 120);
    assert!(
        ge > 100 && re < 100,
        "frozen @0.5s should be GREEN ({re},{ge})"
    );
    assert!(
        gl > 100 && rl < 100,
        "frozen @1.5s should STILL be GREEN ({rl},{gl})"
    );
    // Duration unchanged by the freeze (~2s).
    assert!(
        out.duration_ms.abs_diff(2000) <= 70,
        "freeze fills the slot: duration {} ≈ 2000ms",
        out.duration_ms
    );
}

/// A split V2 clip with edit.freeze clamped to 1999 ms used to turn black:
/// the trim started at 3.967 s, after frame 119 but before the cut at 4 s.
/// Only that frame is red, so a neighboring frame or a missing layer fails.
#[test]
fn render_freeze_last_overlay_frame_in_preview_and_export() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("split.mp4");
    cut_media::ffmpeg::run_ffmpeg(&[
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        "color=green:s=320x240:r=30:d=6,drawbox=color=red:t=fill:enable='eq(n,119)'".into(),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "ultrafast".into(),
        src.display().to_string(),
    ])
    .expect("source with one red frame");

    let project: Project = serde_json::from_value(serde_json::json!({
        "schema": "shellx-cut/1", "name": "last-frame",
        "settings": {"width": 320, "height": 240, "fps": 30.0, "audio_rate": 48000},
        "assets": {"a1": {"path": src, "hash": "sha256:split",
            "probe": {"kind": "video", "width": 320, "height": 240, "fps": 30.0}}},
        "tracks": [
            {"id": "v1", "kind": "video", "clips": [
                {"id": "c1", "asset": "a1", "src_in_ms": 0, "src_out_ms": 2000},
                {"kind": "gap", "duration_ms": 2000},
                {"id": "c3", "asset": "a1", "src_in_ms": 4000, "src_out_ms": 6000}
            ]},
            {"id": "v2", "kind": "video", "clips": [
                {"kind": "gap", "duration_ms": 2000},
                {"id": "c2", "asset": "a1", "src_in_ms": 2000, "src_out_ms": 4000,
                 "freeze": {"at_ms": 1999}}
            ]}
        ]
    }))
    .unwrap();
    let edl = edl_from_project(&project);
    let paused = dir.path().join("paused.jpg");
    let jpeg = extract_frame(&project, &edl, dir.path(), 2200, None).expect("paused frame");
    std::fs::write(&paused, jpeg).unwrap();
    let out = render_final(
        &project,
        &edl,
        &PathFence::new(dir.path()).unwrap(),
        Path::new("held.mp4"),
        &RenderPreset::default(),
        RenderOptions::default(),
        None,
    )
    .expect("export with a frozen overlay");
    for (path, at) in [(&paused, 0.0), (&out.path, 2.2), (&out.path, 3.9)] {
        let rgb = frame_rgb(path, at, 320, 240);
        let (r, g, b) = px(&rgb, 320, 160, 120);
        assert!(
            r > 200 && g < 50 && b < 50,
            "{path:?} at {at}s should hold red frame 119, got {r},{g},{b}"
        );
    }
    let after = frame_rgb(&out.path, 4.1, 320, 240);
    let (r, g, _) = px(&after, 320, 160, 120);
    assert!(g > 100 && r < 50, "freeze must end at the cut, got {r},{g}");
}
