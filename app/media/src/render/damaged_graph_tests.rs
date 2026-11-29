//! A damaged still must not make a composed frame or export spin forever.
use super::*;
use std::time::Duration;

fn picture_graph(name: &str) -> Graph {
    Graph {
        inputs: vec![GraphInput {
            path: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(name),
            image: true,
            proxy: false,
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
