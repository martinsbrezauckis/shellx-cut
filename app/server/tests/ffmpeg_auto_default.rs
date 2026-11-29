//! The automatic FFmpeg pick is the engine's own default: an engine started by
//! hand (`cutd serve`, how agents run it) picks the same FFmpeg as one started
//! by the desktop shell, and `system.doctor` says which one and why.
//!
//! The built `cutd` is copied out of the cargo target folder so it behaves like
//! an installed engine. PATH offers a plain FFmpeg first and a hardware-capable
//! one second (stand-ins: the plain one fails every test encode, the other
//! succeeds), so the fixed search order and the automatic pick disagree.

#![cfg(unix)]

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn free_loopback_addr() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().to_string()
}

fn stand_in(dir: &Path, encodes_work: bool) {
    fs::create_dir_all(dir).unwrap();
    let encode = if encodes_work {
        "exit 0"
    } else {
        "echo 'Unknown encoder' >&2; exit 1"
    };
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n  *-version*) echo 'ffmpeg version 9.9-stand-in Copyright (c) the FFmpeg developers'; exit 0;;\n  *-filters*|*-encoders*) exit 0;;\nesac\n{encode}\n"
    );
    for name in ["ffmpeg", "ffprobe"] {
        fs::write(dir.join(name), &script).unwrap();
        fs::set_permissions(dir.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
}

struct Engine {
    child: Child,
    addr: String,
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(
    exe: &Path,
    root: &Path,
    name: &str,
    auto: Option<&str>,
    path: &str,
    software_only: bool,
) -> Engine {
    let home = root.join(name);
    fs::create_dir_all(&home).unwrap();
    let addr = free_loopback_addr();
    let mut command = Command::new(exe);
    command
        .args(["serve", "--headless", "--addr", &addr])
        .env("SHELLX_CUT_HOME", home.join("state"))
        .env("HOME", &home)
        .env("XDG_DATA_HOME", home.join("data"))
        .env("PATH", path)
        .env_remove("SHELLX_CUT_FFMPEG")
        .env_remove("SHELLX_CUT_FFPROBE")
        .env_remove("SHELLX_CUT_FFMPEG_DIR")
        .env_remove("SHELLX_CUT_NO_HWENC")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if software_only {
        command.env("SHELLX_CUT_NO_HWENC", "1");
    }
    match auto {
        Some(value) => command.env("SHELLX_CUT_FFMPEG_AUTO", value),
        None => command.env_remove("SHELLX_CUT_FFMPEG_AUTO"),
    };
    // Overlay-backed Linux filesystems can briefly report ETXTBSY just after
    // the test copies cutd. Retry only that transient error, with a firm bound.
    let mut attempts = 0;
    let child = loop {
        match command.spawn() {
            Ok(child) => break child,
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy && attempts < 40 =>
            {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => panic!("start cutd: {error}"),
        }
    };
    let engine = Engine { child, addr };
    let deadline = Instant::now() + Duration::from_secs(30);
    while TcpStream::connect(&engine.addr).is_err() {
        assert!(Instant::now() < deadline, "{name}: engine did not listen");
        std::thread::sleep(Duration::from_millis(50));
    }
    engine
}

/// `system.doctor {"refresh":true}` → the ffmpeg card's details.
fn doctor_reply(engine: &Engine) -> serde_json::Value {
    let body = r#"{"refresh":true}"#;
    let mut stream = TcpStream::connect(&engine.addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(180)))
        .unwrap();
    write!(
        stream,
        "POST /api/verb/system.doctor HTTP/1.0\r\nHost: {}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{body}",
        engine.addr,
        body.len()
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let json = response.split_once("\r\n\r\n").expect("http body").1;
    let doctor: serde_json::Value = serde_json::from_str(json).expect("doctor json");
    doctor["result"].clone()
}

fn ffmpeg_details(engine: &Engine) -> serde_json::Value {
    doctor_reply(engine)["cards"]
        .as_array()
        .expect("cards")
        .iter()
        .find(|card| card["id"] == "ffmpeg")
        .expect("ffmpeg card")["details"]
        .clone()
}

#[test]
fn a_hand_started_engine_picks_the_same_ffmpeg_as_one_started_by_the_shell() {
    let root = tempfile::tempdir().unwrap();
    let plain = root.path().join("plain");
    let hardware = root.path().join("hardware");
    stand_in(&plain, false);
    stand_in(&hardware, true);
    let path = format!("{}:{}:/usr/bin:/bin", plain.display(), hardware.display());

    // An "installed" engine: the same program outside the cargo target folder.
    let installed = root.path().join("install").join("cutd");
    fs::create_dir_all(installed.parent().unwrap()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_cutd"), &installed).unwrap();

    let by_hand = ffmpeg_details(&start(&installed, root.path(), "hand", None, &path, false));
    let by_shell = ffmpeg_details(&start(
        &installed,
        root.path(),
        "shell",
        Some("1"),
        &path,
        false,
    ));
    eprintln!("hand: {by_hand:#}\nshell: {by_shell:#}");
    assert_eq!(
        by_hand["resolved"], by_shell["resolved"],
        "a hand-started engine must pick the FFmpeg the shell-started one picks"
    );
    assert_ne!(
        by_hand["resolved"],
        serde_json::json!(plain.join("ffmpeg").display().to_string()),
        "the plain build first on PATH must not win over a hardware-capable one"
    );
    assert_eq!(by_hand["selection"]["reason"], "automatic_hardware");
    assert_eq!(by_hand["selection"]["automatic"], "on");
    assert_eq!(by_shell["selection"]["automatic"], "on_by_environment");
    assert!(by_hand["selection"]["found"].as_u64().unwrap() >= 2);
    let text = by_hand["selection"]["text"].as_str().unwrap();
    assert!(text.starts_with("Picked automatically"), "{text}");

    // An explicit opt-out keeps the fixed search order, and says so.
    let off = ffmpeg_details(&start(
        &installed,
        root.path(),
        "off",
        Some("0"),
        &path,
        false,
    ));
    assert_eq!(off["selection"]["reason"], "automatic_off");
    assert_eq!(off["selection"]["automatic"], "off_by_environment");
    assert_ne!(off["resolved"], by_hand["resolved"]);

    // With hardware disabled the automatic choice leaves the search ladder alone.
    let software = ffmpeg_details(&start(
        &installed,
        root.path(),
        "software",
        None,
        &path,
        true,
    ));
    eprintln!(
        "fixed order: {}\nsoftware: {}",
        off["resolved"], software["resolved"]
    );
    assert_eq!(software["resolved"], off["resolved"]);
    // macOS checks Homebrew before PATH, so its first result may be different.
    if !cfg!(target_os = "macos") {
        assert_eq!(
            software["resolved"],
            plain.join("ffmpeg").display().to_string()
        );
    }
    assert_eq!(software["selection"]["reason"], "automatic_no_hardware");

    // A source build (the engine in the cargo target folder) stays deterministic.
    let source = Path::new(env!("CARGO_BIN_EXE_cutd"));
    let dev = ffmpeg_details(&start(source, root.path(), "source", None, &path, false));
    assert_eq!(dev["selection"]["automatic"], "off_source_build");
    assert_eq!(dev["resolved"], off["resolved"]);
}

#[test]
fn downloaded_complete_build_wins_equal_hardware_and_doctor_is_ready() {
    let root = tempfile::tempdir().unwrap();
    let own = root.path().join(if cfg!(target_os = "macos") {
        "owner/Library/Application Support/ShellX Cut/tools/ffmpeg/bin"
    } else {
        "owner/data/shellx-cut/tools/ffmpeg/bin"
    });
    let foreign = root.path().join("foreign");
    let version = if cfg!(target_os = "macos") {
        "9.0.2"
    } else {
        "n9.0.2-39-g7adfbe40dc-20261031"
    };
    // Homebrew ffmpeg-full may be a third candidate on macOS. These fixtures
    // pass every hardware probe, and the own build has all ranked features.
    for (dir, av1) in [(&own, true), (&foreign, false)] {
        fs::create_dir_all(dir).unwrap();
        let av1_line = if av1 { " V..... libsvtav1\n" } else { "" };
        let script = format!("#!/bin/sh\ncase \"$*\" in\n *-version*) echo 'ffmpeg version {version}';;\n *-filters*) printf 'Filters:\n T.. subtitles x\n T.. vidstabtransform x\n T.. zscale x\n T.. hwupload x\n T.. scale_cuda x\n T.. overlay_cuda x\n';;\n *-encoders*) printf 'Encoders:\n V..... h264_nvenc\n V..... libx265\n V..... libvpx-vp9\n{av1_line}';;\n *) exit 0;;\nesac\n");
        for name in ["ffmpeg", "ffprobe"] {
            fs::write(dir.join(name), &script).unwrap();
            fs::set_permissions(dir.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let installed = root.path().join("install/cutd");
    fs::create_dir_all(installed.parent().unwrap()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_cutd"), &installed).unwrap();
    let path = format!("{}:/usr/bin:/bin", foreign.display());
    let reply = doctor_reply(&start(&installed, root.path(), "owner", None, &path, false));
    let card = reply["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "ffmpeg")
        .unwrap();
    eprintln!("download doctor: {card:#}");
    assert_eq!(
        card["details"]["resolved"],
        own.join("ffmpeg").display().to_string()
    );
    assert_eq!(card["details"]["can_export_av1"], true);
    assert_eq!(card["status"], "ok");

    // A deliberate foreign choice remains authoritative, but repeating the
    // already installed pinned download cannot change that choice.
    let preferences = root.path().join("owner/state/preferences");
    fs::create_dir_all(&preferences).unwrap();
    fs::write(
        preferences.join("ffmpeg-override"),
        foreign.join("ffmpeg").display().to_string(),
    )
    .unwrap();
    let manual = doctor_reply(&start(&installed, root.path(), "owner", None, &path, false));
    let card = manual["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "ffmpeg")
        .unwrap();
    eprintln!("manual doctor: {card:#}");
    assert_eq!(card["status"], "degraded");
    assert_eq!(
        card["details"]["resolved"],
        foreign.join("ffmpeg").display().to_string()
    );
    assert_eq!(card["details"]["selection"]["reason"], "chosen");
    assert_eq!(card["details"]["download_would_not_change_selection"], true);
    assert_eq!(
        card["details"]["installed_download"],
        own.join("ffmpeg").display().to_string()
    );
    let requirement = manual["requirements"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "ffmpeg")
        .unwrap();
    assert_eq!(requirement["get"]["button"], "Choose ffmpeg");
    assert_eq!(requirement["get"]["verb"], "system.set_ffmpeg");

    // Version advice also offers Download on an otherwise ready old build.
    // The installed pinned build still makes that action ineffective.
    let foreign_ffmpeg = foreign.join("ffmpeg");
    let old_complete = fs::read_to_string(&foreign_ffmpeg)
        .unwrap()
        .replace(version, "6.1-fixture")
        .replace(
            " V..... libvpx-vp9\n",
            " V..... libvpx-vp9\n V..... libsvtav1\n",
        );
    fs::write(&foreign_ffmpeg, old_complete).unwrap();
    let old = doctor_reply(&start(&installed, root.path(), "owner", None, &path, false));
    let card = old["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "ffmpeg")
        .unwrap();
    eprintln!("old doctor: {card:#}");
    assert_eq!(card["status"], "ok");
    assert_eq!(card["details"]["download_would_not_change_selection"], true);
    assert!(card["details"]["version_advice"]["upgrade"]
        .as_str()
        .unwrap()
        .contains("already installed"));
    let requirement = old["requirements"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "ffmpeg")
        .unwrap();
    assert_eq!(requirement["get"]["button"], "Choose ffmpeg");
}

cut_core::isolate_test_process!();

#[test]
fn ten_bit_only_difference_does_not_change_engine_or_doctor_choice() {
    const CHILD: &str = "CUT_FFMPEG_TEN_BIT_TIE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "ten_bit_only_difference_does_not_change_engine_or_doctor_choice",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("SHELLX_CUT_FFMPEG_AUTO", "1")
            .env_remove("SHELLX_CUT_FFMPEG")
            .env_remove("SHELLX_CUT_FFMPEG_DIR")
            .env_remove("SHELLX_CUT_NO_HWENC")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "child failed: {} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = [false, true].into_iter().enumerate().map(|(i, supports_10)| {
        let path = dir.path().join(format!("ffmpeg-{i}"));
        let ten = if supports_10 { "exit 0" } else { "exit 1" };
        let script = format!(r#"#!/bin/sh
case "$*" in
 *-version*) echo 'ffmpeg version 9.0-fixture'; exit 0;;
 *-filters*) printf 'Filters:\n ... subtitles x\n ... vidstabtransform x\n ... zscale x\n ... hwupload x\n ... scale_cuda x\n ... overlay_cuda x\n'; exit 0;;
 *-encoders*) printf 'Encoders:\n V..... h264_nvenc\n V..... libx265\n V..... libvpx-vp9\n V..... libsvtav1\n'; exit 0;;
 *yuv420p10le*) {ten};;
esac
exit 0
"#);
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }).collect();
    cut_media::toolpath::set_test_ffmpeg_candidates(paths.clone());
    let engine_choice = cut_media::toolpath::ffmpeg();
    let reports: Vec<_> = paths
        .iter()
        .map(|path| cut_media::hwencode::probe_ffmpeg_detailed(path, true))
        .collect();
    assert_eq!(reports[0].enc_10bit, Some((false, false)));
    assert_eq!(reports[1].enc_10bit, Some((true, true)));
    let doctor = cut_media::toolpath::ffmpeg_selection_using(&paths, || {
        reports.into_iter().map(|r| r.caps).collect()
    });
    assert_eq!(engine_choice, paths[0].as_os_str());
    assert_eq!(doctor.program, engine_choice);
}
