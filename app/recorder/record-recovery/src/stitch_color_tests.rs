//! The colours of a stitched take when a colour probe fails or hangs.
//!
//! Every comparison is made on decoded pixels (CIEDE2000 below 3) against the
//! colours the fixture started from. The untagged fixtures hold samples in the
//! matrix this machine's capture policy says an unnamed screen capture holds
//! (`ColorFacts::capture_matrix`): on Windows BT.709 above 720x576 and BT.601
//! up to it, on macOS BT.709, on Linux BT.601.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use cut_media::video_color::{ColorFacts, Matrix, EXACT_SCALE, PROBE_FIELDS};
use tempfile::tempdir;

use crate::{verify_media, CaptureStart, CheckpointFacts, ManifestOwner};

/// Three patches side by side; BT.601 read as BT.709 (or the reverse) moves the
/// first and second far beyond the bound.
pub(crate) const PATCHES: [[u8; 3]; 3] = [[0, 191, 0], [224, 172, 105], [0, 0, 191]];
pub(crate) const HD: (u32, u32) = (1920, 1080);
pub(crate) const SMALL: (u32, u32) = (636, 360);

pub(crate) fn policy_matrix((width, height): (u32, u32)) -> Matrix {
    ColorFacts {
        width: width.into(),
        height: height.into(),
        ..ColorFacts::default()
    }
    .capture_matrix()
}

/// One 600 ms checkpoint of the three patches, its samples in `matrix`. With
/// `tag` the file names that matrix; without it the file names no colour facts.
fn publish_patches(
    owner: &mut ManifestOwner,
    sequence: u64,
    size: (u32, u32),
    matrix: Matrix,
    tag: bool,
) {
    let start_ms = sequence * 650;
    let staging = owner.begin_segment(sequence, start_ms).unwrap();
    let (width, height) = size;
    let mut command = Command::new("ffmpeg");
    command.args(["-v", "error", "-y"]);
    for [r, g, b] in PATCHES {
        command.args(["-f", "lavfi", "-i"]).arg(format!(
            "color=c=0x{r:02x}{g:02x}{b:02x}:s={}x{height}:r=25",
            width / 3
        ));
    }
    let named = match (tag, matrix) {
        (false, _) => "unknown",
        (true, Matrix::Bt601) => "smpte170m",
        (true, _) => "bt709",
    };
    command
        .arg("-filter_complex")
        .arg(format!(
            "[0]format=rgb24[a];[1]format=rgb24[b];[2]format=rgb24[c];[a][b][c]hstack=3,\
             scale=out_color_matrix={}:out_range=tv:{EXACT_SCALE},format=yuv420p,\
             setparams=colorspace={named}:color_primaries=unknown:color_trc=unknown[v]",
            matrix.scale_name()
        ))
        .args(["-map", "[v]", "-frames:v", "15", "-c:v", "libx264"])
        .args(["-preset", "ultrafast", "-qp", "0", "-bf", "0"])
        .arg(&staging);
    assert!(command.status().unwrap().success());
    let facts = probe_facts(&staging);
    assert_eq!(
        facts.matrix.as_deref(),
        tag.then_some(named),
        "fixture tags: {facts:?}"
    );
    let media = verify_media("ffmpeg", "ffprobe", &staging).unwrap();
    owner
        .publish(
            sequence,
            &staging,
            CheckpointFacts {
                start_ms,
                end_ms: start_ms + 600,
                event_offset_ms: start_ms,
                audio_offset_ms: None,
            },
            media,
        )
        .unwrap();
}

pub(crate) fn take(root: &Path, parts: u64, size: (u32, u32), matrix: Matrix, tag: bool) {
    let mut owner = ManifestOwner::begin(root, CaptureStart::new("cap-colour", 600)).unwrap();
    for sequence in 0..parts {
        publish_patches(&mut owner, sequence, size, matrix, tag);
    }
}

/// A capture folder as it arrives from elsewhere: the same files at a path this
/// engine never published to, so none of them is trusted.
pub(crate) fn received_copy(own: &Path, target: &Path) {
    std::fs::create_dir_all(target.join("checkpoints")).unwrap();
    let manifest = crate::read_manifest(own).unwrap();
    std::fs::copy(
        own.join(crate::MANIFEST_FILE),
        target.join(crate::MANIFEST_FILE),
    )
    .unwrap();
    for checkpoint in &manifest.checkpoints {
        std::fs::copy(own.join(&checkpoint.file), target.join(&checkpoint.file)).unwrap();
    }
}

/// Rewrite the `color` fact of every journal checkpoint: `None` removes it (a
/// journal from before the fact was recorded).
pub(crate) fn set_journal_color(root: &Path, color: Option<serde_json::Value>) {
    let path = root.join(crate::MANIFEST_FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    let mut rewritten = String::new();
    for line in text.lines() {
        let mut entry: serde_json::Value = serde_json::from_str(line).unwrap();
        if entry["kind"] == "checkpoint" {
            let media = entry["media"].as_object_mut().unwrap();
            match &color {
                Some(color) => media.insert("color".into(), color.clone()),
                None => media.remove("color"),
            };
        }
        rewritten.push_str(&entry.to_string());
        rewritten.push('\n');
    }
    std::fs::write(path, rewritten).unwrap();
}

/// An ffprobe that misbehaves for some calls and notes every such call.
/// `colour` selects only a stand-alone colour probe of one stream; `all`
/// selects every call.
struct FaultyProbe {
    program: String,
    calls: PathBuf,
}

impl FaultyProbe {
    fn new(dir: &Path, which: &str, hang: bool) -> Self {
        let name = format!("probe-{which}-{}", if hang { "hang" } else { "fail" });
        let source = dir.join(format!("{}.rs", name.replace('-', "_")));
        let program = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        let calls = dir.join(format!("{name}.calls"));
        let selected = match which {
            "colour" => "joined.contains(\"-select_streams\") && joined.contains(\"color_space\")",
            "all" => "true",
            other => panic!("unknown selection {other}"),
        };
        let action = if hang {
            "std::thread::sleep(std::time::Duration::from_secs(600));"
        } else {
            ""
        };
        std::fs::write(
            &source,
            format!(
                r#"use std::io::Write;
fn main() {{
    let args: Vec<String> = std::env::args().skip(1).collect();
    let joined = args.join(" ");
    if {selected} {{
        let mut log = std::fs::OpenOptions::new().create(true).append(true)
            .open({calls:?}).unwrap();
        writeln!(log, "call").unwrap();
        drop(log);
        {action}
        std::process::exit(1);
    }}
    let status = std::process::Command::new("ffprobe").args(&args).status().unwrap();
    std::process::exit(status.code().unwrap_or(1));
}}
"#
            ),
        )
        .unwrap();
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let compiled = Command::new(rustc)
            .arg("--edition=2021")
            .arg(&source)
            .arg("-o")
            .arg(&program)
            .output()
            .expect("start rustc for the ffprobe stand-in");
        assert!(
            compiled.status.success(),
            "compile ffprobe stand-in: {}",
            String::from_utf8_lossy(&compiled.stderr)
        );
        Self {
            program: program.display().to_string(),
            calls,
        }
    }

    fn calls(&self) -> usize {
        std::fs::read_to_string(&self.calls).map_or(0, |text| text.lines().count())
    }
}

fn probe_facts(path: &Path) -> ColorFacts {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
        .arg(format!("stream={PROBE_FIELDS}"))
        .args(["-of", "json"])
        .arg(path)
        .output()
        .unwrap();
    assert!(out.status.success());
    ColorFacts::from_probe_json(&out.stdout)
}

/// The delivered file names BT.709 limited range and, read that way, shows the
/// colours the capture saw, in every one of its `parts` segments.
pub(crate) fn assert_colours(path: &Path, (width, height): (u32, u32), parts: u64, case: &str) {
    let facts = probe_facts(path);
    assert_eq!(facts.matrix.as_deref(), Some("bt709"), "{case}: {facts:?}");
    assert_eq!(facts.range.as_deref(), Some("tv"), "{case}: {facts:?}");
    for part in 0..parts {
        let at_ms = part * 650 + 300;
        let out = Command::new("ffmpeg")
            .args(["-v", "error", "-ss"])
            .arg(format!("{:.3}", at_ms as f64 / 1000.0))
            .arg("-i")
            .arg(path)
            .args(["-frames:v", "1", "-vf"])
            .arg(format!(
                "scale=in_color_matrix=bt709:in_range=tv:{EXACT_SCALE},format=rgb24"
            ))
            .args(["-f", "rawvideo", "-"])
            .output()
            .unwrap();
        assert_eq!(
            out.stdout.len(),
            width as usize * height as usize * 3,
            "{case}: one frame at {at_ms} ms"
        );
        for (index, expected) in PATCHES.into_iter().enumerate() {
            let x = width / 3 * index as u32 + width / 6;
            let at = ((height / 2 * width + x) * 3) as usize;
            let seen = [out.stdout[at], out.stdout[at + 1], out.stdout[at + 2]];
            let delta = delta_e_2000(lab(expected), lab(seen));
            assert!(
                delta < 3.0,
                "{case}: part {part} patch {expected:?} reads {seen:?}, dE2000 {delta:.2}"
            );
        }
    }
}

/// CIE L*a*b* (D65) of an sRGB pixel.
fn lab(rgb: [u8; 3]) -> [f64; 3] {
    let [r, g, b] = rgb.map(|value| {
        let v = f64::from(value) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    let x = (0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b) / 0.950_47;
    let y = 0.212_672_9 * r + 0.715_152_2 * g + 0.072_175_0 * b;
    let z = (0.019_333_9 * r + 0.119_192_0 * g + 0.950_304_1 * b) / 1.088_83;
    let [fx, fy, fz] = [x, y, z].map(|t| {
        if t > 216.0 / 24_389.0 {
            t.cbrt()
        } else {
            (24_389.0 / 27.0 * t + 16.0) / 116.0
        }
    });
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// CIEDE2000 (Sharma, Wu, Dalal 2005).
fn delta_e_2000([l1, a1, b1]: [f64; 3], [l2, a2, b2]: [f64; 3]) -> f64 {
    let pow7 = |c: f64| c.powi(7) / (c.powi(7) + 25f64.powi(7));
    let c_mean = (a1.hypot(b1) + a2.hypot(b2)) / 2.0;
    let g = 0.5 * (1.0 - pow7(c_mean).sqrt());
    let (a1, a2) = ((1.0 + g) * a1, (1.0 + g) * a2);
    let (c1, c2) = (a1.hypot(b1), a2.hypot(b2));
    let hue = |a: f64, b: f64| b.atan2(a).to_degrees().rem_euclid(360.0);
    let (h1, h2) = (hue(a1, b1), hue(a2, b2));
    let mut dh = h2 - h1;
    let mut h_mean = (h1 + h2) / 2.0;
    if c1 * c2 == 0.0 {
        dh = 0.0;
        h_mean = h1 + h2;
    } else if dh.abs() > 180.0 {
        dh -= 360.0 * dh.signum();
        h_mean += if h1 + h2 < 360.0 { 180.0 } else { -180.0 };
    }
    let d_l = l2 - l1;
    let d_c = c2 - c1;
    let d_h = 2.0 * (c1 * c2).sqrt() * (dh / 2.0).to_radians().sin();
    let l_mean = (l1 + l2) / 2.0;
    let c_mean = (c1 + c2) / 2.0;
    let cos = |degrees: f64| degrees.to_radians().cos();
    let t =
        1.0 - 0.17 * cos(h_mean - 30.0) + 0.24 * cos(2.0 * h_mean) + 0.32 * cos(3.0 * h_mean + 6.0)
            - 0.20 * cos(4.0 * h_mean - 63.0);
    let s_l = 1.0 + 0.015 * (l_mean - 50.0).powi(2) / (20.0 + (l_mean - 50.0).powi(2)).sqrt();
    let s_c = 1.0 + 0.045 * c_mean;
    let s_h = 1.0 + 0.015 * c_mean * t;
    let d_theta = 30.0 * (-((h_mean - 275.0) / 25.0).powi(2)).exp();
    let r_t = -(2.0 * d_theta).to_radians().sin() * 2.0 * pow7(c_mean).sqrt();
    ((d_l / s_l).powi(2)
        + (d_c / s_c).powi(2)
        + (d_h / s_h).powi(2)
        + r_t * (d_c / s_c) * (d_h / s_h))
        .sqrt()
}

#[test]
fn the_colour_difference_formula_matches_a_published_pair() {
    let delta = delta_e_2000([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485]);
    assert!((delta - 2.0425).abs() < 0.000_1, "{delta}");
}

pub(crate) fn stitch(
    root: &Path,
    ffprobe: &str,
) -> Result<crate::StitchedMedia, crate::ManifestError> {
    let checkpoints = crate::read_manifest(root).unwrap().checkpoints;
    crate::stitch_complete_with_media(root, &checkpoints, "ffmpeg", ffprobe, "source.mp4")
}

/// The bytes of everything a retry needs.
pub(crate) fn evidence(root: &Path) -> Vec<Vec<u8>> {
    let manifest = crate::read_manifest(root).unwrap();
    std::iter::once(crate::MANIFEST_FILE.to_string())
        .chain(manifest.checkpoints.into_iter().map(|c| c.file))
        .map(|file| std::fs::read(root.join(file)).unwrap())
        .collect()
}

#[test]
fn an_untagged_take_keeps_its_colours_when_the_colour_probe_fails() {
    for size in [HD, SMALL] {
        for journal in ["as published", "without the colour fact"] {
            let dir = tempdir().unwrap();
            let own = dir.path().join("own");
            take(&own, 1, size, policy_matrix(size), false);
            if journal != "as published" {
                set_journal_color(&own, None);
            }
            let probe = FaultyProbe::new(dir.path(), "colour", false);
            let case = format!("own untagged {size:?}, journal {journal}");
            let stitched = stitch(&own, &probe.program).unwrap();
            assert!(stitched.notes.is_empty(), "{case}: {:?}", stitched.notes);
            assert_colours(&stitched.path, size, 1, &case);
            assert_eq!(probe.calls(), 0, "{case}: no separate colour probe");
        }
    }
}

/// A part made while the recording still ran is read the same way as one made
/// at Stop.
#[test]
fn a_part_prepared_during_the_recording_keeps_the_colours() {
    let dir = tempdir().unwrap();
    let own = dir.path().join("own");
    take(&own, 1, HD, policy_matrix(HD), false);
    let probe = FaultyProbe::new(dir.path(), "colour", false);
    let checkpoints = crate::read_manifest(&own).unwrap().checkpoints;
    crate::prepare_cfr_segment(&own, &checkpoints, 0, None, "ffmpeg", &probe.program).unwrap();
    let stitched = stitch(&own, &probe.program).unwrap();
    assert_colours(&stitched.path, HD, 1, "prepared part");
    assert_eq!(probe.calls(), 0);
}

/// A named matrix wins over the size policy, also when it is the other one.
#[test]
fn a_tagged_take_is_read_by_its_tags_when_the_colour_probe_fails() {
    let other = match policy_matrix(HD) {
        Matrix::Bt709 => Matrix::Bt601,
        _ => Matrix::Bt709,
    };
    let dir = tempdir().unwrap();
    let own = dir.path().join("own");
    take(&own, 1, HD, other, true);
    let probe = FaultyProbe::new(dir.path(), "colour", false);
    let stitched = stitch(&own, &probe.program).unwrap();
    assert_colours(&stitched.path, HD, 1, "own tagged take");
}

#[test]
fn a_received_capture_is_read_by_its_own_bytes_or_kept_for_a_retry() {
    for size in [HD, SMALL] {
        // An untagged file whose sender's journal names the other matrix, and a
        // file tagged with the other matrix whose journal names none: neither
        // journal is evidence of how the picture is to be read.
        let policy = policy_matrix(size);
        let other = match policy {
            Matrix::Bt709 => Matrix::Bt601,
            _ => Matrix::Bt709,
        };
        let named = if other == Matrix::Bt601 {
            "smpte170m"
        } else {
            "bt709"
        };
        for (tagged, claim) in [
            (
                false,
                serde_json::json!({ "pix_fmt": "yuv420p", "range": "tv", "matrix": named }),
            ),
            (
                true,
                serde_json::json!({ "pix_fmt": "yuv420p", "range": "tv" }),
            ),
        ] {
            let dir = tempdir().unwrap();
            let own = dir.path().join("own");
            take(&own, 1, size, if tagged { other } else { policy }, tagged);
            let received = dir.path().join("received");
            received_copy(&own, &received);
            set_journal_color(&received, Some(claim));
            let before = evidence(&received);

            // Verification itself unavailable: nothing is published or changed.
            let outage = FaultyProbe::new(dir.path(), "all", false);
            assert!(stitch(&received, &outage.program).is_err(), "{size:?}");
            assert!(!received.join("source.mp4").exists());
            assert_eq!(evidence(&received), before);

            let probe = FaultyProbe::new(dir.path(), "colour", false);
            let case = format!("received {size:?}, tagged {tagged}");
            let stitched = stitch(&received, &probe.program).unwrap();
            assert!(stitched.notes.is_empty(), "{case}: {:?}", stitched.notes);
            assert_colours(&stitched.path, size, 1, &case);
            assert_eq!(evidence(&received), before);
        }
    }
}

#[test]
fn colour_probes_that_hang_do_not_add_up_over_the_parts_of_a_take() {
    let dir = tempdir().unwrap();
    let own = dir.path().join("own");
    take(&own, 3, SMALL, policy_matrix(SMALL), false);
    let probe = FaultyProbe::new(dir.path(), "colour", true);
    let before = evidence(&own);
    let started = Instant::now();
    let stitched = stitch(&own, &probe.program).unwrap();
    let elapsed = started.elapsed();
    println!("stop with hanging colour probes, 3 parts: {elapsed:?}");
    assert!(elapsed < Duration::from_secs(60), "Stop took {elapsed:?}");
    assert!(stitched.notes.is_empty(), "{:?}", stitched.notes);
    assert_colours(&stitched.path, SMALL, 3, "hanging colour probes");
    assert_eq!(probe.calls(), 0, "no separate colour probe");
    assert_eq!(evidence(&own), before);
}

/// Every probe hanging includes the verification an untrusted checkpoint must
/// pass: the first one that hangs ends the stitch, so the wait is one bound
/// (60 s plus process cleanup) however many parts there are.
#[test]
fn a_received_take_whose_every_probe_hangs_waits_once_and_keeps_every_part() {
    let dir = tempdir().unwrap();
    let own = dir.path().join("own");
    take(&own, 3, SMALL, policy_matrix(SMALL), false);
    let received = dir.path().join("received");
    received_copy(&own, &received);
    let probe = FaultyProbe::new(dir.path(), "all", true);
    let before = evidence(&received);
    let started = Instant::now();
    assert!(stitch(&received, &probe.program).is_err());
    let elapsed = started.elapsed();
    println!("stitch with every probe hanging, 3 parts: {elapsed:?}");
    assert!(
        elapsed < Duration::from_secs(100),
        "the stitch took {elapsed:?}"
    );
    assert_eq!(probe.calls(), 1);
    assert!(!received.join("source.mp4").exists());
    assert_eq!(evidence(&received), before);
}
