struct EditCameraFrame {
    rgb: Vec<u8>,
    jpeg: Vec<u8>,
    ffmpeg_args: Vec<String>,
    project_json: String,
}

fn edit_camera_frame(project: &cut_core::Project, dir: &Path, at: u64) -> EditCameraFrame {
    let (jpeg, ffmpeg_args) = cut_media::render::extract_frame_with_args(
        project,
        &cut_core::edl_from_project(project),
        dir,
        at,
        None,
    )
    .unwrap();
    let path = dir.join("edit-camera-frame.jpg");
    std::fs::write(&path, &jpeg).unwrap();
    let rgb = camera_test_rgb(&path, 0.0);
    let project_json = serde_json::to_string(project).unwrap();
    EditCameraFrame {
        rgb,
        jpeg,
        ffmpeg_args,
        project_json,
    }
}

fn edit_camera_rgb(project: &cut_core::Project, dir: &Path, at: u64) -> Vec<u8> {
    edit_camera_frame(project, dir, at).rgb
}

fn camera_test_cpu_model() -> String {
    if cfg!(windows) {
        std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_else(|_| std::env::consts::ARCH.to_owned())
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("sysctl")
            .args(["-n", "machdep.cpu.brand_string"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| std::env::consts::ARCH.to_owned())
    } else {
        std::fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|text| {
                text.lines()
                    .find_map(|l| l.strip_prefix("model name"))
                    .and_then(|rest| rest.split_once(':'))
                    .map(|(_, val)| val.trim().to_owned())
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| std::env::consts::ARCH.to_owned())
    }
}

/// First line of `<program> -version`, or why it could not be read.
fn camera_test_program_version(program: &std::ffi::OsStr) -> String {
    std::process::Command::new(program)
        .arg("-version")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|text| text.lines().next().map(str::to_owned))
        .unwrap_or_else(|| "unavailable".to_owned())
}

fn camera_test_hash(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))[..16].to_owned()
}

/// Which pixels differ and by how much, in plain counts, so a failure on a
/// machine nobody can log into still says whether it was one stray channel step
/// or a whole area.
fn camera_test_difference_histogram(a: &[u8], b: &[u8]) -> String {
    let mut buckets = [0_usize; 6]; // 0, 1, 2-4, 5-16, 17-64, >64
    for (x, y) in a.iter().zip(b) {
        let d = x.abs_diff(*y);
        let i = match d {
            0 => 0,
            1 => 1,
            2..=4 => 2,
            5..=16 => 3,
            17..=64 => 4,
            _ => 5,
        };
        buckets[i] += 1;
    }
    format!(
        "channel differences: 0={} 1={} 2-4={} 5-16={} 17-64={} >64={}",
        buckets[0], buckets[1], buckets[2], buckets[3], buckets[4], buckets[5]
    )
}

/// Renders the project that `json` describes once more. The point is to tell
/// two causes apart on a machine we cannot reach: the renderer giving a different
/// picture for the SAME project on a second run (then the comparison itself is
/// not stable there), or the two projects really being different pictures (then
/// undo did not restore what was shown before the move).
fn camera_test_rerender(json: &str, dir: &Path, at: u64) -> Result<EditCameraFrame, String> {
    let project: cut_core::Project =
        serde_json::from_str(json).map_err(|e| format!("project not readable again: {e}"))?;
    Ok(edit_camera_frame(&project, dir, at))
}

fn dump_camera_undo_failure(
    before: &EditCameraFrame,
    restored: &EditCameraFrame,
    dir: &Path,
    at: u64,
) -> String {
    let diff = edit_camera_difference(&restored.rgb, &before.rgb);
    let out_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(std::env::temp_dir);
    let pid = std::process::id();
    let before_path = out_dir.join(format!("camera-hand-placement-{pid}-before.jpg"));
    let restored_path = out_dir.join(format!("camera-hand-placement-{pid}-restored.jpg"));
    let report_path = out_dir.join(format!("camera-hand-placement-{pid}-report.txt"));
    let _ = std::fs::write(&before_path, &before.jpeg);
    let _ = std::fs::write(&restored_path, &restored.jpeg);
    // Second opinion, taken only now that the comparison has failed: render both
    // projects again and say what each pair shows.
    let before_again = camera_test_rerender(&before.project_json, dir, at);
    let restored_again = camera_test_rerender(&restored.project_json, dir, at);
    let same = |x: &[u8], y: &[u8]| if x == y { "identical" } else { "DIFFERENT" };
    let mut second_opinion = vec![
        format!(
            "project state before the move and after undo: {}",
            if before.project_json == restored.project_json {
                "identical text".to_owned()
            } else {
                let at_byte = before
                    .project_json
                    .bytes()
                    .zip(restored.project_json.bytes())
                    .position(|(a, b)| a != b)
                    .unwrap_or(before.project_json.len().min(restored.project_json.len()));
                let from = at_byte.saturating_sub(60);
                format!(
                    "DIFFERENT text, first difference at byte {at_byte}: before ...{} / restored ...{}",
                    before.project_json.get(from..(at_byte + 60).min(before.project_json.len())).unwrap_or("?"),
                    restored.project_json.get(from..(at_byte + 60).min(restored.project_json.len())).unwrap_or("?"),
                )
            }
        ),
        format!(
            "picture files: before {} bytes sha {}, restored {} bytes sha {} ({}); decoded pictures sha {} / {}",
            before.jpeg.len(),
            camera_test_hash(&before.jpeg),
            restored.jpeg.len(),
            camera_test_hash(&restored.jpeg),
            same(&before.jpeg, &restored.jpeg),
            camera_test_hash(&before.rgb),
            camera_test_hash(&restored.rgb),
        ),
    ];
    match (&before_again, &restored_again) {
        (Ok(b2), Ok(r2)) => {
            second_opinion.push(format!(
                "same project rendered a second time: before-project {} (picture files {}), restored-project {} (picture files {})",
                same(&b2.rgb, &before.rgb),
                same(&b2.jpeg, &before.jpeg),
                same(&r2.rgb, &restored.rgb),
                same(&r2.jpeg, &restored.jpeg),
            ));
            second_opinion.push(format!(
                "second renders compared with each other: {}; {}",
                same(&b2.rgb, &r2.rgb),
                camera_test_difference_histogram(&r2.rgb, &b2.rgb)
            ));
        }
        (b, r) => second_opinion.push(format!(
            "second render not possible: before {:?}, restored {:?}",
            b.as_ref().err(),
            r.as_ref().err()
        )),
    }
    second_opinion.push(camera_test_difference_histogram(&restored.rgb, &before.rgb));
    let centre = (180 * 640 + 320) * 3;
    second_opinion.push(format!(
        "pixel (320,180) before {:?} restored {:?}; pixel (0,0) before {:?} restored {:?}",
        &before.rgb[centre..centre + 3],
        &restored.rgb[centre..centre + 3],
        &before.rgb[..3],
        &restored.rgb[..3],
    ));
    second_opinion.push(format!(
        "engine ffmpeg: {:?} {}; ffmpeg on PATH (reads the pictures back): {}",
        cut_media::ffmpeg::ffmpeg_bin(),
        camera_test_program_version(&cut_media::ffmpeg::ffmpeg_bin()),
        camera_test_program_version(std::ffi::OsStr::new("ffmpeg")),
    ));
    let full = format!(
        "{diff}\n\
{}\n\
saved frames:\n\
  before_move: {}\n\
  restored: {}\n\
ffmpeg args (before_move): {:?}\n\
ffmpeg args (restored): {:?}\n\
project state (before_move): {}\n\
project state (restored): {}",
        second_opinion.join("\n"),
        before_path.display(),
        restored_path.display(),
        before.ffmpeg_args,
        restored.ffmpeg_args,
        before.project_json,
        restored.project_json,
    );
    let _ = std::fs::write(&report_path, &full);
    full
}
fn edit_camera_bounds(rgb: &[u8]) -> [usize; 4] {
    let mut b = [640, 360, 0, 0];
    for y in 0..360 {
        for x in 0..640 {
            let i = (y * 640 + x) * 3;
            if rgb[i] > 180 && rgb[i + 1] < 60 {
                b[0] = b[0].min(x);
                b[1] = b[1].min(y);
                b[2] = b[2].max(x);
                b[3] = b[3].max(y);
            }
        }
    }
    b
}
fn edit_camera_difference(restored: &[u8], before: &[u8]) -> String {
    let restored_camera = edit_camera_bounds(restored);
    let before_camera = edit_camera_bounds(before);
    let camera = [
        restored_camera[0].min(before_camera[0]),
        restored_camera[1].min(before_camera[1]),
        restored_camera[2].max(before_camera[2]),
        restored_camera[3].max(before_camera[3]),
    ];
    let mut max_channel_diff = 0_u8;
    let mut any_diff_pixels = 0_usize;
    let mut over_4_pixels = 0_usize;
    let mut over_4 = 0_usize;
    let mut over_16 = 0_usize;
    let mut any_bounds = [640, 360, 0, 0];
    let mut bounds = [640, 360, 0, 0];
    let mut restored_sums = [0_u64; 3];
    let mut before_sums = [0_u64; 3];
    let mut inside = (0_u64, 0_u64);
    let mut outside = (0_u64, 0_u64);
    let mut first_pixels = Vec::new();
    let (restored_pixels, _) = restored.as_chunks::<3>();
    let (before_pixels, _) = before.as_chunks::<3>();
    for (pixel, (a, b)) in restored_pixels.iter().zip(before_pixels).enumerate() {
        let x = pixel % 640;
        let y = pixel / 640;
        let in_camera = x >= camera[0] && x <= camera[2] && y >= camera[1] && y <= camera[3];
        let mut differs = false;
        let mut any_diff = false;
        for channel in 0..3 {
            restored_sums[channel] += u64::from(a[channel]);
            before_sums[channel] += u64::from(b[channel]);
            let difference = a[channel].abs_diff(b[channel]);
            max_channel_diff = max_channel_diff.max(difference);
            if difference > 0 {
                any_diff = true;
            }
            if difference > 4 {
                over_4 += 1;
                differs = true;
            }
            if difference > 16 {
                over_16 += 1;
            }
            let region = if in_camera { &mut inside } else { &mut outside };
            region.0 += u64::from(difference);
            region.1 += 1;
        }
        if any_diff {
            any_diff_pixels += 1;
            any_bounds[0] = any_bounds[0].min(x);
            any_bounds[1] = any_bounds[1].min(y);
            any_bounds[2] = any_bounds[2].max(x);
            any_bounds[3] = any_bounds[3].max(y);
        }
        if differs {
            over_4_pixels += 1;
            bounds[0] = bounds[0].min(x);
            bounds[1] = bounds[1].min(y);
            bounds[2] = bounds[2].max(x);
            bounds[3] = bounds[3].max(y);
            if first_pixels.len() < 8 {
                first_pixels.push(format!("({x},{y}) {a:?} -> {b:?}"));
            }
        }
    }
    let diff_size = if bounds[2] >= bounds[0] && bounds[3] >= bounds[1] {
        (bounds[2] - bounds[0] + 1, bounds[3] - bounds[1] + 1)
    } else if any_bounds[2] >= any_bounds[0] && any_bounds[3] >= any_bounds[1] {
        (
            any_bounds[2] - any_bounds[0] + 1,
            any_bounds[3] - any_bounds[1] + 1,
        )
    } else {
        (0, 0)
    };
    let pixels = (640 * 360) as f64;
    let restored_mean = restored_sums.map(|sum| sum as f64 / pixels);
    let before_mean = before_sums.map(|sum| sum as f64 / pixels);
    let region_mean = |(sum, count): (u64, u64)| {
        if count == 0 {
            0.0
        } else {
            sum as f64 / count as f64
        }
    };
    let processors = std::thread::available_parallelism().map_or(0, std::num::NonZeroUsize::get);
    let cpu_model = camera_test_cpu_model();
    let version = std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|text| text.lines().next().map(str::to_owned))
        .unwrap_or_else(|| "unavailable".to_owned());
    format!(
        "undo frame difference (RGB, 640x360):\nmax channel difference: {max_channel_diff}; differing pixels (>0): {any_diff_pixels}, (>4): {over_4_pixels} (channels >4: {over_4}, >16: {over_16})\ndiffering area size: {}x{}; (>4) bounds: {bounds:?}; (>0) bounds: {any_bounds:?}; camera bounds restored: {restored_camera:?}, before: {before_camera:?}\nmean RGB restored: {restored_mean:?}, before: {before_mean:?}\nmean absolute difference inside camera: {:.4}, outside: {:.4}\nfirst differing pixels (restored -> before): {}\ncpu: {cpu_model}; logical processors: {processors}; ffmpeg: {version}",
        diff_size.0,
        diff_size.1,
        region_mean(inside),
        region_mean(outside),
        first_pixels.join("; ")
    )
}
async fn camera_manual_placement_case() {
    fn build(p: &mut record_core::EditPlan, c: &Path) {
        live_camera_plan(p, c, "position");
    }
    let (_root, state, reply) =
        camera_timeline_fixture_with_plan("separate", false, Some(build)).await;
    let clip = reply["camera_clip_id"].as_str().unwrap();
    assert!(dispatch(&state,"edit.keyframe",json!({"clip":clip,"param":"opacity","interp":"hold","points":[{"t_ms":0,"value":1.0},{"t_ms":2500,"value":0.0}]}),test_actor()).await.ok);
    let original = {
        let g = state.project.read().await;
        g.as_ref().unwrap().project.clone()
    };
    let (track, index) = original.find_clip(clip).unwrap();
    let cut_core::Clip::Media(media) = &original.track(track).unwrap().clips[index] else {
        panic!()
    };
    let mut transform = media.transform.clone().unwrap();
    let keys = media.keyframes.clone();
    assert!(keys.iter().any(|k| k.param == cut_core::KfParam::PosX));
    let before_widths = {
        let g = state.project.read().await;
        let s = g.as_ref().unwrap();
        [750, 1750].map(|at| {
            let b = edit_camera_bounds(&edit_camera_rgb(&s.project, &s.dir, at));
            b[2] - b[0] + 1
        })
    };
    transform.scale *= 0.75;
    let mut args = serde_json::to_value(&transform).unwrap();
    args["clip"] = json!(clip);
    assert!(
        dispatch(&state, "edit.transform", args, test_actor())
            .await
            .ok
    );
    let before_move = {
        let g = state.project.read().await;
        let s = g.as_ref().unwrap();
        for (i, at) in [750, 1750].into_iter().enumerate() {
            let b = edit_camera_bounds(&edit_camera_rgb(&s.project, &s.dir, at));
            assert!(
                ((b[2] - b[0] + 1) as f64 - before_widths[i] as f64 * 0.75).abs() <= 8.0,
                "size at {at}: bounds {b:?}, original widths {before_widths:?}"
            );
        }
        edit_camera_frame(&s.project, &s.dir, 1750)
    };
    transform.x = 0.5;
    transform.y = 0.4;
    let mut args = serde_json::to_value(&transform).unwrap();
    args["clip"] = json!(clip);
    assert!(
        dispatch(&state, "edit.transform", args, test_actor())
            .await
            .ok
    );
    {
        let g = state.project.read().await;
        let s = g.as_ref().unwrap();
        let (t, i) = s.project.find_clip(clip).unwrap();
        let cut_core::Clip::Media(m) = &s.project.track(t).unwrap().clips[i] else {
            panic!()
        };
        assert_eq!(
            m.keyframes,
            keys.iter()
                .filter(|k| !matches!(k.param, cut_core::KfParam::PosX | cut_core::KfParam::PosY))
                .cloned()
                .collect::<Vec<_>>()
        );
        let b = edit_camera_bounds(&edit_camera_rgb(&s.project, &s.dir, 1750));
        assert!(
            b[0] >= 315 && b[1] >= 140,
            "manual position must replace recorded movement: {b:?}"
        );
        assert_eq!(
            edit_camera_bounds(&edit_camera_rgb(&s.project, &s.dir, 2750))[0],
            640,
            "visibility key survives hand placement"
        );
    }
    assert!(
        dispatch(&state, "project.undo", json!({}), test_actor())
            .await
            .ok
    );
    {
        let g = state.project.read().await;
        let s = g.as_ref().unwrap();
        let (t, i) = s.project.find_clip(clip).unwrap();
        let cut_core::Clip::Media(m) = &s.project.track(t).unwrap().clips[i] else {
            panic!()
        };
        assert_eq!(m.keyframes, keys);
        let restored = edit_camera_frame(&s.project, &s.dir, 1750);
        assert_eq!(
            edit_camera_bounds(&restored.rgb),
            edit_camera_bounds(&before_move.rgb),
            "camera bounds mismatch after undo:\n{}",
            dump_camera_undo_failure(&before_move, &restored, &s.dir, 1750)
        );
        // Repeated JPEG/source decoding can round a few channels differently.
        // Require identical placement and tight pixel agreement, not byte identity.
        assert!(
            restored
                .rgb
                .iter()
                .zip(&before_move.rgb)
                .all(|(a, b)| a.abs_diff(*b) <= 4),
            "{}",
            dump_camera_undo_failure(&before_move, &restored, &s.dir, 1750)
        );
        let mean = restored
            .rgb
            .iter()
            .zip(&before_move.rgb)
            .map(|(a, b)| a.abs_diff(*b) as f64)
            .sum::<f64>()
            / restored.rgb.len() as f64;
        assert!(
            mean < 0.01,
            "undo mean pixel difference {mean}\n{}",
            dump_camera_undo_failure(&before_move, &restored, &s.dir, 1750)
        );
    }
    assert!(
        dispatch(&state, "project.redo", json!({}), test_actor())
            .await
            .ok
    );
    {
        let g = state.project.read().await;
        let s = g.as_ref().unwrap();
        let b = edit_camera_bounds(&edit_camera_rgb(&s.project, &s.dir, 1750));
        assert!(b[0] >= 315 && b[1] >= 140);
    }
    assert!(
        dispatch(
            &state,
            "screen_record.camera_reset",
            json!({"clip":clip}),
            test_actor()
        )
        .await
        .ok
    );
    {
        let g = state.project.read().await;
        let s = g.as_ref().unwrap();
        let b = edit_camera_bounds(&edit_camera_rgb(&s.project, &s.dir, 1750));
        assert!(b[0] < 40 && b[1] < 40);
    }
    let mut ordinary = original.clone();
    ordinary.recordings.clear();
    cut_core::edit::transform(&mut ordinary, clip, transform).unwrap();
    let (t, i) = ordinary.find_clip(clip).unwrap();
    let cut_core::Clip::Media(m) = &ordinary.track(t).unwrap().clips[i] else {
        panic!()
    };
    assert_eq!(
        m.keyframes, keys,
        "ordinary overlays retain their position keys"
    );
}
async fn camera_split_picture_case() {
    fn build(p: &mut record_core::EditPlan, c: &Path) {
        let log=serde_json::from_value(json!({"version":1,"events":[{"t_ms":10000,"source":"camera","kind":"transform","x":0.04,"y":0.04,"size":0.4}]})).unwrap();
        crate::screen_record_studio::apply_studio_events_to_plan(
            p,
            Some(c.display().to_string()),
            None,
            &log,
        )
        .unwrap();
    }
    let (_root, state, reply) =
        camera_timeline_fixture_duration("separate", false, Some(build), 20000).await;
    let clip = reply["camera_clip_id"].as_str().unwrap();
    let guard = state.project.read().await;
    let store = guard.as_ref().unwrap();
    for ordinary in [false, true] {
        for interp in ["hold", "linear", "ease_in_out_quad"] {
            let mut original = store.project.clone();
            if ordinary {
                original.recordings.clear();
            }
            let (track, index) = original.find_clip(clip).unwrap();
            let track = track.to_owned();
            let cut_core::Clip::Media(m) = &mut original.track_mut(&track).unwrap().clips[index]
            else {
                panic!()
            };
            // Include a late control point so linear/eased cuts cross a segment.
            m.keyframes
                .retain(|k| !matches!(k.param, cut_core::KfParam::PosX | cut_core::KfParam::PosY));
            m.keyframes.push(serde_json::from_value(json!({"param":"pos_x","interp":interp,"points":[{"t_ms":0,"value":0.75},{"t_ms":5000,"value":0.04},{"t_ms":18000,"value":0.5}]})).unwrap());
            m.keyframes.push(serde_json::from_value(json!({"param":"pos_y","interp":"hold","points":[{"t_ms":0,"value":0.6},{"t_ms":5000,"value":0.04}]})).unwrap());
            for at in [12500, 15000] {
                let expected = edit_camera_rgb(&original, &store.dir, at);
                let mut split = original.clone();
                cut_core::edit::split(&mut split, &track, 10000).unwrap();
                let actual = edit_camera_rgb(&split, &store.dir, at);
                let a = edit_camera_bounds(&actual);
                let b = edit_camera_bounds(&expected);
                for i in 0..4 {
                    assert!(
                        a[i].abs_diff(b[i]) <= 2,
                        "ordinary={ordinary}, {interp}: split {a:?}, original {b:?}"
                    );
                }
                let error: f64 = actual
                    .iter()
                    .zip(&expected)
                    .map(|(a, b)| a.abs_diff(*b) as f64)
                    .sum::<f64>()
                    / actual.len() as f64;
                assert!(
                    error < 1.0,
                    "ordinary={ordinary}, {interp}, mean pixel error {error}"
                );
                let mut trimmed = original.clone();
                cut_core::edit::trim(&mut trimmed, clip, Some(10000), None).unwrap();
                let actual = edit_camera_rgb(&trimmed, &store.dir, at - 10000);
                let a = edit_camera_bounds(&actual);
                for i in 0..4 {
                    assert!(
                        a[i].abs_diff(b[i]) <= 2,
                        "trim ordinary={ordinary}, {interp}: {a:?} vs {b:?}"
                    );
                }
            }
        }
    }
}
#[test]
fn camera_split_and_trim_preserve_hold_linear_eased_pixels() {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(camera_split_picture_case())
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn camera_hand_placement_replaces_movement_and_undo_restores_it() {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(camera_manual_placement_case())
        })
        .unwrap()
        .join()
        .unwrap();
}
