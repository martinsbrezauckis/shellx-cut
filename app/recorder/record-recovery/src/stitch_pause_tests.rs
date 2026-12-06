//! Real-ffmpeg tests for pause-aware checkpoint joining and the
//! no-pause identity guard against the recorded base outputs.

use std::path::{Path, PathBuf};
use std::process::Command;

use record_core::FrameRate;
use tempfile::tempdir;

use crate::{
    prepare_cfr_segment, read_manifest, stitch_complete_with_media, verify_media, CaptureStart,
    CheckpointFacts, ManifestOwner, MANIFEST_FILE,
};

fn publish_sparse(
    owner: &mut ManifestOwner,
    sequence: u64,
    color: &str,
    times_ms: &[u64],
    start_ms: u64,
    end_ms: u64,
) {
    let staging = owner.begin_segment(sequence, start_ms).unwrap();
    let expr: Vec<String> = times_ms
        .iter()
        .enumerate()
        .map(|(index, time)| format!("eq(N\\,{index})*{:.3}", *time as f64 / 1000.0))
        .collect();
    assert!(Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            &format!("color=c={color}:s=64x36:r=60"),
        ])
        .args(["-frames:v", &times_ms.len().to_string()])
        .args(["-vf", &format!("setpts=({})/TB", expr.join("+"))])
        .args([
            "-fps_mode",
            "vfr",
            "-video_track_timescale",
            "600",
            "-c:v",
            "libx264",
            "-bf",
            "0",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&staging)
        .status()
        .unwrap()
        .success());
    let media = verify_media("ffmpeg", "ffprobe", &staging).unwrap();
    owner
        .publish(
            sequence,
            &staging,
            CheckpointFacts {
                start_ms,
                end_ms,
                event_offset_ms: start_ms,
                audio_offset_ms: None,
            },
            media,
        )
        .unwrap();
}

fn color_at(path: &Path, at_ms: u64) -> [u8; 3] {
    let out = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-ss",
            &format!("{:.3}", at_ms as f64 / 1000.0),
            "-i",
        ])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            "crop=1:1:32:18,format=rgb24",
            "-f",
            "rawvideo",
            "-",
        ])
        .output()
        .unwrap();
    assert_eq!(out.stdout.len(), 3, "one RGB pixel at {at_ms} ms");
    [out.stdout[0], out.stdout[1], out.stdout[2]]
}

fn dominant(rgb: [u8; 3]) -> usize {
    (0..3).max_by_key(|&channel| rgb[channel]).unwrap()
}

fn logging_ffmpeg(dir: &Path, refuse: Option<&str>) -> (String, PathBuf) {
    let log = dir.join("ffmpeg-all.log");
    let source = dir.join("ffmpeg_wrap.rs");
    let program = dir.join(if cfg!(windows) {
        "ffmpeg-wrap.exe"
    } else {
        "ffmpeg-wrap"
    });
    let log_lit = format!("{:?}", log.display().to_string());
    let refuse_check = refuse.map_or_else(
        || "false".to_string(),
        |name| {
            let name_lit = format!("{name:?}");
            format!("joined.contains({name_lit}) && joined.contains(\"tpad\")")
        },
    );
    let wrapper_src = format!(
        r#"use std::fs::OpenOptions;
use std::io::Write;
use std::process::{{Command, exit}};

fn main() {{
    let args: Vec<String> = std::env::args().skip(1).collect();
    let joined = args.join(" ");
    let mut f = OpenOptions::new().create(true).append(true).open({log_lit}).unwrap();
    writeln!(f, "ARGV:{{joined}}").unwrap();
    drop(f);
    if {refuse_check} {{
        exit(1);
    }}
    let status = Command::new("ffmpeg").args(&args).status().unwrap();
    exit(status.code().unwrap_or(1));
}}
"#
    );
    std::fs::write(&source, wrapper_src).unwrap();
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let compiled = Command::new(rustc)
        .args(["--edition=2021"])
        .arg(&source)
        .arg("-o")
        .arg(&program)
        .output()
        .expect("start rustc for ffmpeg test wrapper");
    assert!(
        compiled.status.success(),
        "compile ffmpeg test wrapper: {}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    (program.display().to_string(), log)
}

fn normalize_argv(line: &str, own: &Path) -> String {
    let own_str = own.display().to_string();
    let replaced = line.replace(&own_str, "<OWN>");
    let pid = std::process::id().to_string();
    let mut out = replaced
        .replace(&format!(".{pid}."), ".<PID>.")
        .replace('\\', "/");
    while let Some(start) = out.find(".stitch-work-") {
        if let Some(rel_end) = out[start..].find('/') {
            out.replace_range(start..start + rel_end, "<WORK>");
        } else {
            break;
        }
    }
    out
}

/// Hard-requirement guard: a take without any pause keeps the exact v1
/// manifest lines, the exact SegmentPlans, the exact ffmpeg arguments in order,
/// the exact prepared-part reuse, and the exact stitched MediaFacts of the
/// base commit (`2ced20107`).
#[test]
fn guard_take_without_pause_matches_base_plan_args_manifest_and_media_exactly() {
    let dir = tempdir().unwrap();
    let own = dir.path().join("own");
    std::fs::create_dir(&own).unwrap();
    let mut start = CaptureStart::new("guard-no-pause", 15_000);
    start.output_cadence = Some(FrameRate::new(30, 1).unwrap());
    let mut owner = ManifestOwner::begin(&own, start).unwrap();
    publish_sparse(
        &mut owner,
        0,
        "red",
        &[0, 400, 3_000, 9_000, 14_200],
        120,
        15_013,
    );
    publish_sparse(&mut owner, 1, "lime", &[0, 6_000, 13_900], 16_900, 30_920);
    publish_sparse(&mut owner, 2, "blue", &[0, 100, 148], 31_759, 32_100);

    let manifest_text = std::fs::read_to_string(own.join(MANIFEST_FILE)).unwrap();
    assert_eq!(manifest_text.lines().count(), 7);
    assert!(manifest_text
        .lines()
        .next()
        .unwrap()
        .contains("shellx-cut/record-checkpoints/1"));
    let manifest = read_manifest(&own).unwrap();
    assert!(!manifest.has_pauses());
    let segments = manifest.checkpoints.clone();
    let media: Vec<_> = segments
        .iter()
        .map(|segment| segment.media.clone().unwrap())
        .collect();
    let plans =
        crate::stitch::plan::plan_segments_with_pauses(&segments, &media, manifest.pause_spans())
            .unwrap();
    assert_eq!(
        plans,
        vec![
            crate::stitch::plan::SegmentPlan {
                start_ms: 0,
                end_ms: 16_900,
                lead_ms: 120,
                span_ms: 14_893,
                hold_ms: 1_887,
                media_ms: 14_217,
            },
            crate::stitch::plan::SegmentPlan {
                start_ms: 16_900,
                end_ms: 31_759,
                lead_ms: 0,
                span_ms: 14_020,
                hold_ms: 839,
                media_ms: 13_917,
            },
            crate::stitch::plan::SegmentPlan {
                start_ms: 31_759,
                end_ms: 32_100,
                lead_ms: 0,
                span_ms: 341,
                hold_ms: 0,
                media_ms: 150,
            },
        ]
    );

    // The one intended difference from the pinned base plan: each part names the
    // untagged capture's matrix and converts to SDR BT.709, and says so on output.
    // These parts are 64x36: an unnamed capture that small holds BT.601 except on macOS.
    let unnamed = if cfg!(target_os = "macos") {
        "bt709"
    } else {
        "smpte170m"
    };
    let to709 = format!("setparams=colorspace={unnamed}:color_primaries=bt709:color_trc=bt709:range=tv,scale=out_color_matrix=bt709:out_range=tv:flags=bicubic+accurate_rnd+full_chroma_int,setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv,");
    let tags = "-color_range tv -colorspace bt709 -color_primaries bt709 -color_trc bt709";

    let (ffmpeg, log) = logging_ffmpeg(dir.path(), None);
    prepare_cfr_segment(&own, &segments[..1], 0, Some(16_900), &ffmpeg, "ffprobe").unwrap();
    prepare_cfr_segment(&own, &segments[..2], 1, Some(31_759), &ffmpeg, "ffprobe").unwrap();
    let prep_lines: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|line| normalize_argv(line, &own))
        .collect();
    let preset = if cfg!(target_os = "macos") {
        " -preset veryfast"
    } else {
        ""
    };
    assert_eq!(
        prep_lines,
        vec![
            format!("ARGV:-v error -y -protocol_whitelist file,pipe,crypto,data -format_whitelist mov -f mov -i <OWN>/checkpoints/segment-000000.mp4 -filter_complex [0:v]{to709}fps=30/1:eof_action=pass,tpad=start=4:start_mode=clone:stop=507:stop_mode=clone,split=2[a][b];[a]trim=end_frame=447,setpts=N/(30/1)/TB[pa];[b]trim=start_frame=447:end_frame=477,setpts=N/(30/1)/TB[pu] -map [pa] -an -c:v libx264 -bf 0{preset} -pix_fmt yuv420p {tags} <OWN>/stitch-cache/.segment-000000.<PID>.main.part.mp4 -map [pu] -an -c:v libx264 -bf 0{preset} -pix_fmt yuv420p {tags} <OWN>/stitch-cache/.segment-000000.<PID>.unit.part.mp4"),
            format!("ARGV:-v error -y -protocol_whitelist file,pipe,crypto,data -format_whitelist mov -f mov -i <OWN>/checkpoints/segment-000001.mp4 -filter_complex [0:v]{to709}fps=30/1:eof_action=pass,tpad=start=0:start_mode=clone:stop=476:stop_mode=clone,trim=end_frame=446,setpts=N/(30/1)/TB[pa] -map [pa] -an -c:v libx264 -bf 0{preset} -pix_fmt yuv420p {tags} <OWN>/stitch-cache/.segment-000001.<PID>.main.part.mp4"),
        ]
    );
    std::fs::write(&log, "").unwrap();

    let stitched =
        stitch_complete_with_media(&own, &segments, &ffmpeg, "ffprobe", "source.mp4").unwrap();
    let stop_lines: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|line| normalize_argv(line, &own))
        .collect();
    assert_eq!(
        stop_lines,
        vec![
            format!("ARGV:-v error -y -protocol_whitelist file,pipe,crypto,data -format_whitelist mov -f mov -i <OWN>/checkpoints/segment-000002.mp4 -filter_complex [0:v]{to709}fps=30/1:eof_action=pass,tpad=start=0:start_mode=clone:stop=40:stop_mode=clone,trim=end_frame=10,setpts=N/(30/1)/TB[pa] -map [pa] -an -c:v libx264 -bf 0{preset} -pix_fmt yuv420p {tags} <OWN>/<WORK>/segment-000002-341.mp4"),
            "ARGV:-v error -y -protocol_whitelist file,pipe,crypto,data -format_whitelist concat,mov -f concat -safe 0 -i <OWN>/<WORK>/concat.txt -c copy <OWN>/<WORK>/output.part.mp4".to_string(),
        ]
    );
    assert!(stitched.notes.is_empty());
    assert_eq!(stitched.media.duration_ms, 32_100);
    assert_eq!(stitched.media.decoded_video_frames, 963);
    assert_eq!(stitched.media.avg_frame_rate, FrameRate::new(30, 1).ok());
    assert_eq!(stitched.media.r_frame_rate, FrameRate::new(30, 1).ok());

    // Guard extension for reader and writer on ordinary takes without pauses:
    // 1. Timestamps > MAX_TAKE_MS are accepted by both writer and reader as on base.
    let over_max_dir = tempdir().unwrap();
    let over_start = crate::stitch::plan::MAX_TAKE_MS + 1_000;
    let over_end = over_start + 500;
    let mut writer_over =
        ManifestOwner::begin(over_max_dir.path(), CaptureStart::new("over-base", 15_000)).unwrap();
    let st_over = writer_over.begin_segment(0, over_start).unwrap();
    std::fs::write(&st_over, b"over-base").unwrap();
    writer_over
        .publish(
            0,
            &st_over,
            CheckpointFacts {
                start_ms: over_start,
                end_ms: over_end,
                event_offset_ms: over_start,
                audio_offset_ms: None,
            },
            crate::MediaFacts {
                duration_ms: 500,
                decoded_video_frames: 15,
                has_audio: false,
                width: None,
                height: None,
                codec_name: None,
                avg_frame_rate: None,
                r_frame_rate: None,
                color: None,
            },
        )
        .unwrap();
    assert_eq!(
        read_manifest(over_max_dir.path())
            .unwrap()
            .checkpoints
            .len(),
        1
    );

    // 2. Reader refusals match exact base words when no pause entry exists.
    let assert_corrupt = |lines: &[String], expected: &str| {
        let d = tempdir().unwrap();
        std::fs::write(
            d.path().join(MANIFEST_FILE),
            format!("{}\n", lines.join("\n")),
        )
        .unwrap();
        let err = read_manifest(d.path()).unwrap_err();
        assert!(
            matches!(err, crate::ManifestError::Corrupt(ref detail) if detail == expected),
            "expected {expected:?}, got {err:?}"
        );
    };
    let start_line = serde_json::to_string(&crate::journal::Entry::Start(CaptureStart::new(
        "base-err", 15_000,
    )))
    .unwrap();
    let mut bad_schema = CaptureStart::new("base-err", 15_000);
    bad_schema.schema = "shellx-cut/record-checkpoints/2".into();
    assert_corrupt(
        &[serde_json::to_string(&crate::journal::Entry::Start(bad_schema)).unwrap()],
        "invalid or duplicate start",
    );
    assert_corrupt(
        &[start_line.clone(), start_line.clone()],
        "invalid or duplicate start",
    );
    assert_corrupt(
        &[
            start_line.clone(),
            r#"{"kind":"open","sequence":0,"staging":"bad.open.mp4","start_ms":0}"#.into(),
        ],
        "invalid open checkpoint",
    );
    assert_corrupt(
        &[
            start_line.clone(),
            r#"{"kind":"open","sequence":1,"staging":".checkpoint-000001.open.mp4","start_ms":0}"#
                .into(),
        ],
        "stale or duplicate open checkpoint",
    );
    assert_corrupt(
        &[
            start_line.clone(),
            r#"{"kind":"open","sequence":0,"staging":".checkpoint-000000.open.mp4","start_ms":0}"#
                .into(),
            r#"{"kind":"checkpoint","sequence":0,"file":"wrong/path.mp4","bytes":1,"sha256":"a","start_ms":0,"end_ms":100,"event_offset_ms":0}"#
                .into(),
        ],
        "invalid checkpoint sequence/path",
    );
    assert_corrupt(
        &[
            start_line.clone(),
            r#"{"kind":"receipt","state":"complete","recovered_segments":0,"lost_tail_ms":1,"lost_tail_lower_bound_ms":0,"lost_tail_upper_bound_ms":0,"source":"source.mp4","note":"x"}"#
                .into(),
        ],
        "duplicate or premature receipt",
    );
    assert_corrupt(&[], "missing start entry");

    // 3. Writer refusals match exact base words when no pause entry exists.
    let mut bad_begin = CaptureStart::new("bad", 0);
    bad_begin.schema = "shellx-cut/record-checkpoints/1".into();
    assert_eq!(
        ManifestOwner::begin(tempdir().unwrap().path(), bad_begin)
            .err()
            .unwrap()
            .to_string(),
        "checkpoint input is invalid: capture id, interval and output cadence must be valid"
    );
    let wdir = tempdir().unwrap();
    let mut w = ManifestOwner::begin(wdir.path(), CaptureStart::new("w-guard", 15_000)).unwrap();
    let st0 = w.begin_segment(0, 0).unwrap();
    std::fs::write(&st0, b"x").unwrap();
    assert_eq!(
        w.begin_segment(1, 100).unwrap_err().to_string(),
        "checkpoint input is invalid: previous checkpoint is still open or unpublished"
    );
    assert_eq!(
        w.publish(
            0,
            &st0,
            CheckpointFacts {
                start_ms: 100,
                end_ms: 100,
                event_offset_ms: 100,
                audio_offset_ms: None,
            },
            crate::MediaFacts {
                duration_ms: 100,
                decoded_video_frames: 1,
                has_audio: false,
                width: None,
                height: None,
                codec_name: None,
                avg_frame_rate: None,
                r_frame_rate: None,
                color: None,
            },
        )
        .unwrap_err()
        .to_string(),
        "checkpoint input is invalid: checkpoint facts or sequence are invalid"
    );
    assert_eq!(
        w.publish_held_tail(
            0,
            &st0,
            CheckpointFacts {
                start_ms: 0,
                end_ms: 100,
                event_offset_ms: 0,
                audio_offset_ms: None,
            },
            crate::MediaFacts {
                duration_ms: 100,
                decoded_video_frames: 1,
                has_audio: false,
                width: None,
                height: None,
                codec_name: None,
                avg_frame_rate: None,
                r_frame_rate: None,
                color: None,
            },
        )
        .unwrap_err()
        .to_string(),
        "checkpoint input is invalid: held tail needs an earlier checkpoint"
    );
    w.publish(
        0,
        &st0,
        CheckpointFacts {
            start_ms: 0,
            end_ms: 100,
            event_offset_ms: 0,
            audio_offset_ms: None,
        },
        crate::MediaFacts {
            duration_ms: 100,
            decoded_video_frames: 1,
            has_audio: false,
            width: None,
            height: None,
            codec_name: None,
            avg_frame_rate: None,
            r_frame_rate: None,
            color: None,
        },
    )
    .unwrap();
    assert_eq!(
        w.begin_segment(2, 100).unwrap_err().to_string(),
        "checkpoint input is invalid: segment sequence is not contiguous"
    );
    assert_eq!(
        w.publish_receipt(crate::RecoveryReceipt {
            state: crate::RecoveryState::Complete,
            recovered_segments: 0,
            lost_tail_ms: Some(0),
            lost_tail_lower_bound_ms: 0,
            lost_tail_upper_bound_ms: Some(0),
            audio_first_packet_offset_ms: None,
            source: Some("source.mp4".into()),
            note: "bad".into(),
        })
        .unwrap_err()
        .to_string(),
        "checkpoint input is invalid: recovery receipt is inconsistent with the capture journal"
    );
    w.publish_receipt(crate::RecoveryReceipt {
        state: crate::RecoveryState::Complete,
        recovered_segments: 1,
        lost_tail_ms: Some(0),
        lost_tail_lower_bound_ms: 0,
        lost_tail_upper_bound_ms: Some(0),
        audio_first_packet_offset_ms: None,
        source: Some("source.mp4".into()),
        note: "ok".into(),
    })
    .unwrap();
    assert_eq!(
        w.begin_segment(1, 100).unwrap_err().to_string(),
        "checkpoint input is invalid: capture already completed"
    );
}

#[test]
fn real_ffmpeg_three_parts_two_pauses_give_exact_frames_and_colors_with_zero_notes() {
    let dir = tempdir().unwrap();
    let mut start = CaptureStart::new("three-two", 15_000);
    start.output_cadence = Some(FrameRate::new(30, 1).unwrap());
    let mut owner = ManifestOwner::begin(dir.path(), start).unwrap();
    publish_sparse(&mut owner, 0, "red", &[0, 500, 1_500], 0, 2_000);
    owner.pause_start(2_000).unwrap();
    owner.pause_end(12_000).unwrap();
    publish_sparse(&mut owner, 1, "lime", &[0, 500, 1_500], 12_000, 14_000);
    owner.pause_start(14_000).unwrap();
    owner.pause_end(24_000).unwrap();
    publish_sparse(&mut owner, 2, "blue", &[0, 500, 1_500], 24_000, 26_000);

    let segments = read_manifest(dir.path()).unwrap().checkpoints;
    let stitched =
        stitch_complete_with_media(dir.path(), &segments, "ffmpeg", "ffprobe", "source.mp4")
            .unwrap();
    assert!(stitched.notes.is_empty(), "{:?}", stitched.notes);
    assert_eq!(stitched.media.decoded_video_frames, 180);
    assert!(stitched.media.duration_ms.abs_diff(6_000) <= 34);
    assert_eq!(dominant(color_at(&stitched.path, 1_000)), 0);
    assert_eq!(dominant(color_at(&stitched.path, 3_000)), 1);
    assert_eq!(dominant(color_at(&stitched.path, 5_000)), 2);
}

#[test]
fn real_ffmpeg_pause_at_edge_middle_14950_close_together_and_as_last_event() {
    // 1. Pause across 15s part edge + at 14.95s, plus two close pauses, plus trailing pause.
    let dir = tempdir().unwrap();
    let mut start = CaptureStart::new("edges", 15_000);
    start.output_cadence = Some(FrameRate::new(30, 1).unwrap());
    let mut owner = ManifestOwner::begin(dir.path(), start).unwrap();
    // Part 0 ends at 14.95 s, pause crosses 15.00 s edge until 25.05 s.
    publish_sparse(&mut owner, 0, "red", &[0, 5_000, 14_000], 0, 14_950);
    owner.pause_start(14_950).unwrap();
    owner.pause_end(25_050).unwrap();
    // Part 1 in the middle, then two pauses only 300 ms apart.
    publish_sparse(&mut owner, 1, "lime", &[0, 500], 25_050, 26_050);
    owner.pause_start(26_050).unwrap();
    owner.pause_end(31_050).unwrap();
    publish_sparse(&mut owner, 2, "blue", &[0, 100], 31_050, 31_350);
    owner.pause_start(31_350).unwrap();
    owner.pause_end(36_350).unwrap();
    publish_sparse(&mut owner, 3, "red", &[0, 500], 36_350, 37_350);
    // Pause as the last event (unclosed, Stop/death while paused).
    owner.pause_start(37_350).unwrap();

    // Recorded time: 14_950 + 1_000 + 300 + 1_000 = 17_250 ms -> 518 frames at 30 fps.
    let segments = read_manifest(dir.path()).unwrap().checkpoints;
    let stitched =
        stitch_complete_with_media(dir.path(), &segments, "ffmpeg", "ffprobe", "source.mp4")
            .unwrap();
    assert!(stitched.notes.is_empty(), "{:?}", stitched.notes);
    assert_eq!(stitched.media.decoded_video_frames, 518);
    assert!(stitched.media.duration_ms.abs_diff(17_250) <= 34);
    assert_eq!(dominant(color_at(&stitched.path, 14_500)), 0);
    assert_eq!(dominant(color_at(&stitched.path, 15_200)), 1);
    assert_eq!(dominant(color_at(&stitched.path, 16_050)), 2);
    assert_eq!(dominant(color_at(&stitched.path, 16_600)), 0);
}

#[test]
fn real_ffmpeg_post_resume_gap_holds_last_pre_pause_picture_and_missing_part_reports_note() {
    let dir = tempdir().unwrap();
    let mut start = CaptureStart::new("resume-gap", 15_000);
    start.output_cadence = Some(FrameRate::new(30, 1).unwrap());
    let mut owner = ManifestOwner::begin(dir.path(), start).unwrap();
    // Part 0 ends at 1_500, real pre-pause gap 1_500..2_000 (500ms), pause 2_000..12_000,
    // Resume at 12_000, first picture after Resume at 12_800 (800ms post-resume gap).
    publish_sparse(&mut owner, 0, "red", &[0, 500, 1_200], 0, 1_500);
    owner.pause_start(2_000).unwrap();
    owner.pause_end(12_000).unwrap();
    publish_sparse(&mut owner, 1, "lime", &[0, 500, 1_500], 12_800, 14_800);

    let segments = read_manifest(dir.path()).unwrap().checkpoints;
    // Recorded total = 1_500 + 500 + 800 + 2_000 = 4_800 ms -> 144 frames.
    let stitched =
        stitch_complete_with_media(dir.path(), &segments, "ffmpeg", "ffprobe", "source.mp4")
            .unwrap();
    assert!(stitched.notes.is_empty(), "{:?}", stitched.notes);
    assert_eq!(stitched.media.decoded_video_frames, 144);
    assert!(stitched.media.duration_ms.abs_diff(4_800) <= 34);
    // During pre-pause gap (1.7s) and post-resume gap before first frame (2.4s),
    // the last pre-pause picture (red) is held. After 2.8s, lime appears.
    assert_eq!(dominant(color_at(&stitched.path, 1_700)), 0);
    assert_eq!(dominant(color_at(&stitched.path, 2_400)), 0);
    assert_eq!(dominant(color_at(&stitched.path, 3_500)), 1);

    // When a part after a pause fails to encode, a fixed note describes the saved picture.
    let (ffmpeg, _) = logging_ffmpeg(dir.path(), Some("segment-000001.mp4"));
    let with_missing =
        stitch_complete_with_media(dir.path(), &segments, &ffmpeg, "ffprobe", "missing.mp4")
            .unwrap();
    assert!(with_missing.media.duration_ms < stitched.media.duration_ms);
    assert!(
        with_missing
            .notes
            .iter()
            .any(|note| note == "One screen part could not be read back, so the preceding picture is shown for that time."),
        "{:?}",
        with_missing.notes
    );
    assert!(
        with_missing
            .notes
            .iter()
            .any(|note| note == "The saved video's duration differs from the recorded screen time."),
        "{:?}",
        with_missing.notes
    );
}

#[test]
fn real_ffmpeg_prepared_parts_across_pauses_are_reused_with_zero_stop_reencodes() {
    let dir = tempdir().unwrap();
    let own = dir.path().join("own");
    std::fs::create_dir(&own).unwrap();
    let mut start = CaptureStart::new("prep-pause", 15_000);
    start.output_cadence = Some(FrameRate::new(30, 1).unwrap());
    let mut owner = ManifestOwner::begin(&own, start).unwrap();

    // Part 0 -> Pause 1 -> Part 1 (with 150ms post-resume gap) -> Pause 2 -> Part 2 -> Stop while paused.
    publish_sparse(&mut owner, 0, "red", &[0, 500, 1_500], 0, 2_000);
    owner.pause_start(2_000).unwrap();
    owner.pause_end(12_000).unwrap();
    publish_sparse(&mut owner, 1, "lime", &[0, 500, 1_500], 12_150, 14_150);
    // Prepare part 0 once part 1's first frame arrives (12_150).
    let published_0 = read_manifest(&own).unwrap().checkpoints;
    let (ffmpeg, log) = logging_ffmpeg(dir.path(), None);
    prepare_cfr_segment(&own, &published_0, 0, Some(12_150), &ffmpeg, "ffprobe").unwrap();

    owner.pause_start(14_150).unwrap();
    owner.pause_end(24_150).unwrap();
    publish_sparse(&mut owner, 2, "blue", &[0, 500, 1_500], 24_150, 26_150);
    let published_1 = read_manifest(&own).unwrap().checkpoints;
    prepare_cfr_segment(&own, &published_1, 1, Some(24_150), &ffmpeg, "ffprobe").unwrap();

    // Stop while paused on part 2: prepare part 2 with next_start_ms = None.
    owner.pause_start(26_150).unwrap();
    let segments = read_manifest(&own).unwrap().checkpoints;
    prepare_cfr_segment(&own, &segments, 2, None, &ffmpeg, "ffprobe").unwrap();

    // Verify 3 encoder runs happened during preparation, and clear log before Stop.
    let prep_encodes = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter(|line| line.contains("tpad="))
        .count();
    assert_eq!(prep_encodes, 3);
    std::fs::write(&log, "").unwrap();

    // At Stop: 0 encoder runs (all 3 parts reused), only 1 concat -c copy run!
    let stitched =
        stitch_complete_with_media(&own, &segments, &ffmpeg, "ffprobe", "source.mp4").unwrap();
    let stop_lines: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let stop_encodes = stop_lines
        .iter()
        .filter(|line| line.contains("tpad="))
        .count();
    assert_eq!(
        stop_encodes, 0,
        "Stop must reuse all prepared parts: {stop_lines:?}"
    );
    assert_eq!(
        stop_lines.len(),
        1,
        "only the final -c copy concat runs: {stop_lines:?}"
    );
    assert!(stop_lines[0].contains("-f concat") && stop_lines[0].contains("-c copy"));
    assert!(stitched.notes.is_empty(), "{:?}", stitched.notes);
    assert_eq!(stitched.media.decoded_video_frames, 185);
    assert!(stitched.media.duration_ms.abs_diff(6_150) <= 34);
    assert_eq!(dominant(color_at(&stitched.path, 2_050)), 0);
    assert_eq!(dominant(color_at(&stitched.path, 3_000)), 1);
    assert_eq!(dominant(color_at(&stitched.path, 5_000)), 2);
}

#[test]
fn real_ffmpeg_drain_overrun_before_pause_reuses_prepared_part_with_zero_stop_reencodes() {
    let dir = tempdir().unwrap();
    let own = dir.path().join("own");
    std::fs::create_dir(&own).unwrap();
    let mut start = CaptureStart::new("drain-pause", 15_000);
    start.output_cadence = Some(FrameRate::new(30, 1).unwrap());
    let mut owner = ManifestOwner::begin(&own, start).unwrap();

    // Reader's exact numbers (Finding #6): segment 0 measured 0..7_033 ms while its
    // 25 fps MP4 drained to 7_160 ms (179 frames, +127 ms <= 200 ms tolerance),
    // followed immediately by pause [7_033, 15_000] and resumed segment 1 at 15_000.
    let st0 = owner.begin_segment(0, 0).unwrap();
    assert!(Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=red:s=64x36:r=25",
            "-frames:v",
            "179",
            "-c:v",
            "libx264",
            "-bf",
            "0",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&st0)
        .status()
        .unwrap()
        .success());
    let media0 = verify_media("ffmpeg", "ffprobe", &st0).unwrap();
    assert_eq!(media0.duration_ms, 7_160);
    owner
        .publish(
            0,
            &st0,
            CheckpointFacts {
                start_ms: 0,
                end_ms: 7_033,
                event_offset_ms: 0,
                audio_offset_ms: None,
            },
            media0,
        )
        .unwrap();
    owner.pause_start(7_033).unwrap();
    owner.pause_end(15_000).unwrap();
    publish_sparse(&mut owner, 1, "lime", &[0, 500, 1_500], 15_000, 17_000);

    let manifest = read_manifest(&own).unwrap();
    let segments = manifest.checkpoints.clone();
    let media: Vec<_> = segments
        .iter()
        .map(|seg| seg.media.clone().unwrap())
        .collect();
    let plans =
        crate::stitch::plan::plan_segments_with_pauses(&segments, &media, manifest.pause_spans())
            .unwrap();
    assert_eq!(plans[0].start_ms, 0);
    assert_eq!(plans[0].end_ms, 7_033);
    assert_eq!(plans[0].hold_ms, 0);
    assert_eq!(plans[0].target_ms(), 7_033);

    let (ffmpeg, log) = logging_ffmpeg(dir.path(), None);
    prepare_cfr_segment(&own, &segments, 0, Some(15_000), &ffmpeg, "ffprobe").unwrap();
    prepare_cfr_segment(&own, &segments, 1, None, &ffmpeg, "ffprobe").unwrap();
    let prep_encodes = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter(|line| line.contains("tpad="))
        .count();
    assert_eq!(prep_encodes, 2);
    std::fs::write(&log, "").unwrap();

    // Stop MUST reuse both prepared parts (0 encodes, only 1 concat -c copy).
    let stitched =
        stitch_complete_with_media(&own, &segments, &ffmpeg, "ffprobe", "source.mp4").unwrap();
    let stop_lines: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let stop_encodes = stop_lines
        .iter()
        .filter(|line| line.contains("tpad="))
        .count();
    assert_eq!(
        stop_encodes, 0,
        "Stop must reuse prepared drain-overrun part across pause: {stop_lines:?}"
    );
    assert_eq!(stop_lines.len(), 1, "{stop_lines:?}");
    assert!(stitched.notes.is_empty(), "{:?}", stitched.notes);
    assert_eq!(stitched.media.decoded_video_frames, 271); // (7_033 + 2_000) * 30 / 1000 = 271

    // Calling stitch_complete_with_media on the existing source.mp4 also passes existing_matches.
    let reused =
        stitch_complete_with_media(&own, &segments, &ffmpeg, "ffprobe", "source.mp4").unwrap();
    assert!(reused.notes.is_empty(), "{:?}", reused.notes);
}

#[path = "stitch_origin_tests.rs"]
mod origin_tests;
