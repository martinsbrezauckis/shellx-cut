//! A damaged still must not make a composed frame or export spin forever.
use super::*;
use std::io::{Seek, Write};
use std::time::Duration;

fn picture_graph(name: &str) -> Graph {
    Graph {
        inputs: vec![GraphInput {
            path: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(name),
            image: true,
            proxy_color: None,
            gpu_decode: false,
            decode_threads: None,
        }],
        filter: "[0:v]trim=end=1,setpts=PTS-STARTPTS[vout]".into(),
        video_out: "vout".into(),
        audio_out: None,
        _ass_dir: None,
        _cmd_files: Vec::new(),
    }
}

fn render_picture(name: &str) -> Result<(), cut_core::CutError> {
    let graph = picture_graph(name);
    let mut args = graph_args(&graph, "vout", None)?;
    args.extend([
        "-frames:v".into(),
        "1".into(),
        "-f".into(),
        "null".into(),
        "-".into(),
    ]);
    let control = crate::ffmpeg::RenderProcessControl::bounded(Duration::from_secs(3), || false);
    crate::ffmpeg::with_render_process_control(&control, || crate::ffmpeg::run_ffmpeg(&args))
}

#[test]
fn damaged_looped_picture_fails_without_waiting_for_deadline() {
    let error = render_picture("original-still.png").unwrap_err();
    assert!(!error.message.contains("timed out"), "{error:?}");
    assert_eq!(error.code, cut_core::error_codes::UNREADABLE_MEDIA);
    assert!(error.message.contains("original-still.png"));
    assert!(error.suggested_action.is_some());
}

#[test]
fn healthy_looped_picture_still_renders() {
    render_picture("valid-still.png").unwrap();
}

#[test]
fn oversized_still_is_refused_before_rendering() {
    let scratch = tempfile::tempdir().unwrap();
    // Both are valid stills. The grayscale picture exceeds the pixel limit.
    // The 16-bit RGB picture fits the pixel limit but exceeds the allocation cap.
    for (name, header, bytes) in [
        ("oversized.pgm", &b"P5\n10000 7000\n255\n"[..], 70_000_000),
        (
            "large-allocation.ppm",
            &b"P6\n8000 6400\n65535\n"[..],
            307_200_000,
        ),
    ] {
        let picture = scratch.path().join(name);
        let mut image = std::fs::File::create(&picture).unwrap();
        image.write_all(header).unwrap();
        let header_len = image.stream_position().unwrap();
        image.set_len(header_len + bytes).unwrap();
        drop(image);
        let mut graph = picture_graph("valid-still.png");
        graph.inputs[0].path = picture;
        let error = graph_args(&graph, "vout", None)
            .expect_err("a readable but oversized still must be refused before rendering");
        assert_eq!(error.code, cut_core::error_codes::UNREADABLE_MEDIA);
        assert_eq!(error.message, "This picture is too large to use in Cut.");
        assert!(error.suggested_action.is_some());
    }
}
