use super::*;
use std::path::PathBuf;

#[test]
fn the_automatic_pick_is_on_unless_a_source_build_or_turned_off() {
    use AutomaticPick::*;
    // Installed or copied engine, nothing set: on (the shell no longer has to ask).
    assert_eq!(automatic_pick_for(None, false), On);
    assert_eq!(automatic_pick_for(Some(""), false), On);
    assert_eq!(automatic_pick_for(Some("maybe"), false), On);
    // A source build stays on the deterministic search order.
    assert_eq!(automatic_pick_for(None, true), OffSourceBuild);
    assert_eq!(automatic_pick_for(Some(""), true), OffSourceBuild);
    // The variable decides either way, for any engine.
    for on in ["1", "true", "TRUE", "yes", "on", " On "] {
        assert_eq!(automatic_pick_for(Some(on), true), OnByEnvironment, "{on}");
        assert_eq!(automatic_pick_for(Some(on), false), OnByEnvironment, "{on}");
    }
    for off in ["0", "false", "no", "off", "OFF"] {
        assert_eq!(
            automatic_pick_for(Some(off), false),
            OffByEnvironment,
            "{off}"
        );
    }
    assert!(On.is_on() && OnByEnvironment.is_on());
    assert!(!OffByEnvironment.is_on() && !OffSourceBuild.is_on());
}

fn cargo_target(root: &std::path::Path) -> PathBuf {
    let target = root.join("target");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(
        target.join("CACHEDIR.TAG"),
        format!("{CARGO_CACHEDIR_SIGNATURE}\n# cargo\n"),
    )
    .unwrap();
    target
}

#[test]
fn engines_and_test_binaries_in_a_cargo_target_folder_are_source_builds() {
    let dir = tempfile::tempdir().unwrap();
    let target = cargo_target(dir.path());
    for exe in [
        target.join("debug").join("cutd"),
        target.join("release").join("cutd"),
        target.join("debug").join("deps").join("cut_media-0123abcd"),
        target
            .join("debug")
            .join("build")
            .join("cut-media")
            .join("5268c2ebaf19c7ed")
            .join("out")
            .join("cut_media-5268c2ebaf19c7ed"),
        target
            .join("x86_64-unknown-linux-gnu")
            .join("release")
            .join("cutd"),
    ] {
        assert!(is_cargo_build_exe(&exe), "{}", exe.display());
    }
    // Installed layouts are never source builds, even under a folder named debug
    // without cargo's tag, or beside a planted tag.
    let untagged = dir.path().join("plain").join("debug").join("cutd");
    assert!(!is_cargo_build_exe(&untagged));
    for exe in [
        dir.path().join("usr").join("bin").join("cutd"),
        dir.path().join("ShellX Cut").join("cutd.exe"),
        dir.path()
            .join("ShellX Cut.app")
            .join("Contents")
            .join("MacOS")
            .join("cutd"),
        target.join("cutd"),
        // An `out` folder that is not cargo's build/<package>/<hash>/out.
        target.join("debug").join("out").join("cutd"),
        target
            .join("debug")
            .join("x")
            .join("y")
            .join("out")
            .join("cutd"),
        dir.path()
            .join("usr")
            .join("build")
            .join("p")
            .join("h")
            .join("out")
            .join("cutd"),
    ] {
        assert!(!is_cargo_build_exe(&exe), "{}", exe.display());
    }
}

/// `cargo test` runs this from the target folder, so tests keep the fixed
/// search order unless they opt in.
#[test]
fn this_test_binary_is_a_source_build() {
    let exe = std::env::current_exe().unwrap();
    assert!(is_cargo_build_exe(&exe), "{}", exe.display());
}

#[test]
fn the_reason_shown_is_the_choice_actually_used() {
    let selection = ffmpeg_selection();
    assert_eq!(selection.program, super::super::ffmpeg());
    assert!(!selection.text.is_empty());
    let json = serde_json::to_value(&selection).unwrap();
    assert!(json["reason"].is_string() && json["automatic"].is_string());
    assert!(
        json.get("program").is_none(),
        "the path is already the card's 'resolved'"
    );
}

#[test]
fn every_reason_reads_as_one_plain_sentence() {
    use SelectionReason::*;
    for (reason, automatic, needle) in [
        (Environment, AutomaticPick::On, "SHELLX_CUT_FFMPEG names it"),
        (Chosen, AutomaticPick::On, "system.set_ffmpeg"),
        (
            AutomaticHardware,
            AutomaticPick::On,
            "of the 3 FFmpeg builds",
        ),
        (AutomaticNoHardware, AutomaticPick::On, "none of the 3"),
        (OnlyOneFound, AutomaticPick::On, "only FFmpeg found"),
        (
            AutomaticOff,
            AutomaticPick::OffSourceBuild,
            "SHELLX_CUT_FFMPEG_AUTO=1",
        ),
        (
            AutomaticOff,
            AutomaticPick::OffByEnvironment,
            "SHELLX_CUT_FFMPEG_AUTO turns it off",
        ),
        (NotFound, AutomaticPick::On, "No FFmpeg"),
    ] {
        let text = describe(reason, automatic, 3);
        assert!(text.contains(needle), "{reason:?}: {text}");
        assert!(text.ends_with('.'), "{text}");
    }
    assert!(describe(AutomaticHardware, AutomaticPick::On, 1).contains("the only FFmpeg found"));
}

#[test]
fn equal_hardware_prefers_more_features_then_earlier_candidate() {
    use crate::hwencode::{FfmpegCaps, HwCaps};
    let candidate = |path: &str, libass: bool| FfmpegCaps {
        path: path.into(),
        version: Some("9".into()),
        hw: HwCaps {
            h264: Some("h264_nvenc".into()),
            ..Default::default()
        },
        cuda_filters: true,
        libass,
        vidstab: true,
        zscale: true,
        export_caps: [false; 4],
        diagnosis: Default::default(),
    };
    let full = candidate("own", true);
    let incomplete = candidate("foreign", false);
    for pair in [
        [full.clone(), incomplete.clone()],
        [incomplete.clone(), full.clone()],
    ] {
        assert_eq!(
            super::super::best_candidate(&pair, |_| true).unwrap().path,
            "own"
        );
    }
    let pair = [
        full.clone(),
        FfmpegCaps {
            path: "later".into(),
            ..full
        },
    ];
    assert_eq!(
        super::super::best_candidate(&pair, |_| true).unwrap().path,
        "own"
    );
}

#[test]
fn ranking_prefers_av1_then_search_order_but_never_over_hardware() {
    use crate::hwencode::{best_ffmpeg, FfmpegCaps, HwCaps};
    let candidate = |path: &str, av1: bool, cuda: bool| FfmpegCaps {
        path: path.into(),
        version: Some("9".into()),
        hw: HwCaps {
            h264: Some("h264_nvenc".into()),
            ..Default::default()
        },
        cuda_filters: cuda,
        libass: true,
        vidstab: true,
        zscale: true,
        export_caps: [true, true, av1, true],
        diagnosis: Default::default(),
    };
    let own = candidate("own", true, false);
    let foreign = candidate("foreign", false, false);
    for pair in [
        [own.clone(), foreign.clone()],
        [foreign.clone(), own.clone()],
    ] {
        assert_eq!(best_ffmpeg(&pair).unwrap().path, "own");
    }
    let faster = candidate("faster", false, true);
    assert_eq!(best_ffmpeg(&[own, faster]).unwrap().path, "faster");
}

#[test]
fn ranking_counts_the_same_stabilization_fact_as_the_doctor_card() {
    use crate::hwencode::{best_ffmpeg, FfmpegCaps, HwCaps};
    let detect_only = FfmpegCaps {
        path: "detect".into(),
        version: Some("9".into()),
        hw: HwCaps::default(),
        cuda_filters: false,
        libass: false,
        vidstab: false,
        zscale: false,
        export_caps: [false, false, false, true],
        diagnosis: Default::default(),
    };
    let absent = FfmpegCaps {
        path: "absent".into(),
        export_caps: [false; 4],
        ..detect_only.clone()
    };
    assert_eq!(best_ffmpeg(&[absent, detect_only]).unwrap().path, "detect");
}

#[test]
fn automatic_description_explains_hardware_and_tie_breaks() {
    let text = describe(SelectionReason::AutomaticHardware, AutomaticPick::On, 2);
    assert!(text.contains("highest graphics hardware level"), "{text}");
    assert!(text.contains("more supported features"), "{text}");
    assert!(text.contains("search order"), "{text}");
}

/// Keep each candidate list and the process-wide tool caches in its own child.
#[cfg(unix)]
fn check_ranking(case: &str, test: &str) {
    use crate::toolpath::{self, FfmpegFeature, SelectionReason};
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};
    const CHILD: &str = "CUT_RANKING_FIXTURE";
    let Some(root) = std::env::var_os(CHILD) else {
        let dir = tempfile::tempdir().unwrap();
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("toolpath::selection::tests::{test}"),
                "--nocapture",
            ])
            .env(CHILD, dir.path())
            .env("SHELLX_CUT_FFMPEG_AUTO", "1")
            .env("SHELLX_CUT_FFMPEG_DIR", dir.path())
            .env("SHELLX_CUT_HOME", dir.path().join("state"))
            .env_remove("SHELLX_CUT_FFMPEG")
            .env_remove("SHELLX_CUT_NO_HWENC")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{case}: {} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
        return;
    };
    let root = PathBuf::from(root);
    fs::create_dir(root.join("bin")).unwrap();
    let ladder = root.join("bin/ffmpeg");
    let other = root.join("other");
    let calls = root.join("calls");
    for path in [&ladder, &other] {
        let script = r#"#!/bin/sh
printf '%s %s\n' "$0" "$*" >> "$CUT_RANKING_FIXTURE/calls"
case "$*" in
 *-version*) echo 'ffmpeg version 9.0-fixture';;
 *-filters*) echo 'Filters:'; if [ "$0" = "$CUT_RANKING_FIXTURE/bin/ffmpeg" ]; then echo ' ... zscale x'; fi;;
 *-encoders*) printf 'Encoders:\n V..... h264_videotoolbox\n V..... libsvtav1\n';;
 *testsrc*) if [ "$0" = "$CUT_RANKING_FIXTURE/bin/ffmpeg" ] && [ -f "$CUT_RANKING_FIXTURE/software" ]; then exit 1; fi;;
esac
exit 0
"#;
        fs::write(path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let candidates = match case {
        "single" => vec![ladder.clone()],
        "wider" => vec![other.clone()],
        "multiple" => {
            fs::write(root.join("software"), "").unwrap();
            vec![ladder.clone(), other.clone()]
        }
        _ => unreachable!(),
    };
    toolpath::set_test_ffmpeg_candidates(candidates);
    let expected = if case == "single" { &ladder } else { &other };
    assert_eq!(toolpath::ffmpeg(), expected.as_os_str());
    assert_eq!(toolpath::ffmpeg_for(&[]), expected.as_os_str());
    if case == "single" {
        assert!(
            !calls.exists(),
            "unexpected ranking: {:?}",
            fs::read_to_string(&calls)
        );
        crate::ffmpeg::run_ffmpeg(&[
            "-c:v".into(),
            "libx264".into(),
            "-f".into(),
            "null".into(),
            "-".into(),
        ])
        .unwrap();
        let log = fs::read_to_string(&calls).unwrap();
        assert_eq!(log.lines().count(), 1, "{log}");
        assert!(log.contains("libx264"), "{log}");
    }
    let zscale = [FfmpegFeature::Zscale];
    if case != "wider" {
        assert_eq!(toolpath::ffmpeg_for(&zscale), ladder.as_os_str());
        assert_eq!(
            toolpath::ffmpeg_for_av1(&zscale),
            Some(ladder.clone().into_os_string())
        );
        assert_eq!(
            toolpath::missing_features(&[FfmpegFeature::Libass]),
            [FfmpegFeature::Libass]
        );
        assert!(toolpath::ffmpeg_for_av1(&[FfmpegFeature::Libass]).is_none());
    }
    let first = fs::read_to_string(&calls).unwrap();
    assert_eq!(first.contains("testsrc"), case != "single", "{first}");
    assert_eq!(toolpath::ffmpeg(), expected.as_os_str());
    if case != "wider" {
        assert_eq!(
            toolpath::ffmpeg_for_av1(&zscale).as_deref(),
            Some(ladder.as_os_str())
        );
    }
    assert_eq!(fs::read_to_string(&calls).unwrap(), first);
    let selection = toolpath::ffmpeg_selection();
    assert_eq!(selection.reason, SelectionReason::AutomaticHardware);
    assert_eq!(selection.program, expected.as_os_str());
    let after_report = fs::read_to_string(&calls).unwrap();
    assert!(after_report.contains("h264_videotoolbox"));
    if case == "single" {
        // Add an earlier ladder entry outside the injected candidate list.
        // On refresh the original build now requires a real ranking probe.
        assert!(!toolpath::refresh_media_tools());
        fs::copy(&other, root.join("ffmpeg")).unwrap();
        assert!(toolpath::refresh_media_tools());
        assert_eq!(toolpath::ffmpeg(), ladder.as_os_str());
        let refreshed = fs::read_to_string(&calls).unwrap();
        assert!(
            refreshed[after_report.len()..].contains("testsrc"),
            "{refreshed}"
        );
    }
}

#[cfg(unix)]
#[test]
fn ranking_skips_a_single_ladder_match() {
    check_ranking("single", "ranking_skips_a_single_ladder_match");
}

#[cfg(unix)]
#[test]
fn ranking_keeps_a_single_wider_candidate() {
    check_ranking("wider", "ranking_keeps_a_single_wider_candidate");
}

#[cfg(unix)]
#[test]
fn ranking_keeps_multiple_candidates_and_feature_fallback() {
    check_ranking(
        "multiple",
        "ranking_keeps_multiple_candidates_and_feature_fallback",
    );
}
