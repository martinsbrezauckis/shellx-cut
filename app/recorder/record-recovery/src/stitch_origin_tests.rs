//! Producer proof cannot be replaced by shape, duration or plausible received facts.
use super::*;

fn capture() -> (tempfile::TempDir, Vec<crate::Checkpoint>) {
    let dir = tempdir().unwrap();
    let mut start = CaptureStart::new("origin", 15_000);
    start.output_cadence = Some(FrameRate::new(30, 1).unwrap());
    let mut owner = ManifestOwner::begin(dir.path(), start).unwrap();
    publish_sparse(&mut owner, 0, "red", &[0, 500], 0, 1_000);
    owner.pause_start(1_500).unwrap();
    owner.pause_end(2_500).unwrap();
    publish_sparse(&mut owner, 1, "blue", &[0, 500], 3_000, 4_000);
    let segments = read_manifest(dir.path()).unwrap().checkpoints;
    (dir, segments)
}

#[test]
fn fresh_exact_paused_output_remembers_origin_without_warning_notes() {
    let (dir, segments) = capture();
    let made = stitch_complete_with_media(dir.path(), &segments, "ffmpeg", "ffprobe", "source.mp4")
        .unwrap();
    assert!(made.notes.is_empty(), "{:?}", made.notes);
    assert!(
        cut_media::cache_trust::trusted(&made.path),
        "exact output needs producer origin even without notes"
    );
}

#[test]
fn existing_paused_output_without_origin_is_refused_without_mutation() {
    let (dir, segments) = capture();
    let made = stitch_complete_with_media(dir.path(), &segments, "ffmpeg", "ffprobe", "source.mp4")
        .unwrap();
    cut_media::cache_trust::forget(&made.path);
    let output = std::fs::read(&made.path).unwrap();
    let journal = std::fs::read(dir.path().join(MANIFEST_FILE)).unwrap();
    let result =
        stitch_complete_with_media(dir.path(), &segments, "ffmpeg", "ffprobe", "source.mp4");
    assert!(
        result.is_err(),
        "media shape must not bless an unrecorded paused source"
    );
    assert_eq!(std::fs::read(&made.path).unwrap(), output);
    assert_eq!(
        std::fs::read(dir.path().join(MANIFEST_FILE)).unwrap(),
        journal
    );
}

#[test]
fn changed_pause_facts_with_identical_compact_duration_do_not_reuse_origin() {
    let (dir, segments) = capture();
    let made = stitch_complete_with_media(dir.path(), &segments, "ffmpeg", "ffprobe", "source.mp4")
        .unwrap();
    let path = dir.path().join(MANIFEST_FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    let changed = text
        .lines()
        .map(|line| {
            let mut entry: serde_json::Value = serde_json::from_str(line).unwrap();
            if matches!(entry["kind"].as_str(), Some("pause_start" | "pause_end")) {
                entry["at_ms"] = serde_json::json!(entry["at_ms"].as_u64().unwrap() + 100);
            }
            serde_json::to_string(&entry).unwrap() + "\n"
        })
        .collect::<String>();
    std::fs::write(&path, &changed).unwrap();
    let manifest = read_manifest(dir.path()).unwrap();
    let before = std::fs::read(&made.path).unwrap();
    assert!(
        stitch_complete_with_media(
            dir.path(),
            &manifest.checkpoints,
            "ffmpeg",
            "ffprobe",
            "source.mp4"
        )
        .is_err(),
        "an equal-duration pause edit is different capture evidence"
    );
    assert_eq!(std::fs::read(&made.path).unwrap(), before);
    assert_eq!(std::fs::read_to_string(path).unwrap(), changed);
}

#[test]
fn paused_origin_requirement_survives_manifest_and_output_replacement() {
    let (dir, segments) = capture();
    let made = stitch_complete_with_media(dir.path(), &segments, "ffmpeg", "ffprobe", "source.mp4")
        .unwrap();
    assert!(crate::paused_source_origin_recorded(&made.path));
    let journal = dir.path().join(MANIFEST_FILE);
    let original = std::fs::read_to_string(&journal).unwrap();
    std::fs::remove_file(&journal).unwrap();
    assert!(
        crate::paused_source_origin_recorded(&made.path),
        "missing facts cannot downgrade a paused producer source to legacy"
    );
    let no_pause = original
        .lines()
        .filter(|line| {
            let entry: serde_json::Value = serde_json::from_str(line).unwrap();
            !matches!(entry["kind"].as_str(), Some("pause_start" | "pause_end"))
        })
        .map(|line| line.to_string() + "\n")
        .collect::<String>();
    std::fs::write(&journal, no_pause).unwrap();
    let manifest = read_manifest(dir.path()).unwrap();
    assert!(!manifest.has_pauses());
    assert!(crate::paused_source_origin_recorded(&made.path));
    assert!(!crate::source_origin_matches(dir.path(), &manifest, &made.path).unwrap());
    std::fs::write(&made.path, b"replacement source bytes").unwrap();
    assert!(
        crate::paused_source_origin_recorded(&made.path),
        "replacement bytes cannot erase the proof requirement"
    );
    assert!(!crate::source_origin_matches(dir.path(), &manifest, &made.path).unwrap());
    cut_media::cache_trust::remember(&made.path);
    assert!(
        crate::paused_source_origin_recorded(&made.path),
        "generic cache refresh cannot erase a paused-source requirement"
    );
}

#[test]
fn fresh_unpaused_producer_source_has_no_paused_requirement() {
    let (dir, segments) = capture();
    let journal = dir.path().join(MANIFEST_FILE);
    let text = std::fs::read_to_string(&journal).unwrap();
    let no_pause = text
        .lines()
        .filter(|line| {
            let entry: serde_json::Value = serde_json::from_str(line).unwrap();
            !matches!(entry["kind"].as_str(), Some("pause_start" | "pause_end"))
        })
        .map(|line| line.to_string() + "\n")
        .collect::<String>();
    std::fs::write(journal, no_pause).unwrap();
    assert!(!read_manifest(dir.path()).unwrap().has_pauses());
    let made = stitch_complete_with_media(dir.path(), &segments, "ffmpeg", "ffprobe", "source.mp4")
        .unwrap();
    assert!(cut_media::cache_trust::trusted(&made.path));
    assert!(
        !crate::paused_source_origin_recorded(&made.path),
        "ordinary unpaused producer records are not a paused requirement"
    );
}
