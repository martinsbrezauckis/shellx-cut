use super::*;

/// A static ring must follow the project clock. A 30 fps ring on this 15 fps
/// timeline used up the camera's 15-frame budget halfway through the clip.
#[test]
fn ringed_camera_covers_its_slot_at_15_fps() {
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let base = matte_color_video(dir.path(), "base.mp4", "green");
    let camera = matte_color_video(dir.path(), "camera.mp4", "red");
    let asset = |path: &Path| {
        json!({"path": path, "hash": format!("sha256:{}", path.display()),
            "probe": {"kind":"video", "fps":30, "width":320, "height":240, "has_audio":false}})
    };
    let project: Project = serde_json::from_value(json!({
        "schema":"shellx-cut/1", "name":"camera",
        "settings":{"width":320, "height":240, "fps":15, "audio_rate":48000},
        "assets":{"base":asset(&base), "camera":asset(&camera)},
        "tracks":[
            {"id":"v1", "kind":"video", "clips":[
                {"id":"c1", "asset":"base", "src_in_ms":0, "src_out_ms":1000}
            ]},
            {"id":"v2", "kind":"video", "clips":[
                {"kind":"gap", "duration_ms":15},
                {"id":"c2", "asset":"camera", "src_in_ms":0, "src_out_ms":971,
                 "transform":{"x":0.25, "y":0.25, "scale":0.5, "opacity":1.0,
                    "shape":"circle", "ring":{"width":0.02, "colour":"#ffffffe6"}}}
            ]}
        ]
    }))
    .unwrap();
    let edl = edl_from_project(&project);
    let export = render_final(
        &project,
        &edl,
        &PathFence::new(dir.path()).unwrap(),
        Path::new("camera-export.mp4"),
        &RenderPreset::default(),
        RenderOptions::default(),
        None,
    )
    .unwrap();
    let composed = dir.path().join("composed.jpg");
    for ms in [400, 800, 933] {
        let jpeg = extract_frame(&project, &edl, dir.path(), ms, None).unwrap();
        std::fs::write(&composed, jpeg).unwrap();
        for (path, at) in [(&export.path, ms as f64 / 1000.0), (&composed, 0.0)] {
            let frame = frame_rgb(path, at, 320, 240);
            let (r, g, _) = px(&frame, 320, 160, 140);
            assert!(
                r > 180 && g < 80,
                "{path:?} at {ms} ms: expected camera, got {r},{g}"
            );
        }
    }
}
