//! SRT export tests — exact-output (no examples/ file for SRT; the format is
//! simple enough that the expected document is asserted verbatim).

mod common;

use common::scenario;
use cut_export::{export_srt, ExportError};

#[test]
fn srt_exact_output_for_scenario() {
    let srt = export_srt(&scenario()).expect("render srt");
    let expected = "1\n\
                    00:00:00,000 --> 00:00:01,200\n\
                    Hello world\n\
                    \n\
                    2\n\
                    00:00:01,500 --> 00:00:02,600\n\
                    Second line\n\
                    \n";
    assert_eq!(srt, expected);
}

#[test]
fn srt_hour_rollover_and_skip_rules() {
    let tl = serde_json::json!({
        "settings": {"fps": 30},
        "assets": {},
        "tracks": [{"id": "cap1", "kind": "caption", "clips": [
            {"id": "s1", "text": "Late cue", "range_ms": [3_661_001, 3_662_500]},
            {"id": "bad1", "text": "", "range_ms": [0, 100]},          // empty text: skipped
            {"id": "bad2", "text": "No range"},                        // missing range: skipped
            {"id": "bad3", "text": "Inverted", "range_ms": [500, 500]} // zero-length: skipped
        ]}]
    });
    let srt = export_srt(&tl).unwrap();
    assert_eq!(srt, "1\n01:01:01,001 --> 01:01:02,500\nLate cue\n\n");
}

#[test]
fn srt_cue_text_cannot_inject_another_cue() {
    let tl = serde_json::json!({
        "settings": {}, "tracks": [{"kind":"caption", "clips":[
            {"text":"line one\n\n2\n00:00:09,000 --> 00:00:10,000\nEVIL", "range_ms":[0,1000]}
        ]}]
    });
    let srt = export_srt(&tl).unwrap();
    assert_eq!(srt.matches("-->").count(), 1, "{srt:?}");
    assert_eq!(cut_export::captions_in::parse(&srt).unwrap().len(), 1);
    assert_eq!(
        srt,
        "1\n00:00:00,000 --> 00:00:01,000\nline one\n2\n00:00:09,000 -> 00:00:10,000\nEVIL\n\n"
    );
}

#[test]
fn srt_preserves_normal_multiline_caption() {
    let tl = serde_json::json!({
        "settings": {}, "tracks": [{"kind":"caption", "clips":[
            {"text":"line one\nline two", "range_ms":[0,1000]}
        ]}]
    });
    assert_eq!(
        export_srt(&tl).unwrap(),
        "1\n00:00:00,000 --> 00:00:01,000\nline one\nline two\n\n"
    );
}

#[test]
fn srt_skips_empty_cleaned_text_and_normalizes_cr() {
    let tl = serde_json::json!({
        "settings": {}, "tracks": [{"kind":"caption", "clips":[
            {"text":"\u{0}\u{85} \t", "range_ms":[0,1000]},
            {"text":"first\rsecond\r\n \t\r\nthird", "range_ms":[1000,2000]}
        ]}]
    });
    assert_eq!(
        export_srt(&tl).unwrap(),
        "1\n00:00:01,000 --> 00:00:02,000\nfirst\nsecond\nthird\n\n"
    );
    let empty = serde_json::json!({
        "settings": {}, "tracks": [{"kind":"caption", "clips":[
            {"text":"\u{0}\u{85} \t", "range_ms":[0,1000]}
        ]}]
    });
    assert!(matches!(export_srt(&empty), Err(ExportError::NoCaptions)));
}

#[test]
fn srt_without_caption_track_is_actionable_error() {
    let tl = serde_json::json!({"settings": {"fps": 30}, "assets": {}, "tracks": []});
    let err = export_srt(&tl).unwrap_err();
    assert!(matches!(err, ExportError::NoCaptions));
    assert!(
        err.to_string().contains("captions.generate"),
        "must suggest the fix"
    );
}
