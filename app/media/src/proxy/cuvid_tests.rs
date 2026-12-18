use super::*;
use serde_json::json;

fn source() -> Value {
    json!({"format":{"format_name":"matroska,webm"},"streams":[{
        "codec_type":"video","codec_name":"av1","profile":"Main",
        "width":7680,"height":4320,"pix_fmt":"yuv420p10le",
        "sample_aspect_ratio":"1:1","field_order":"progressive",
        "start_time":"0.000000","r_frame_rate":"60/1","avg_frame_rate":"60/1",
        "color_range":"tv","color_space":"bt709","color_primaries":"bt709",
        "color_transfer":"bt709","disposition":{"attached_pic":0}
    }]})
}

#[test]
fn only_the_silent_sdr_8k_profile_is_eligible() {
    assert!(eligible(&source()));
    for (field, value) in [
        ("width", json!(3840)),
        ("height", json!(2160)),
        ("codec_name", json!("hevc")),
        ("pix_fmt", json!("yuv420p")),
        ("profile", json!("High")),
        ("start_time", json!("1.000000")),
        ("avg_frame_rate", json!("59/1")),
        ("r_frame_rate", json!("60000/1001")),
        ("color_transfer", json!("smpte2084")),
        ("color_range", json!("pc")),
        ("color_space", json!("bt2020nc")),
        ("color_primaries", json!(null)),
        ("field_order", json!("tt")),
        ("sample_aspect_ratio", json!("2:1")),
        ("side_data_list", json!([{"rotation":90}])),
        ("tags", json!({"ROTATE":"90"})),
        ("disposition", json!({"attached_pic":1})),
    ] {
        let mut raw = source();
        raw["streams"][0][field] = value;
        assert!(!eligible(&raw), "{field}");
    }
    let mut raw = source();
    raw["streams"]
        .as_array_mut()
        .unwrap()
        .push(json!({"codec_type":"audio"}));
    assert!(!eligible(&raw));
    assert!(!eligible(&Value::Null));
}

#[test]
fn respects_software_and_binary_choices() {
    use SelectionReason::*;
    assert!(automatic(AutomaticHardware, true, false));
    assert!(!automatic(AutomaticHardware, true, true));
    assert!(!automatic(AutomaticHardware, false, false));
    for reason in [
        Environment,
        Chosen,
        AutomaticNoHardware,
        AutomaticOff,
        OnlyOneFound,
        NotFound,
    ] {
        assert!(!automatic(reason, true, false));
    }
}

#[test]
fn decoder_only_changes_the_input_arguments() {
    let args = super::super::proxy_ffmpeg_args(Path::new("source.webm"), Path::new("a1.mp4"), "");
    let fast = accelerated_args(&args);
    assert_eq!(
        &fast[..5],
        ["-xerror", "-c:v", "av1_cuvid", "-resize", "1920x1080"]
    );
    assert_eq!(&fast[5..], args);
    assert_eq!(fast[5], "-i");
    assert!(fast.iter().any(|a| a.starts_with("scale=960:540:")));
    assert!(fast.iter().any(|a| a == "libx264"));
}

#[test]
fn staged_output_requires_full_frame_count_timing_and_color() {
    let mut raw = source();
    raw["streams"][0]["codec_name"] = json!("h264");
    raw["streams"][0]["pix_fmt"] = json!("yuv420p");
    raw["streams"][0]["nb_frames"] = json!("720");
    assert!(complete(&raw, 11999));
    assert!(complete(&raw, 12000));
    assert!(!complete(&raw, 12020));
    for (field, value) in [
        ("nb_frames", json!("719")),
        ("nb_frames", Value::Null),
        ("color_range", json!("pc")),
        ("avg_frame_rate", json!("30/1")),
    ] {
        let mut bad = raw.clone();
        bad["streams"][0][field] = value;
        assert!(!complete(&bad, 11999));
    }
}

#[test]
fn accelerator_failure_retries_once_without_regressing_progress() {
    let values = std::cell::RefCell::new(Vec::new());
    with_fallback(
        &|v| values.borrow_mut().push(v),
        |progress| {
            progress(0.5);
            Err(CutError::new(
                error_codes::FFMPEG,
                "decoder failed",
                "device unavailable",
            ))
        },
        |progress| {
            progress(0.1);
            progress(1.0);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(*values.borrow(), [0.5, 0.5, 1.0]);
    with_fallback(
        &|_| {},
        |_| Ok(true),
        |_| panic!("second encode after success"),
    )
    .unwrap();
}

#[test]
fn cancellation_timeout_and_file_errors_do_not_start_a_retry() {
    for (code, message) in [
        (error_codes::RENDER_CANCELLED, "cancelled"),
        (error_codes::FFMPEG, "operation timed out"),
        (error_codes::INVALID_ARGS, "invalid output"),
    ] {
        let err = with_fallback(
            &|_| {},
            |_| Err(CutError::new(code, message, "test")),
            |_| panic!("unexpected retry"),
        )
        .unwrap_err();
        assert_eq!(err.message, message);
    }
}
