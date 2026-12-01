use super::bundle_caption_files;
use cut_core::{CaptionClip, Clip, Project, ProjectSettings, Track, TrackKind};

fn project(text: &str) -> Project {
    let mut project = Project::new("test", ProjectSettings::default());
    project.tracks.push(Track {
        id: "captions".into(),
        kind: TrackKind::Caption,
        clips: vec![Clip::Caption(CaptionClip {
            id: "caption".into(),
            text: text.into(),
            style_ref: None,
            range_ms: [1000, 2000],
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
    project
}

#[test]
fn srt_sidecar_cannot_inject_a_cue() {
    let p = project("line one\n\n2\n00:00:09,000 --> 00:00:10,000\nEVIL");
    let (srt, _, count) = bundle_caption_files(&p, 0, 3000);
    assert_eq!(count, 1);
    assert_eq!(srt.matches("-->").count(), 1, "{srt:?}");
    assert_eq!(cut_export::captions_in::parse(&srt).unwrap().len(), 1);
    assert_eq!(
        srt,
        "1\n00:00:01,000 --> 00:00:02,000\nline one\n2\n00:00:09,000 -> 00:00:10,000\nEVIL\n\n"
    );
}

#[test]
fn vtt_sidecar_cannot_inject_a_cue() {
    let p = project("line one\n\n2\n00:00:09.000 --> 00:00:10.000\nEVIL");
    let (_, vtt, count) = bundle_caption_files(&p, 0, 3000);
    assert_eq!(count, 1);
    assert_eq!(vtt.matches("-->").count(), 1, "{vtt:?}");
    assert_eq!(cut_export::captions_in::parse(&vtt).unwrap().len(), 1);
    assert_eq!(vtt, "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nline one\n2\n00:00:09.000 -> 00:00:10.000\nEVIL\n\n");
}

#[test]
fn sidecars_skip_empty_text_and_keep_projects_independent() {
    let empty = project("\u{0}\u{85} \t");
    let original = "first\rsecond\r\n \t\r\nthird";
    let other = project(original);
    let (srt, vtt, count) = bundle_caption_files(&empty, 0, 3000);
    assert_eq!((srt.as_str(), vtt.as_str(), count), ("", "WEBVTT\n\n", 0));
    let (srt, vtt, count) = bundle_caption_files(&other, 1500, 3000);
    assert_eq!(count, 1);
    assert_eq!(
        srt,
        "1\n00:00:00,000 --> 00:00:00,500\nfirst\nsecond\nthird\n\n"
    );
    assert_eq!(
        vtt,
        "WEBVTT\n\n00:00:00.000 --> 00:00:00.500\nfirst\nsecond\nthird\n\n"
    );
    let Clip::Caption(caption) = &other.tracks.last().unwrap().clips[0] else {
        panic!("expected caption");
    };
    assert_eq!(caption.text, original);
    assert_eq!(bundle_caption_files(&empty, 0, 3000).2, 0);
}

#[test]
fn sidecars_preserve_normal_multiline_caption() {
    let p = project("line one\nline two");
    let (srt, vtt, count) = bundle_caption_files(&p, 0, 3000);
    assert_eq!(count, 1);
    assert_eq!(
        srt,
        "1\n00:00:01,000 --> 00:00:02,000\nline one\nline two\n\n"
    );
    assert_eq!(
        vtt,
        "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nline one\nline two\n\n"
    );
}
