//! Passive Linux screen readiness in a bounded child; engine GStreamer stays untouched.

use std::path::Path;
use std::process::Command;

use super::Card;
use crate::doctor_process::{gstreamer_output, GstreamerProbeFailure};

const PROBE_ARG: &str = "--cut-private-gstreamer-probe";
const WIRE_PREFIX: &str = "SXC_GST_PROBE:";
const PLUGIN_WHITELIST: &str =
    "coreelements:videoconvertscale:videoconvert:videoscale:videorate:x264:isomp4:multifile:pipewire";
#[cfg(test)]
const RECORD_ELEMENTS: [&str; 3] = ["x264enc", "mp4mux", "splitmuxsink"];

#[derive(Clone, Debug, Eq, PartialEq)]
struct Probe {
    missing: Option<String>,
    version: (u32, u32, u32),
}

fn package_hint(element: &str) -> &'static str {
    match element {
        "x264enc" => "gstreamer1.0-plugins-ugly (Debian/Ubuntu) or gstreamer1-plugins-ugly from RPM Fusion (Fedora)",
        "mp4mux" | "splitmuxsink" => {
            "gstreamer1.0-plugins-good (Debian/Ubuntu) or gstreamer1-plugins-good (Fedora)"
        }
        _ => "the GStreamer core or base plugins package for this distribution",
    }
}

/// The exact native check Start uses, run only inside the disposable child.
fn runtime_probe() -> Probe {
    let mut major = 0;
    let mut minor = 0;
    let mut micro = 0;
    // SAFETY: the C function writes three valid stack integers.
    unsafe {
        crate::linux_gst_native::sxc_linux_gst_version(&mut major, &mut minor, &mut micro);
    }
    Probe {
        missing: crate::linux_gst_capture::missing_plugin(true).map(str::to_owned),
        version: (major, minor, micro),
    }
}

fn runtime_probe_answer() -> String {
    let probe = runtime_probe();
    format!(
        "{WIRE_PREFIX}{}",
        serde_json::json!({
            "version": [probe.version.0, probe.version.1, probe.version.2],
            "missing": probe.missing,
        })
    )
}

fn parse_answer(output: &[u8]) -> Option<Probe> {
    if output.len() > 4096 {
        return None;
    }
    let output = std::str::from_utf8(output).ok()?;
    let mut lines = output.lines().filter(|line| line.contains(WIRE_PREFIX));
    let body = lines.next()?.strip_prefix(WIRE_PREFIX)?;
    if lines.next().is_some() {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let version = value.get("version")?.as_array()?;
    if version.len() != 3 {
        return None;
    }
    let num = |index: usize| u32::try_from(version[index].as_u64()?).ok();
    let missing = match value.get("missing")? {
        serde_json::Value::Null => None,
        serde_json::Value::String(name) => {
            const NAMES: [&str; 12] = [
                "GStreamer initialization",
                "pipewiresrc",
                "videoconvert",
                "tee",
                "queue",
                "x264enc",
                "mp4mux",
                "splitmuxsink",
                "videorate",
                "videoscale",
                "capsfilter",
                "fakesink",
            ];
            if !NAMES.contains(&name.as_str()) {
                return None;
            }
            Some(name.clone())
        }
        _ => return None,
    };
    Some(Probe {
        missing,
        version: (num(0)?, num(1)?, num(2)?),
    })
}

/// Called by cutd before normal CLI parsing. The child has its own registry and
/// inherited plugin search paths; this function never runs in normal cutd.
pub(super) fn run_if_requested() {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(PROBE_ARG))
        || std::env::args_os().nth(2).is_some()
    {
        return;
    }
    use std::io::Write;
    let answer = runtime_probe_answer();
    let mut stdout = std::io::stdout().lock();
    let written = stdout
        .write_all(answer.as_bytes())
        .and_then(|_| stdout.write_all(b"\n"))
        .and_then(|_| stdout.flush());
    std::process::exit(if written.is_ok() { 0 } else { 1 });
}

fn child_command() -> Option<Command> {
    let mut command = Command::new(std::env::current_exe().ok()?);
    #[cfg(not(test))]
    command.arg(PROBE_ARG);
    #[cfg(test)]
    command
        .args([
            "--exact",
            "doctor::doctor_gstreamer::tests::doctor_uses_loaded_libraries_without_gst_tools",
            "--ignored",
            "--nocapture",
        ])
        .env("SXC_GST_DOCTOR_PROBE_CHILD", "1");
    Some(command)
}

fn restrict_plugins(command: &mut Command, registry: &Path) {
    command
        .env("GST_PLUGIN_LOADING_WHITELIST", PLUGIN_WHITELIST)
        .env("GST_REGISTRY", registry)
        .env("GST_REGISTRY_1_0", registry);
}

fn passive_probe() -> Result<Probe, GstreamerProbeFailure> {
    // The registry and whitelist belong only to the child. No process-wide env
    // mutation occurs in the multithreaded engine. Search-path precedence stays
    // as configured by GStreamer for this release.
    let private_registry = tempfile::tempdir().map_err(|_| GstreamerProbeFailure::Unavailable)?;
    let registry = private_registry
        .path()
        .join("doctor-gstreamer-registry.bin");
    let mut command = child_command().ok_or(GstreamerProbeFailure::Unavailable)?;
    restrict_plugins(&mut command, &registry);
    let output = gstreamer_output(&mut command)?;
    if !output.status.success() {
        return Err(GstreamerProbeFailure::Unavailable);
    }
    parse_answer(&output.stdout).ok_or(GstreamerProbeFailure::Unavailable)
}

pub(super) fn card() -> Card {
    let (status, detail) = match passive_probe() {
        Err(GstreamerProbeFailure::TimedOut) => (
            "degraded",
            "Checking screen recording took too long. Try again.".to_string(),
        ),
        result => decide(result.ok()),
    };
    Card::new("gstreamer", "tool", status, detail)
}

fn decide(probe: Option<Probe>) -> (&'static str, String) {
    let Some(probe) = probe else {
        return (
            "degraded",
            "Screen recording libraries could not be checked. Try Check again or restart ShellX Cut.".to_string(),
        );
    };
    if probe.missing.as_deref() == Some("GStreamer initialization") {
        return (
            "missing",
            "Screen recording cannot start because its video libraries could not load. Reinstall ShellX Cut or repair the system video libraries.".to_string(),
        );
    }
    let (major, minor, micro) = probe.version;
    if !crate::gst_version::is_supported(major, minor) {
        return (
            "degraded",
            crate::gst_version::too_old_sentence(major, minor, micro),
        );
    }
    match probe.missing.as_deref() {
        None => (
            "ok",
            "GStreamer libraries and the screen recording plugins are ready".to_string(),
        ),
        Some("pipewiresrc") => (
            "degraded",
            "gst present but pipewiresrc missing or could not load — install gstreamer1.0-pipewire"
                .to_string(),
        ),
        Some(element) => (
            "degraded",
            format!(
                "GStreamer element {element} is missing or could not load — install {}",
                package_hint(element)
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Native rig: linked libraries and every recording element are present,
    // while no GStreamer command-line tool can be found through PATH.
    #[test]
    #[ignore]
    fn doctor_uses_loaded_libraries_without_gst_tools() {
        const OUTER: &str = "SXC_GST_DOCTOR_NO_TOOLS_OUTER";
        const PROBE: &str = "SXC_GST_DOCTOR_PROBE_CHILD";
        if std::env::var_os(PROBE).is_some() {
            let answer = runtime_probe_answer();
            let probe = parse_answer(answer.as_bytes()).expect("child probe answer");
            assert_eq!(
                probe.missing, None,
                "the native rig needs every GStreamer capture element"
            );
            assert!(crate::gst_version::is_supported(
                probe.version.0,
                probe.version.1
            ));
            println!("\n{answer}");
            return;
        }
        if std::env::var_os(OUTER).is_some() {
            unsafe extern "C" {
                fn gst_is_initialized() -> libc::c_int;
            }
            // SAFETY: this reads GStreamer's process-wide initialization flag.
            assert_eq!(
                unsafe { gst_is_initialized() },
                0,
                "fresh Doctor process was already initialized"
            );
            let card = card();
            // SAFETY: a routine Doctor must leave GStreamer uninitialized here.
            assert_eq!(
                unsafe { gst_is_initialized() },
                0,
                "Doctor initialized GStreamer in its parent"
            );
            assert_eq!(card.status, "ok", "{}", card.detail);
            assert!(card.detail.contains("GStreamer"), "{}", card.detail);
            return;
        }
        let empty_path = tempfile::tempdir().expect("empty PATH directory");
        let mut command = Command::new(std::env::current_exe().expect("test binary"));
        command
            .args([
                "--exact",
                "doctor::doctor_gstreamer::tests::doctor_uses_loaded_libraries_without_gst_tools",
                "--ignored",
                "--nocapture",
            ])
            .env(OUTER, "1")
            .env("PATH", empty_path.path());
        let control = cut_media::ffmpeg::OwnedProcessControl::bounded(
            std::time::Duration::from_secs(30),
            || false,
        );
        let output = cut_media::ffmpeg::run_owned_command(
            &mut command,
            &control,
            "test GStreamer Doctor without command-line tools",
        )
        .expect("run isolated Doctor test within 30 seconds");
        assert!(
            output.status.success(),
            "Doctor with no GStreamer tools failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn a_gstreamer_older_than_the_minimum_is_named_with_its_version() {
        let (status, detail) = decide(Some(Probe {
            missing: None,
            version: (1, 22, 6),
        }));
        assert_eq!(status, "degraded");
        assert!(detail.contains("GStreamer 1.22.6 is too old") && detail.contains("1.24"));
        let (status, _) = decide(Some(Probe {
            missing: None,
            version: (1, 24, 2),
        }));
        assert_eq!(status, "ok");
    }

    #[test]
    fn gstreamer_doctor_commands_override_inherited_plugin_whitelist() {
        let mut command = child_command().expect("test probe command");
        let registry = Path::new("/private/doctor-registry.bin");
        restrict_plugins(&mut command, registry);
        for (key, expected) in [
            ("GST_PLUGIN_LOADING_WHITELIST", "coreelements:videoconvertscale:videoconvert:videoscale:videorate:x264:isomp4:multifile:pipewire"),
            ("GST_REGISTRY", "/private/doctor-registry.bin"),
            ("GST_REGISTRY_1_0", "/private/doctor-registry.bin"),
        ] {
            let actual = command
                .get_envs()
                .find(|(name, _)| *name == key)
                .and_then(|(_, value)| value);
            assert_eq!(actual, Some(std::ffi::OsStr::new(expected)));
        }
    }

    #[test]
    fn missing_recording_element_is_named_with_its_package() {
        assert!(package_hint("x264enc").contains("gstreamer1.0-plugins-ugly"));
        assert!(package_hint("x264enc").contains("RPM Fusion"));
        assert!(package_hint("mp4mux").contains("plugins-good"));
        for element in RECORD_ELEMENTS {
            assert!(crate::linux_gst_capture::REQUIRED_ELEMENTS.contains(&element));
        }
        let (status, detail) = decide(Some(Probe {
            missing: Some("x264enc".into()),
            version: (1, 24, 2),
        }));
        assert_eq!(status, "degraded");
        assert!(detail.contains("x264enc"));
    }
}
