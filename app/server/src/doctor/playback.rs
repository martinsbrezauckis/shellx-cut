//! Linux preview uses the webview's GStreamer software decoders. Probe these
//! independently of both FFmpeg and the recorder's capture-only plugin list.

use super::{run_doctor_command, Card, CardStatus};
use serde_json::json;
use std::ffi::{c_char, c_int, c_void, CStr, OsStr};
use std::process::Command;
use std::ptr::null_mut;
use std::time::Duration;

const PROBE_ARG: &str = "--cut-private-playback-probe";
const PLUGINS: &str = "coreelements:libav:openh264:faad:fdkaac:mpg123:opus:vpx:aom:dav1d:rsdav1d";
const DECODERS: [(&str, &[&CStr]); 6] = [
    ("H.264", &[c"avdec_h264", c"openh264dec"]),
    ("AAC", &[c"avdec_aac", c"faad", c"fdkaacdec"]),
    ("MP3", &[c"mpg123audiodec", c"avdec_mp3", c"avdec_mp3float"]),
    ("Opus", &[c"opusdec", c"avdec_opus"]),
    ("VP9", &[c"vp9dec", c"avdec_vp9"]),
    (
        "AV1",
        &[c"av1dec", c"dav1ddec", c"rsdav1ddec", c"avdec_av1"],
    ),
];
type Availability = [bool; DECODERS.len()];

fn available(mut loads: impl FnMut(&CStr) -> bool) -> Availability {
    DECODERS.map(|(_, names)| names.iter().copied().any(&mut loads))
}

/// Only the disposable child initializes GStreamer. Constructing an element
/// verifies it can actually load, without playing media or opening devices.
fn probe_child() -> Option<Availability> {
    unsafe extern "C" {
        fn gst_init_check(
            argc: *mut c_int,
            argv: *mut *mut *mut c_char,
            error: *mut *mut c_void,
        ) -> c_int;
        fn gst_element_factory_make(factory: *const c_char, name: *const c_char) -> *mut c_void;
        fn gst_object_unref(object: *mut c_void);
    }
    // SAFETY: all three optional parameters may be null.
    if unsafe { gst_init_check(null_mut(), null_mut(), null_mut()) } == 0 {
        return None;
    }
    let loads = |factory: &CStr| {
        // SAFETY: initialized above, factory is NUL terminated, name is optional.
        let element = unsafe { gst_element_factory_make(factory.as_ptr(), std::ptr::null()) };
        if element.is_null() {
            return false;
        }
        // SAFETY: release the one reference just returned by the factory.
        unsafe { gst_object_unref(element) };
        true
    };
    // A broken registry or scanner cannot establish any decoder's absence.
    loads(c"fakesink").then(|| available(loads))
}

pub(crate) fn run_if_requested() {
    if std::env::args_os().nth(1).as_deref() == Some(OsStr::new(PROBE_ARG))
        && std::env::args_os().nth(2).is_none()
    {
        let Some(result) = probe_child() else {
            std::process::exit(1);
        };
        use std::io::Write;
        let mut stdout = std::io::stdout().lock();
        let written = writeln!(stdout, "{}", json!(result)).and_then(|_| stdout.flush());
        std::process::exit(if written.is_ok() { 0 } else { 1 });
    }
}

fn probe() -> Option<Availability> {
    // The Rust unit test runner has no cutd private-command entrypoint.
    if cfg!(test) {
        return None;
    }
    let dir = tempfile::tempdir().ok()?;
    let registry = dir.path().join("playback.bin");
    let mut command = Command::new(std::env::current_exe().ok()?);
    command
        .arg(PROBE_ARG)
        .env("GST_PLUGIN_LOADING_WHITELIST", PLUGINS)
        .env("GST_REGISTRY", &registry)
        .env("GST_REGISTRY_1_0", &registry);
    let output = run_doctor_command(
        &mut command,
        Duration::from_secs(15),
        "check playback decoders",
    )
    .ok()?;
    if !output.status.success() || output.stdout.len() > 128 {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

fn package_hint(missing: &[&str], os_release: &str) -> String {
    let id = os_release
        .lines()
        .find_map(|line| line.strip_prefix("ID="))
        .unwrap_or_default()
        .trim_matches(['"', '\'']);
    let mut packages = Vec::new();
    for codec in missing {
        let package = match (id, *codec) {
            ("fedora", "H.264") => "gstreamer1-plugin-openh264",
            ("fedora", "AAC" | "AV1") => "gstreamer1-plugins-bad-free",
            ("fedora", "MP3" | "VP9") => "gstreamer1-plugins-good",
            ("fedora", "Opus") => "gstreamer1-plugins-base",
            ("debian" | "ubuntu", "H.264" | "AAC" | "AV1") => "gstreamer1.0-plugins-bad",
            ("debian" | "ubuntu", "MP3" | "VP9") => "gstreamer1.0-plugins-good",
            ("debian" | "ubuntu", "Opus") => "gstreamer1.0-plugins-base",
            _ => "your distribution's GStreamer playback plugins",
        };
        if !packages.contains(&package) {
            packages.push(package);
        }
    }
    format!("Install {} and restart ShellX Cut.", packages.join(", "))
}

fn playback_card(result: Option<Availability>, os_release: &str) -> Card {
    let mut card = Card {
        id: "playback".into(),
        kind: "tool".into(),
        status: CardStatus::Unknown,
        source: None,
        version: None,
        hint: None,
        details: json!({}),
    };
    let Some(result) = result else {
        card.hint = Some("Could not check playback decoders. Choose Check again.".into());
        return card;
    };
    let missing: Vec<_> = DECODERS
        .iter()
        .zip(result)
        .filter_map(|((codec, _), found)| (!found).then_some(*codec))
        .collect();
    card.details = json!({"missing_decoders": missing});
    if missing.is_empty() {
        card.status = CardStatus::Ok;
    } else {
        card.status = CardStatus::Degraded;
        card.hint = Some(format!(
            "Missing software decoders for {} playback. {}",
            missing.join(", "),
            package_hint(&missing, os_release)
        ));
    }
    card
}

pub(super) fn card() -> Card {
    let os_release = std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
        .unwrap_or_default();
    playback_card(probe(), &os_release)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(names: &[&CStr], os: &str) -> Card {
        playback_card(Some(available(|name| names.contains(&name))), os)
    }

    #[test]
    fn lean_installs_name_only_the_missing_playback_decoders() {
        let fedora = installed(&[c"opusdec"], "ID=fedora");
        assert_eq!(fedora.status, CardStatus::Degraded);
        assert_eq!(
            fedora.details["missing_decoders"],
            json!(["H.264", "AAC", "MP3", "VP9", "AV1"])
        );
        let hint = fedora.hint.unwrap();
        assert!(hint.contains("H.264, AAC, MP3, VP9, AV1"));
        assert!(hint.contains("gstreamer1-plugin-openh264"));
        assert!(hint.contains("gstreamer1-plugins-bad-free"));
        assert_eq!(hint.matches("gstreamer1-plugins-good").count(), 1);
        assert!(!hint.contains("Opus"));
        for os in ["ID=\"ubuntu\"", "ID=debian"] {
            let card = installed(&[c"opusdec", c"vp9dec", c"mpg123audiodec"], os);
            assert_eq!(
                card.details["missing_decoders"],
                json!(["H.264", "AAC", "AV1"])
            );
            let hint = card.hint.unwrap();
            assert!(hint.contains("H.264, AAC, AV1"));
            assert!(hint.contains("gstreamer1.0-plugins-bad"));
            assert!(!hint.contains("plugins-good"));
        }
    }

    #[test]
    fn alternatives_do_not_require_a_specific_decoder_or_recording_encoder() {
        for names in [
            [
                c"openh264dec",
                c"faad",
                c"mpg123audiodec",
                c"opusdec",
                c"vp9dec",
                c"av1dec",
            ],
            [
                c"avdec_h264",
                c"avdec_aac",
                c"avdec_mp3float",
                c"avdec_opus",
                c"avdec_vp9",
                c"dav1ddec",
            ],
        ] {
            let card = installed(&names, "");
            assert_eq!(card.status, CardStatus::Ok);
            assert!(card.hint.is_none());
            assert_eq!(card.details["missing_decoders"], json!([]));
        }
    }

    #[test]
    fn partial_repair_changes_the_report_even_while_degraded() {
        let mut before = crate::doctor::scan_minimal();
        before.cards.push(installed(&[c"opusdec"], "ID=fedora"));
        let mut after = before.clone();
        after.cards[0] = installed(&[c"opusdec", c"vp9dec", c"mpg123audiodec"], "ID=fedora");
        assert_eq!(before.cards[0].status, after.cards[0].status);
        assert!(!before.same_capabilities(&after));
        assert!(!after.cards[0]
            .hint
            .as_ref()
            .unwrap()
            .contains("plugins-good"));
    }

    #[test]
    fn failed_probe_never_advises_installation() {
        let card = playback_card(None, "ID=fedora");
        assert_eq!(card.status, CardStatus::Unknown);
        assert!(card.details.get("missing_decoders").is_none());
        assert!(!card.hint.unwrap().contains("Install"));
    }
}
