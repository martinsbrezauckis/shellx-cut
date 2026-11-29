//! doctor.rs — `system.doctor` environment scan + capability cards.
//!
//! ROLE (the ONE source of truth for "what is present / what is missing")
//!   ShellX Cut leans on heavy, non-bundled runtime deps (ffmpeg/ffprobe, the
//!   Python perception sidecar) and on the user's OWN coding-agent CLI as the
//!   render judge. On a cold machine any of these may be absent. This module
//!   scans the environment ONCE and produces a uniform grid of CAPABILITY CARDS
//!   — the same payload the start wizard, the Settings>Environment panel, and
//!   any agent over REST/MCP read. It is a provider-style capability card: a
//!   normalized {id, kind, status, source?, version?, hint?, details} per
//!   dependency dimension.
//!
//! WHY A VERB, NOT AD-HOC CODE (public contract invariant 1 + the 100%-surface rule)
//!   The scan is dispatched as `system.doctor`; the UI is just a reader. The
//!   result is cached in AppState, recomputed on `refresh:true` or after a
//!   successful `system.fetch_tool` or a `tool_missing` refusal from a verb/job.
//!   A `doctor_updated` WS event fires on
//!   change so the wizard/chip update live without polling.
//!
//! HONESTY + COLD-BOX CONTRACT
//!   - ffmpeg/ffprobe resolution reuses `cut_media::toolpath` (the resolution ladder:
//!     env → beside-exe → app-data → PATH) so the doctor and the engine agree
//!     on ONE ffmpeg. The `tools-doctor.json` file the desktop shell writes
//!     becomes a CACHE of this verb's ffmpeg result, never a parallel truth.
//!   - Judge binary resolution/version display stays in Rust (and Agent Chat
//!     keeps its separate required-help capability probe). Render-judge
//!     admission comes from one bounded bundled-adapter `detect` call with no
//!     model invocation. A CLI can therefore remain visible for agent chat while
//!     its render-review card honestly reports unready or unverified.
//!   - The perception python probe has a SHORT timeout and is best-effort; it
//!     never blocks the verb loop (the verb is a fast cached read; `refresh`
//!     re-probes).
//!
//! Dependencies: std + cut-media (toolpath), cut-perception (sidecar paths),
//! serde_json, chrono. Primary callers: dispatch.rs (system.doctor), main.rs
//! (startup scan), fetch.rs (re-scan after install).

use crate::dispatch::adapter_python::{resolve_adapter_runtime, AdapterRuntime};
use cut_core::CutError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

pub(crate) mod cache;
#[cfg(test)]
mod captions_installation_tests;
pub(crate) mod chosen_ffmpeg;
#[cfg(test)]
mod chosen_ffmpeg_tests;
mod fast_scan;
#[cfg(test)]
mod fast_scan_tests;
mod ffmpeg_version_advice;
#[cfg(test)]
mod ffmpeg_version_tests;
mod judge_admission;
mod premium_matte;
mod service_cards;

/// Card schema version (bumped only on a breaking shape change).
pub const DOCTOR_SCHEMA: &str = "shellx-cut/doctor/1";

/// Normalized status for one capability card (mirrors the provider-lab
/// CapabilityStatus vocabulary, reduced to the three states a dependency can be
/// in from the user's point of view).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CardStatus {
    /// Present and usable.
    Ok,
    /// Absent — the action (download / install / log in) would fix it.
    Missing,
    /// Present but not at full capability (e.g. python without whisper, or low
    /// disk) — usable for some flows, an upgrade unlocks the rest.
    Degraded,
    /// COULD NOT be determined this scan — a probe TIMED OUT or errored, so
    /// neither presence nor absence is confirmed (a cold disk, an antivirus
    /// scan, or a box pinned by a heavy render can starve an 8s probe even when
    /// the tool is perfectly present). The honest middle state for the tri-state
    /// "false-status" class: a probe-miss degrades to "unverified", NEVER to a
    /// confident Ok/Missing. The UI renders it neutrally ("Couldn't verify —
    /// Re-scan") and `essential_ok` does NOT treat it as missing, so a transient
    /// slow probe never auto-pops the first-run wizard. This lifts the chat-auth
    /// tri-state's "unknown" rung (chat_auth_state) up to the card level.
    Unknown,
}

/// Which resolution rung a tool came from (only meaningful for tool cards).
/// Mirrors the cut-media toolpath ladder + the desktop tools-doctor.json
/// "source" string so the three stay in lockstep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CardSource {
    /// Explicit SHELLX_CUT_ env-prefix override (rung 1).
    Env,
    /// A tools dir beside the exe OR the app-data tools dir (rungs 2/3) — the
    /// "we put it there" rung the fetch_tool download populates.
    BundledOrAppdata,
    /// Found on the system PATH (rung 4).
    Path,
    /// Not resolvable at any rung.
    Missing,
}

/// One capability card — the unit the wizard/settings/agents render.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Card {
    /// Stable id, e.g. "ffmpeg", "perception", "judge.codex", "disk".
    pub id: String,
    /// Coarse grouping for the UI: "tool" | "perception" | "judge" | "disk".
    pub kind: String,
    pub status: CardStatus,
    /// Resolution rung (tool cards) — omitted for non-tool cards.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<CardSource>,
    /// Cheap version string when knowable (parsed from `<tool> --version`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Actionable hint when status != ok (what to run / which sub unlocks it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// Kind-specific extra facts (resolved path, perception tier, free bytes,
    /// legacy flag, what-each-tier-unlocks, …). Free-form by design — the UI
    /// renders the ones it knows, agents read whatever they need.
    pub details: Value,
}

/// The full doctor report — the cached, agent-readable env snapshot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorReport {
    pub schema: String,
    /// RFC3339 timestamp of the scan.
    pub scanned_at: String,
    pub os: String,
    pub arch: String,
    pub app_version: String,
    /// Fixed system/build facts; computed without enumerating or opening devices.
    /// Absent when deserializing an older engine's report, never inferred as false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub availability: Option<crate::screen_record::system_availability::SystemAvailability>,
    /// The server bind address (e.g. "127.0.0.1:6166"), so an agent reading the
    /// card knows where this cutd is. Filled by the caller (main.rs has it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub addr: Option<String>,
    pub cards: Vec<Card>,
    /// Convenience gate for the UI: true when the ESSENTIAL deps (ffmpeg) are
    /// ok. The first-run wizard surfaces when this is false.
    pub essential_ok: bool,
}

impl DoctorReport {
    /// Two reports are "the same" for change-detection purposes when their card
    /// statuses+sources+versions match (ignoring the scanned_at timestamp).
    /// Used to decide whether to emit `doctor_updated`.
    pub fn same_capabilities(&self, other: &DoctorReport) -> bool {
        if self.availability != other.availability || self.cards.len() != other.cards.len() {
            return false;
        }
        self.cards.iter().zip(&other.cards).all(|(a, b)| {
            a.id == b.id
                && a.status == b.status
                && a.source == b.source
                && a.version == b.version
                && a.details.get("installation") == b.details.get("installation")
        })
    }
}

// ---------------------------------------------------------------------------
// Version probing — bounded, never hangs the scan
// ---------------------------------------------------------------------------

/// Outcome of a bounded probe exec, distinguishing a CONFIRMED absence from an
/// UNVERIFIED miss — the structural core of tri-state readiness. `version_line` (the
/// common case) collapses this back to `Option`, but the ESSENTIAL-tool (ffmpeg)
/// and matte-premium-CUDA paths read the full outcome so a slow probe degrades to
/// `CardStatus::Unknown` instead of a confident `Missing`/`Ok`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ProbeOutcome {
    /// The process ran to completion. `String` is the first non-empty banner
    /// line (empty when the tool printed nothing). A CONFIRMED present+runnable.
    Ran(String),
    /// Spawn FAILED (ENOENT / not executable) — a CONFIRMED absence. The ONLY
    /// outcome that may legitimately read as `Missing`: the binary genuinely is
    /// not there. A slow/wedged-but-present binary never lands here.
    NotFound,
    /// Spawned but TIMED OUT, or errored mid-wait — UNVERIFIED. The binary may
    /// well be present, just slow this scan; never collapse it to Missing/Ok.
    Timeout,
}

/// Doctor checks are foreground work, but each still owns its whole process
/// tree. This keeps a wedged CLI or a helper it spawned from leaking past the
/// diagnostic timeout while preserving the doctor's non-interactive policy.
fn run_doctor_command(
    command: &mut Command,
    timeout: Duration,
    context: &str,
) -> Result<Output, CutError> {
    let control = cut_media::ffmpeg::OwnedProcessControl::bounded(timeout, || false);
    cut_media::ffmpeg::run_owned_command(command, &control, context)
}

fn looks_like_missing_program(error: &CutError) -> bool {
    // The media engine reports a missing ffmpeg/ffprobe as `tool_missing`
    // (cut_media's spawn catch-all); that is a confirmed absence, never a
    // timeout. Other programs keep the OS wording.
    if error.code == cut_core::error_codes::TOOL_MISSING {
        return true;
    }
    let cause = error.cause.to_ascii_lowercase();
    cause.contains("no such file") || cause.contains("not found") || cause.contains("os error 2")
}

/// Run `<prog> <args…>` bounded by `timeout`, classifying the result into the
/// three `ProbeOutcome`s. stdin is closed (a prompt-on-stdin can never block) and
/// a wedged child is killed on overrun — the scan can never hang. `prog` may be a
/// full path (resolved tool) or a bare name (PATH lookup); a bare name that does
/// not resolve fails the spawn ⇒ `NotFound`.
fn probe_exec(prog: &std::ffi::OsStr, args: &[&str], timeout: Duration) -> ProbeOutcome {
    // Spawn detached from our stdio; we poll it on a loop we can abandon if it
    // overruns (Command has no built-in timeout in std).
    let owned_args: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
    let mut command = match crate::gen::agent_std_command(Path::new(prog), &owned_args) {
        Ok(command) => command,
        Err(_) => return ProbeOutcome::NotFound,
    };
    probe_command(&mut command, timeout, "doctor version probe")
}

/// Classify an already-configured Doctor command. Python callers must apply the
/// shared native-runtime policy before calling this helper.
fn probe_command(command: &mut Command, timeout: Duration, context: &str) -> ProbeOutcome {
    let out = match run_doctor_command(command, timeout, context) {
        Ok(output) => output,
        Err(error) if looks_like_missing_program(&error) => return ProbeOutcome::NotFound,
        // A timeout or a post-spawn ownership failure is not a confirmed absence.
        Err(_) => return ProbeOutcome::Timeout,
    };
    let text = if !out.stdout.is_empty() {
        String::from_utf8_lossy(&out.stdout).into_owned()
    } else {
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string();
    ProbeOutcome::Ran(line)
}

/// Run `<prog> <args...>`, returning the FIRST non-empty banner line — the common
/// "is it runnable + what version" probe. A thin `Option` view over `probe_exec`:
/// any non-`Ran`(non-empty) outcome is `None`. Callers that must tell a TIMEOUT
/// from a real absence read `probe_exec` (or `probe_command` after configuring
/// a native Python command) directly. Bounded; never hangs. `prog` may be a full
/// path or a bare name.
fn version_line(prog: &std::ffi::OsStr, args: &[&str], timeout: Duration) -> Option<String> {
    match probe_exec(prog, args, timeout) {
        ProbeOutcome::Ran(line) if !line.is_empty() => Some(line),
        _ => None,
    }
}

/// Create one disposable provider-child directory beneath Runner's isolated
/// attempt temporary root.  A selected provider receives this directory for all
/// three platform temp locators; the application itself remains isolated.
fn admitted_provider_temporary_directory() -> Result<tempfile::TempDir, String> {
    let root = ["TMPDIR", "TEMP", "TMP"]
        .iter()
        .filter_map(|name| std::env::var_os(name).map(PathBuf::from))
        .find(|path| path.is_absolute() && path.is_dir())
        .ok_or_else(|| {
            "admitted Doctor provider requires an absolute Runner temporary directory".to_string()
        })?;
    tempfile::Builder::new()
        .prefix("cutd-doctor-provider-")
        .tempdir_in(root)
        .map_err(|error| {
            format!("could not create admitted Doctor provider temporary directory: {error}")
        })
}

/// Run a Doctor probe through the provider command selected for this child. It
/// carries the explicit entrypoint and admitted environment, so a visible
/// process-PATH discovery never substitutes for an enrolled provider route.
fn provider_command_output(
    provider: &crate::gen::ProviderChildCommand,
    args: &[String],
    timeout: Duration,
    context: &str,
) -> Option<(bool, String)> {
    let temporary_directory = if provider.admitted_environment().is_some() {
        Some(admitted_provider_temporary_directory().ok()?)
    } else {
        None
    };
    let mut command = provider.std_command(args).ok()?;
    if let Some(directory) = &temporary_directory {
        provider
            .apply_admitted_std_environment(&mut command, directory.path())
            .ok()?;
    }
    let output = run_doctor_command(&mut command, timeout, context).ok()?;
    let text = if !output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stdout).into_owned()
    } else {
        String::from_utf8_lossy(&output.stderr).into_owned()
    };
    Some((output.status.success(), text))
}

fn provider_version_line(
    provider: &crate::gen::ProviderChildCommand,
    args: &[&str],
    timeout: Duration,
) -> Option<String> {
    let arguments: Vec<String> = args
        .iter()
        .map(|argument| (*argument).to_string())
        .collect();
    let (_success, text) =
        provider_command_output(provider, &arguments, timeout, "doctor version probe")?;
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(String::from)
}

fn successful_provider_command_output(
    provider: &crate::gen::ProviderChildCommand,
    args: &[String],
    timeout: Duration,
) -> Option<String> {
    let (success, text) =
        provider_command_output(provider, args, timeout, "doctor capability probe")?;
    (success && !text.trim().is_empty()).then_some(text)
}

/// Probe whether a runnable ffmpeg has the OPTIONAL filters three ShellX Cut features
/// need: caption burn-in (libass → `subtitles`/`ass`), stabilize (libvidstab →
/// `vidstabdetect`/`vidstabtransform`) and color-managed render (libzimg → `zscale`).
/// These come from build-time flags (`--enable-libass` / `--enable-libvidstab` /
/// `--enable-libzimg`); a core build omits them — e.g. Homebrew's plain `ffmpeg`
/// dropped all three in 8.x (they moved to `ffmpeg-full`), so a Mac user who ran our
/// own "brew install ffmpeg" advice gets a working-but-incapable binary and those
/// renders fail with a cryptic "No such filter" (captions/stabilize) or an exit-8
/// "No such filter: 'zscale'" (a rec2020/color-managed render). Returns
/// `(libass, libvidstab, zscale)`; `None` if the probe could not run. Cheap: one
/// bounded `ffmpeg -filters` execution.
fn ffmpeg_filter_caps(prog: &std::ffi::OsStr) -> Option<(bool, bool, bool)> {
    let mut command = Command::new(prog);
    command.args(["-hide_banner", "-filters"]);
    let out = run_doctor_command(
        &mut command,
        Duration::from_secs(8),
        "inspect ffmpeg filters",
    )
    .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // The same parser the per-candidate scan uses (both FFmpeg 8 and 9 layouts).
    let has = |name: &str| cut_media::hwencode::filter_listing_has(&text, name);
    let libass = has("subtitles") || has("ass");
    let libvidstab = has("vidstabtransform") || has("vidstabdetect");
    let zscale = has("zscale");
    Some((libass, libvidstab, zscale))
}

/// Probe `ffmpeg -encoders` for the OPTIONAL software video encoders the export format
/// picker offers beyond the near-universal libx264/prores: libx265 (hevc), libvpx-vp9
/// (vp9), libsvtav1 (av1). A minimal/static Mac ffmpeg (the very static builds the hint
/// recommends) often omits them, so HEVC/VP9/AV1 export hard-fails with "Unknown encoder"
/// — this lets the doctor warn upfront instead of at export time. Returns
/// (libx265, libvpx_vp9, libsvtav1); None if the cross-platform probe
/// could not run.
fn ffmpeg_encoder_caps(prog: &std::ffi::OsStr) -> Option<(bool, bool, bool)> {
    let mut command = Command::new(prog);
    command.args(["-hide_banner", "-encoders"]);
    let out = run_doctor_command(
        &mut command,
        Duration::from_secs(8),
        "inspect ffmpeg encoders",
    )
    .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // `ffmpeg -encoders` prints one encoder per line; the NAME is the 2nd token after
    // the leading flags column, e.g. " V....D libx265              libx265 H.265 ...".
    let has = |name: &str| {
        text.lines()
            .any(|l| l.split_whitespace().nth(1) == Some(name))
    };
    Some((has("libx265"), has("libvpx-vp9"), has("libsvtav1")))
}

/// Informational note (NOT a gate, NOT a download) for a runnable-but-incapable
/// ffmpeg: which features are unavailable, that ffmpeg is the user's external tool,
/// the license type of a capable build, and where to get one. The user chooses
/// whether to keep their current ffmpeg or swap in a capable build; we never accept
/// a license on their behalf.
fn ffmpeg_capability_hint(
    libass: bool,
    libvidstab: bool,
    zscale: bool,
    libx265: bool,
    vp9: bool,
    av1: bool,
) -> String {
    let mut missing = Vec::new();
    if !libass {
        missing.push("caption burn-in (libass)");
    }
    if !libvidstab {
        missing.push("video stabilize (libvidstab)");
    }
    if !zscale {
        missing.push("color-managed (rec2020) render (libzimg/zscale)");
    }
    if !libx265 {
        missing.push("HEVC export (libx265)");
    }
    if !vp9 {
        missing.push("VP9/WebM export (libvpx-vp9)");
    }
    if !av1 {
        missing.push("AV1 export (libsvtav1)");
    }
    // A missing libzimg is the only one that HARD-FAILS the render (exit-8 "No such
    // filter: 'zscale'") rather than degrading — call it out explicitly so the user
    // is not left with a cryptic crash on a rec2020 / color-managed render.
    let zscale_note = if zscale {
        ""
    } else {
        " color-managed (rec2020) renders will fail — install an ffmpeg with \
          libzimg/zscale (macOS: ffmpeg-full / osxexperts.net / ffmpeg.martin-riedl.de)."
    };
    format!(
        "This ffmpeg works for core editing + render, but lacks {}.{} ffmpeg is an \
         external tool you provide — those features need a build configured with the \
         matching --enable flags (e.g. --enable-libass / --enable-libvidstab / \
         --enable-libzimg / --enable-libx265 / --enable-libvpx / --enable-libsvtav1; a \
         GPL-licensed configuration; the \
         build and its license are your choice, never accepted through this app). \
         NOTE: for caption burn-in, stabilize and color-managed renders specifically, \
         ShellX Cut now AUTO-USES another installed ffmpeg that has the needed filter \
         when one is present — so captions/stabilize/color-managed renders work as long \
         as ANY installed ffmpeg has libass/libvidstab/libzimg, even if this resolved \
         one does not. \
         On macOS, Homebrew's plain `ffmpeg` 8.x dropped all three — install `ffmpeg-full` \
         (`brew install ffmpeg-full`; it isn't added to your PATH automatically, so point ShellX Cut at \
         /opt/homebrew/opt/ffmpeg-full/bin/ffmpeg on Apple Silicon, or \
         /usr/local/opt/ffmpeg-full/bin/ffmpeg on Intel), or a static build (Apple \
         Silicon: osxexperts.net or ffmpeg.martin-riedl.de; Intel only: evermeet.cx). \
         On Linux, install an ffmpeg built with those flags. Then point ShellX Cut at \
         it — or keep this one if you don't need captions/stabilize/color-managed renders.",
        missing.join(" + "),
        zscale_note,
    )
}

// ---------------------------------------------------------------------------
// ffmpeg / ffprobe cards (reuse the cut-media toolpath ladder)
// ---------------------------------------------------------------------------

/// Classify which rung a resolved tool path came from, by re-deriving the same
/// ladder cut_media::toolpath uses. `resolved` is the program the resolver
/// returned (full path at rungs 1–3, bare name at rung 4). We map it to the
/// user-facing CardSource. This keeps the doctor's "source" string identical to
/// the desktop tools-doctor.json semantics.
fn ffmpeg_source(stem: &str, resolved: &str, runnable: bool) -> CardSource {
    if !runnable {
        return CardSource::Missing;
    }
    let p = Path::new(resolved);
    // Bare name (no separator) ⇒ it was found on PATH (rung 4).
    if !p.is_file() {
        return CardSource::Path;
    }
    // A real file path: was it the explicit per-exe env override (rung 1a)?
    let env_key = if stem == "ffmpeg" {
        cut_media::toolpath::ENV_FFMPEG
    } else {
        cut_media::toolpath::ENV_FFPROBE
    };
    if let Some(envp) = std::env::var_os(env_key) {
        if Path::new(&envp) == p {
            return CardSource::Env;
        }
    }
    // The user's persisted MANUAL choice (system.set_ffmpeg) — an explicit pick,
    // so it reads like "env" (the user, not auto/ladder, chose it).
    if let Some(ov) = cut_media::toolpath::read_override_setting() {
        if Path::new(&ov) == p {
            return CardSource::Env;
        }
    }
    // NB: we deliberately DON'T treat SHELLX_CUT_FFMPEG_DIR as an "env" signal —
    // the engine itself auto-points that at the resolved ffmpeg's dir for the
    // python sidecar (state.rs), so on a rescan it would mislabel EVERY ffmpeg as
    // "env". Classify by location instead.
    // Staged by us: under the app-data tools dir (rung 3, the Download target).
    if let Some(tools) = cut_media::toolpath::appdata_tools_dir() {
        if p.starts_with(&tools) {
            return CardSource::BundledOrAppdata;
        }
    }
    // Otherwise a system binary — e.g. the auto-selected /usr/bin/ffmpeg or a
    // Homebrew install. Report it as a PATH-tier resolution (honest: it is not
    // something we bundled/downloaded).
    CardSource::Path
}

/// Build the ffmpeg + ffprobe cards from the toolpath resolver + a bounded
/// `-version` probe. ESSENTIAL: a missing ffmpeg is what surfaces the wizard.
fn ffmpeg_cards_with_pool(pool: &fast_scan::FfmpegScanPool) -> Vec<Card> {
    std::thread::scope(|scope| {
        let ffmpeg = scope.spawn(|| ffmpeg_card_with_selection_pool(pool));
        let ffprobe = scope.spawn(|| media_tool_card("ffprobe", cut_media::toolpath::ffprobe()));
        vec![
            ffmpeg.join().expect("doctor ffmpeg card panicked"),
            ffprobe.join().expect("doctor ffprobe card panicked"),
        ]
    })
}

/// One essential media tool's card for the program `prog` resolves to.
/// The ffmpeg card plus WHY this ffmpeg is the one in use
/// (`details.selection`: reason, automatic, found, text). Built from the same
/// choice as `toolpath::ffmpeg()`, so the reason always names the build used.
fn ffmpeg_card_with_selection_pool(pool: &fast_scan::FfmpegScanPool) -> Card {
    if let Some(chosen) = chosen_ffmpeg::missing_chosen_path() {
        return chosen_ffmpeg::missing_chosen_card(&chosen, pool.candidates().len());
    }
    let selection = pool.selection();
    let mut card = media_tool_card_for_ffmpeg(selection.program.clone(), pool);
    ffmpeg_version_advice::preserve_choice(&mut card, selection.reason);
    if let Some(details) = card.details.as_object_mut() {
        details.insert("selection".into(), json!(selection));
    }
    card
}

fn media_tool_card_for_ffmpeg(prog: std::ffi::OsString, pool: &fast_scan::FfmpegScanPool) -> Card {
    let report = pool.probe_one(Path::new(&prog));
    let (outcome, retried) = match &report.version_outcome {
        cut_media::hwencode::FfmpegVersionOutcome::Ran { banner_line, .. } => {
            (ProbeOutcome::Ran(banner_line.clone()), false)
        }
        cut_media::hwencode::FfmpegVersionOutcome::NotFound => (ProbeOutcome::NotFound, false),
        cut_media::hwencode::FfmpegVersionOutcome::Timeout => (
            probe_exec(&prog, &["-version"], Duration::from_secs(8)),
            true,
        ),
    };
    let runnable = matches!(outcome, ProbeOutcome::Ran(_));
    let version = if !retried {
        match &outcome {
            ProbeOutcome::Ran(_) => report.caps.version.clone(),
            _ => None,
        }
    } else {
        match &outcome {
            ProbeOutcome::Ran(_) => cut_media::hwencode::ffmpeg_version_at(&prog),
            _ => None,
        }
    };
    let (caps, enc, enc_10bit) = if !runnable {
        (None, None, None)
    } else if !retried {
        (report.filter_caps, report.encoder_caps, report.enc_10bit)
    } else {
        let caps = ffmpeg_filter_caps(&prog);
        let enc = ffmpeg_encoder_caps(&prog);
        let enc_10bit = enc.map(|e| {
            (
                e.0 && cut_media::hwencode::encoder_supports_10bit_at(&prog, "libx265"),
                e.2 && cut_media::hwencode::encoder_supports_10bit_at(&prog, "libsvtav1"),
            )
        });
        (caps, enc, enc_10bit)
    };
    build_media_tool_card("ffmpeg", &prog, outcome, version, caps, enc, enc_10bit)
}

fn media_tool_card(stem: &str, prog: std::ffi::OsString) -> Card {
    let outcome = probe_essential_version(&prog);
    let runnable = matches!(outcome, ProbeOutcome::Ran(_));
    let version = match &outcome {
        ProbeOutcome::Ran(_) if stem == "ffmpeg" => cut_media::hwencode::ffmpeg_version_at(&prog),
        ProbeOutcome::Ran(line) if !line.is_empty() => {
            let v = line
                .trim_start_matches("ffmpeg version ")
                .trim_start_matches("ffprobe version ");
            Some(v.split_whitespace().next().unwrap_or(v).to_string())
        }
        _ => None,
    };
    let caps = (stem == "ffmpeg" && runnable)
        .then(|| ffmpeg_filter_caps(&prog))
        .flatten();
    let enc = (stem == "ffmpeg" && runnable)
        .then(|| ffmpeg_encoder_caps(&prog))
        .flatten();
    let enc_10bit = enc.map(|e| {
        (
            e.0 && cut_media::hwencode::encoder_supports_10bit_at(&prog, "libx265"),
            e.2 && cut_media::hwencode::encoder_supports_10bit_at(&prog, "libsvtav1"),
        )
    });
    build_media_tool_card(stem, &prog, outcome, version, caps, enc, enc_10bit)
}

fn build_media_tool_card(
    stem: &str,
    prog: &std::ffi::OsStr,
    outcome: ProbeOutcome,
    version: Option<String>,
    caps: Option<(bool, bool, bool)>,
    enc: Option<(bool, bool, bool)>,
    enc_10bit: Option<(bool, bool)>,
) -> Card {
    {
        let resolved = prog.to_string_lossy().into_owned();
        let runnable = matches!(outcome, ProbeOutcome::Ran(_));
        let resolvable = !matches!(outcome, ProbeOutcome::NotFound);
        let source = ffmpeg_source(stem, &resolved, resolvable);
        let (status, hint) = match &outcome {
            ProbeOutcome::NotFound => (CardStatus::Missing, Some(ffmpeg_missing_hint(stem))),
            ProbeOutcome::Timeout => (CardStatus::Unknown, Some(ffmpeg_unverified_hint(stem))),
            ProbeOutcome::Ran(_) => {
                let (libass, libvidstab, zscale) = caps.unwrap_or((true, true, true));
                let (x265, vp9, av1) = enc.unwrap_or((true, true, true));
                if !libass || !libvidstab || !zscale || !x265 || !vp9 || !av1 {
                    (
                        CardStatus::Degraded,
                        Some(ffmpeg_capability_hint(
                            libass, libvidstab, zscale, x265, vp9, av1,
                        )),
                    )
                } else {
                    (CardStatus::Ok, None)
                }
            }
        };
        let version_advice = (stem == "ffmpeg" && runnable)
            .then(|| {
                ffmpeg_version_advice::for_version(
                    version.as_deref(),
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                )
            })
            .flatten();
        Card {
            id: stem.to_string(),
            kind: "tool".into(),
            status,
            source: Some(source),
            version,
            hint,
            details: json!({
                "resolved": resolved,
                "runnable": runnable,
                "version_advice": version_advice,
                "essential": true,
                // The app-data dir the wizard's Download button installs into.
                "install_dir": cut_media::toolpath::appdata_tools_dir()
                    .map(|p| p.join("ffmpeg").display().to_string()),
                // How to get ffmpeg + ffprobe on this machine (route, steps,
                // copyable commands, what a self-chosen build needs). The first-run
                // setup renders it; agents relay it.
                "setup": cut_media::tool_setup::ffmpeg_setup_guide(),
                // Caption burn-in (libass), stabilize (libvidstab), and color-
                // managed render (libzimg/zscale) capability. null on ffprobe / when
                // the probe couldn't run.
                "libass": caps.map(|c| c.0),
                "libvidstab": caps.map(|c| c.1),
                "zscale": caps.map(|c| c.2),
                "can_burn_captions": caps.map(|c| c.0),
                "can_stabilize": caps.map(|c| c.1),
                "can_color_manage": caps.map(|c| c.2),
                // Optional export encoders — null on ffprobe or when the probe could not run.
                "libx265": enc.map(|e| e.0),
                "libvpx_vp9": enc.map(|e| e.1),
                "libsvtav1": enc.map(|e| e.2),
                "libx265_10bit": enc_10bit.map(|e| e.0),
                "libsvtav1_10bit": enc_10bit.map(|e| e.1),
                "can_export_hevc": enc.map(|e| e.0),
                "can_export_vp9": enc.map(|e| e.1),
                "can_export_av1": enc.map(|e| e.2),
                "can_export_hevc_10bit": enc_10bit.map(|e| e.0),
                "can_export_av1_10bit": enc_10bit.map(|e| e.1),
            }),
        }
    }
}

/// The essential gate: ffmpeg and ffprobe both present (Ok, Degraded or an
/// unverified timeout). A CONFIRMED missing one of either is the hard blocker
/// that opens the first-run wizard — imports cannot read a clip without
/// ffprobe, and nothing renders without ffmpeg.
fn essential_ok_for(cards: &[Card]) -> bool {
    let present = |id: &str| {
        cards
            .iter()
            .find(|c| c.id == id)
            .is_some_and(|c| !matches!(c.status, CardStatus::Missing))
    };
    present("ffmpeg") && present("ffprobe")
}

/// Probe `<tool> -version` for an ESSENTIAL tool with a single in-scan RETRY on
/// a TIMEOUT. A cold disk, an antivirus scan, or a box pinned by a heavy render
/// can blow the 8s budget on the first try even when ffmpeg is perfectly present;
/// one cheap retry (no cross-scan state needed — the retry is within the same
/// scan) keeps a transient slow probe from flipping the essential tool to MISSING
/// and auto-popping the wizard. A spawn failure (NotFound) is a confirmed
/// absence — returned immediately, no retry, so a truly-missing ffmpeg still
/// surfaces promptly. A `Ran` outcome is trusted on the first try.
fn probe_essential_version(prog: &std::ffi::OsStr) -> ProbeOutcome {
    match probe_exec(prog, &["-version"], Duration::from_secs(8)) {
        ProbeOutcome::Timeout => probe_exec(prog, &["-version"], Duration::from_secs(8)),
        other => other,
    }
}

/// Hint for an UNVERIFIED ffmpeg-family tool — the `-version` probe timed out
/// twice. We DON'T claim it is missing (it almost certainly is not); we ask the
/// user to re-scan once the machine settles.
fn ffmpeg_unverified_hint(stem: &str) -> String {
    format!(
        "Couldn't verify {stem} this scan — its `-version` probe timed out twice (a \
         cold disk, an antivirus scan, or a heavy render can briefly starve it). This \
         is NOT a confirmed absence: if {stem} was working before, it almost certainly \
         still is. Re-scan once the machine settles; if it keeps timing out, check that \
         {stem} isn't wedged."
    )
}

/// Platform-aware hint for a missing ffmpeg-family tool. It follows the same
/// setup guide as the engine's `tool_missing` refusal and the card's
/// `details.setup`, so the wizard, Settings and an agent read one instruction.
fn ffmpeg_missing_hint(stem: &str) -> String {
    ffmpeg_missing_hint_for(stem, &cut_media::tool_setup::ffmpeg_setup_guide())
}

fn ffmpeg_missing_hint_for(stem: &str, guide: &cut_media::tool_setup::FfmpegSetupGuide) -> String {
    use cut_media::tool_setup::SetupRoute;
    match guide.route {
        SetupRoute::BuiltinDownload => {
            let other = if guide.commands.is_empty() {
                ""
            } else {
                " Homebrew's complete build is the other way (steps in Video processing)."
            };
            let publisher = guide
                .download
                .as_ref()
                .map(|d| format!(" from its publisher {}", d.publisher))
                .unwrap_or_default();
            format!(
                "{stem} isn't available yet (core editing and export need it) — choose \
                 Download in Video processing to get it{publisher}, no admin needed.{other}"
            )
        }
        SetupRoute::Homebrew => {
            let install = guide
                .commands
                .iter()
                .find(|c| c.label == "Install FFmpeg")
                .map(|c| c.command.as_str())
                .unwrap_or("brew install ffmpeg-full");
            format!(
                "{stem} is not installed, so Cut cannot import, preview or export yet. \
                 Install Homebrew from https://brew.sh, run `{install}` in Terminal, then \
                 click Check again — or choose a compatible ffmpeg."
            )
        }
        SetupRoute::PackageManager => format!(
            "{stem} is not installed, so Cut cannot import, preview or export yet. Install \
             ffmpeg with your distribution's package manager, then click Check again — or \
             choose a compatible ffmpeg."
        ),
        SetupRoute::ChooseBuild => format!(
            "{stem} is not installed, so Cut cannot import, preview or export yet. Get a GPL \
             build from {}, unzip it and choose its ffmpeg.exe — then Cut finds it at once.",
            cut_media::tool_setup::FFMPEG_BUILDS_RELEASES
        ),
    }
}

// ---------------------------------------------------------------------------
// Perception (python sidecar) card — tier probe
// ---------------------------------------------------------------------------

const DEFAULT_STT_MODEL: &str = "nemo-parakeet-tdt-0.6b-v3";

fn stt_preference(
    stt_model: Option<String>,
    stt_language: Option<String>,
) -> (String, bool, Option<String>) {
    let stt_model_default = stt_model.is_none();
    (
        stt_model.unwrap_or_else(|| DEFAULT_STT_MODEL.into()),
        stt_model_default,
        stt_language,
    )
}

fn doctor_stt_preference(
    native_context: bool,
    persisted: (Option<String>, Option<String>),
    effective: cut_perception::EffectiveSttSelection,
) -> (String, bool, Option<String>) {
    let (model, language) = if native_context {
        (effective.model, effective.language)
    } else {
        persisted
    };
    stt_preference(model, language)
}

fn missing_perception_card(
    python: Value,
    python_configured: Option<bool>,
    hint: &str,
    stt_model: String,
    stt_model_default: bool,
    stt_language: Option<String>,
) -> Card {
    let mut details = json!({
        "tier": "none",
        "python": python,
        "stt_model": stt_model,
        "stt_model_default": stt_model_default,
        "stt_language": stt_language,
        "unlocks": {
            "instruments-capable": "silence/scene/loudness instruments (ffmpeg-based)",
            "full-stt": "word-level transcription, filler/silence-by-words, captions"
        }
    });
    if let Some(python_configured) = python_configured {
        details["python_configured"] = json!(python_configured);
    }
    Card {
        id: "perception".into(),
        kind: "perception".into(),
        status: if python_configured == Some(true) {
            CardStatus::Degraded
        } else {
            CardStatus::Missing
        },
        source: None,
        version: None,
        hint: Some(hint.into()),
        details,
    }
}

/// Perception capability tier, cheapest→fullest.
/// - none: no python interpreter resolvable at all.
/// - instruments-capable: python runs, but the STT stack is not
///   importable (silence/scene/loudness instruments that need only ffmpeg +
///   light deps can still work; word-level transcription cannot).
/// - full-stt: onnx-asr or whisperX imports — the full AI tier (transcription,
///   filler/silence-by-words, captions) is available.
fn perception_card_with_pool(py_pool: &fast_scan::PythonScanPool) -> Card {
    let stt_setting = cut_perception::read_stt_setting();
    let native_context = match cut_perception::native_runtime_context() {
        Ok(context) => context,
        Err(error) => {
            let (stt_model, stt_model_default, stt_language) =
                stt_preference(stt_setting.0, stt_setting.1);
            let hint = format!("Prepared native runtime was rejected: {}", error.message);
            let mut card = missing_perception_card(
                json!(null),
                Some(true),
                &hint,
                stt_model,
                stt_model_default,
                stt_language,
            );
            card.details["installation"] = json!({
                "state": "damaged", "installation_id": "prepared-captions-runtime",
                "python": null, "version": null, "error": error,
            });
            return card;
        }
    };
    let (stt_model, stt_model_default, stt_language) = doctor_stt_preference(
        native_context.is_some(),
        stt_setting,
        native_context
            .is_some()
            .then(cut_perception::effective_stt_selection)
            .unwrap_or_default(),
    );
    let installation = cut_perception::captions_installation::inspect_captions_installation();
    if installation.state != cut_perception::captions_installation::InstallationState::Ready {
        let damaged =
            installation.state == cut_perception::captions_installation::InstallationState::Damaged;
        let hint = installation.error.as_ref().map(|error| {
            format!("Captions tools could not run: {}. {} Repair the captions tools in Settings > AI & transcription.", error.message, error.cause)
        }).unwrap_or_else(|| "Captions and transcription are not installed yet. Core editing and render still work. Choose Install captions when you need transcripts, captions, or word-based cleanup.".into());
        let mut card = missing_perception_card(
            json!(installation.python),
            Some(damaged),
            &hint,
            stt_model,
            stt_model_default,
            stt_language,
        );
        card.details["installation"] = json!(installation);
        return card;
    }
    let python = installation
        .python
        .clone()
        .expect("ready installation has a Python");
    let prepared_stt = native_context.as_ref().map(|context| {
        cut_perception::prepared_stt_model(
            context,
            &stt_model,
            stt_model_default,
            stt_language.as_deref(),
        )
    });
    let py_str = python.to_string_lossy().into_owned();
    // Reuse the bounded version probe and retain its own error in installation.
    let py_version = installation.version.clone();
    // Python runs — probe the direct base STT closure. Parakeet-TDT is primary;
    // whisperX is only the compatibility fallback. `instruments.py` imports
    // soundfile before it can decode either Parakeet or Canary audio, and imports
    // numpy for its base routes, so checking onnx-asr alone would falsely report
    // a broken base venv as ready. Short import-only checks never load a model or
    // run inference.
    let mod_map = py_pool.probe_modules(
        &python,
        &["onnx_asr", "onnxruntime", "numpy", "soundfile"],
        native_context.is_some(),
        Duration::from_secs(15),
    );
    let onnx_ok = ["onnx_asr", "onnxruntime", "numpy", "soundfile"]
        .iter()
        .all(|m| mod_map.get(*m).copied().unwrap_or(false));
    // Only probe the compatibility fallback when the base route is unavailable.
    // `instrument_words` enters whisperX through `whisperx.load_audio` and does
    // not directly import soundfile on that branch, so preserve its independent
    // readiness rather than applying the primary route's decoder requirement.
    let whisper_ok = if onnx_ok || native_context.is_some() {
        false
    } else {
        import_check(&python, "whisperx", Duration::from_secs(15))
    };
    let readiness = perception_stt_readiness(prepared_stt.as_ref(), onnx_ok, whisper_ok);
    Card {
        id: "perception".into(),
        kind: "perception".into(),
        status: readiness.status,
        source: None,
        version: py_version.clone(),
        hint: readiness.hint,
        details: json!({
            "tier": readiness.tier,
            "installation": installation,
            "python": py_str,
            "stt_ready": readiness.ready,
            "stt_engine": readiness.engine,
            "onnx_asr_importable": onnx_ok,
            "whisperx_importable": whisper_ok,
            "stt_model": stt_model,
            "stt_model_default": stt_model_default,
            "stt_language": stt_language,
            "prepared_stt": prepared_stt_details(prepared_stt.as_ref()),
            "unlocks": {
                "instruments-capable": "silence/scene/loudness instruments (ffmpeg-based)",
                "full": "word-level transcription (Parakeet/Canary/Whisper), filler/silence-by-words, captions",
                "prepared-stt-structurally-admitted": "selected Parakeet assets are structurally admitted; Doctor did not load the model or run inference"
            }
        }),
    }
}

struct PerceptionSttReadiness {
    ready: bool,
    engine: &'static str,
    tier: &'static str,
    status: CardStatus,
    hint: Option<String>,
}

fn perception_stt_readiness(
    prepared_stt: Option<&Result<cut_perception::PreparedSttModel, String>>,
    onnx_ok: bool,
    whisper_ok: bool,
) -> PerceptionSttReadiness {
    match prepared_stt {
        Some(Err(reason)) => PerceptionSttReadiness {
            ready: false,
            engine: "none",
            tier: "prepared-stt-unavailable",
            status: CardStatus::Degraded,
            hint: Some(format!(
                "Prepared native runtime cannot supply the selected local STT model: {reason}. \
                 Word-level transcription and captions are unavailable."
            )),
        },
        Some(Ok(_)) if onnx_ok => PerceptionSttReadiness {
            ready: true,
            engine: "onnx-asr (Parakeet-TDT)",
            tier: "prepared-stt-structurally-admitted",
            status: CardStatus::Ok,
            hint: None,
        },
        Some(Ok(_)) => PerceptionSttReadiness {
            ready: false,
            engine: "none",
            tier: "prepared-stt-structurally-admitted",
            status: CardStatus::Degraded,
            hint: Some(
                "The selected prepared STT model is structurally admitted, but onnx-asr \
                 does not import. Word-level transcription and captions are unavailable."
                    .to_string(),
            ),
        },
        None if onnx_ok => PerceptionSttReadiness {
            ready: true,
            engine: "onnx-asr (Parakeet-TDT)",
            tier: "full",
            status: CardStatus::Ok,
            hint: None,
        },
        None if whisper_ok => PerceptionSttReadiness {
            ready: true,
            engine: "whisperX (fallback)",
            tier: "full",
            status: CardStatus::Ok,
            hint: None,
        },
        None => PerceptionSttReadiness {
            ready: false,
            engine: "none",
            tier: "instruments-capable",
            status: CardStatus::Degraded,
            hint: Some(
                "Python is present but no speech-to-text engine imports (onnx-asr / \
                 whisperX) — the ffmpeg-based instruments work, but word-level \
                 transcription / captions do not. Choose Install captions to \
                 install the speech-to-text tools."
                    .to_string(),
            ),
        },
    }
}

fn prepared_stt_details(
    prepared_stt: Option<&Result<cut_perception::PreparedSttModel, String>>,
) -> Value {
    match prepared_stt {
        Some(Ok(admission)) => json!({
            "status": "structurally-admitted",
            "selected_model": admission.model,
            "model_loaded": false,
            "inference_not_run": true,
        }),
        Some(Err(reason)) => json!({
            "status": "unavailable",
            "reason": reason,
            "model_loaded": false,
            "inference_not_run": true,
        }),
        None => Value::Null,
    }
}

/// Cheap single-module import check. Kept for independent optional capability
/// probes; the primary STT closure uses `imports_check` below.
fn import_check(python: &Path, module: &str, timeout: Duration) -> bool {
    imports_check(python, &[module], timeout)
}

/// Bounded, identifier-validated multi-module import check. One Python process
/// tests the complete primary closure, so Doctor cannot spend one timeout per
/// module on a broken venv. The existing isolated/no-bytecode command policy is
/// applied exactly as it is for every other Python import probe.
fn imports_check(python: &Path, modules: &[&str], timeout: Duration) -> bool {
    let snippet = match python_imports_snippet(modules) {
        Some(snippet) => snippet,
        None => return false,
    };
    let mut command = Command::new(python);
    let native_context = cut_perception::native_runtime_context()
        .map(|context| context.is_some())
        .unwrap_or(false);
    cut_perception::apply_python_command_policy(&mut command, native_context);
    command.args(["-c", &snippet]);
    run_doctor_command(&mut command, timeout, "check Python import")
        .map(|output| output.status.success())
        .unwrap_or(false)
}

fn python_imports_snippet(modules: &[&str]) -> Option<String> {
    if modules.is_empty()
        || !modules
            .iter()
            .all(|module| module.split('.').all(is_python_identifier))
    {
        return None;
    }
    let mut snippet = String::from("import importlib");
    for module in modules {
        snippet.push_str(&format!("; importlib.import_module({module:?})"));
    }
    Some(snippet)
}

fn is_python_identifier(part: &str) -> bool {
    let mut chars = part.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first.is_ascii_alphabetic())
        && chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

// ---------------------------------------------------------------------------
// Judge rung cards — PATH detect, mirror ladder_judge.py (NO model call)
// ---------------------------------------------------------------------------

/// One judge rung: (card id suffix, binary on PATH, version flag).
/// Mirrors the bundled adapter provider order. Kept in Rust
/// deliberately: the card set remains visible when the adapter runtime is
/// absent. Provider readiness itself comes from the adapter's affirmative
/// detect protocol. If the adapter contract gains a provider, add it here too.
const JUDGE_RUNGS: &[(&str, &str, &str)] = &[
    ("claude", "claude", "--version"),
    ("codex", "codex", "--version"),
    ("antigravity", "agy", "--version"),
    // Grok uses the Grok Build CLI and mirrors the provider choices exposed by
    // the agent-chat UI.
    ("grok", "grok", "--version"),
];

// ---------------------------------------------------------------------------
// Chat-agent state (3-level: absent / present-but-unauthenticated / ready)
// ---------------------------------------------------------------------------
//
// The agent-selection dropdown needs more than "is the binary present": an auth
// FILE existing is NOT proof of a live session (grok's ~/.grok/auth.json persists
// while its token expires). So per chat agent we report a 3-level state — installed
// (resolve_agent), wired (chat::is_wired), authenticated (BEST-EFFORT, see below),
// ready (installed && wired && auth confirmed) — plus the informational security
// posture tag. This folds into the existing judge cards (no new verb / schema churn).

/// `HOME`/`USERPROFILE` joined with `rel` — used to check an agent's auth-file
/// presence without hardcoding the home dir. `None` if neither env var is set.
fn home_join(rel: &str) -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|h| PathBuf::from(h).join(rel))
}

/// Run `<prog> <args…>` with stdin CLOSED (so a prompt-on-stdin can never block),
/// bounded by `timeout` (kill on overrun — never hangs the scan). Returns
/// `(exit_success, captured_text)` where text is stdout (or stderr if stdout is
/// empty). The auth-probe analogue of `version_line`, but it returns the FULL
/// captured output + the exit status so the caller can parse a status payload.
fn run_capture(prog: &std::ffi::OsStr, args: &[&str], timeout: Duration) -> Option<(bool, String)> {
    let owned_args: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
    let mut command = crate::gen::agent_std_command(Path::new(prog), &owned_args).ok()?;
    let out = run_doctor_command(&mut command, timeout, "check agent authentication").ok()?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    if text.trim().is_empty() {
        text = String::from_utf8_lossy(&out.stderr).into_owned();
    }
    Some((out.status.success(), text))
}

fn run_capture_provider(
    provider: &crate::gen::ProviderChildCommand,
    args: &[&str],
    timeout: Duration,
) -> Option<(bool, String)> {
    let arguments: Vec<String> = args
        .iter()
        .map(|argument| (*argument).to_string())
        .collect();
    provider_command_output(provider, &arguments, timeout, "check agent authentication")
}

/// Auth-file / env-key fallback when the live status probe could not run (agent
/// absent, or the probe spawn failed/timed out). Credentials PRESENT but
/// unverified → "unknown" (honest: present ≠ a valid session); nothing found →
/// "no". Never reports "yes" off a file alone — a false positive is worse than
/// "unknown" (the reactive `agent_chat` path is the real validator).
fn auth_file_fallback(
    agent: &str,
    rel_files: &[&str],
    env_keys: &[&str],
) -> (&'static str, String) {
    let file = rel_files
        .iter()
        .any(|r| home_join(r).map(|p| p.exists()).unwrap_or(false));
    let env = env_keys.iter().any(|k| std::env::var_os(k).is_some());
    if file || env {
        (
            "unknown",
            format!(
                "{agent}'s credentials are present but a live session could not be confirmed \
                 non-interactively — if a chat fails with an auth error, re-run the agent's login."
            ),
        )
    } else {
        (
            "no",
            format!("no {agent} credentials found — sign in to use it for agent chat."),
        )
    }
}

fn claude_auth_status(output: &str) -> Option<(&'static str, String)> {
    if let Ok(value) = serde_json::from_str::<Value>(output) {
        match value.get("loggedIn").and_then(|entry| entry.as_bool()) {
            Some(true) => {
                let who = value
                    .get("subscriptionType")
                    .and_then(|entry| entry.as_str())
                    .or_else(|| value.get("authMethod").and_then(|entry| entry.as_str()))
                    .unwrap_or("account");
                return Some((
                    "yes",
                    format!("`claude auth status` reports logged in ({who})."),
                ));
            }
            Some(false) => {
                return Some((
                    "no",
                    "`claude auth status` reports not logged in — run `claude auth login`.".into(),
                ));
            }
            None => {}
        }
    }
    let lower = output.to_lowercase();
    if lower.contains("not logged in") || lower.contains("logged out") {
        Some((
            "no",
            "claude reports not logged in — run `claude auth login`.".into(),
        ))
    } else if lower.contains("logged in") {
        Some(("yes", "claude reports logged in.".into()))
    } else {
        None
    }
}

fn codex_auth_status(output: &str) -> Option<(&'static str, String)> {
    let lower = output.to_lowercase();
    if lower.contains("not logged in") || lower.contains("not authenticated") {
        Some((
            "no",
            "`codex login status` reports not logged in — run `codex login`.".into(),
        ))
    } else if lower.contains("logged in") {
        Some(("yes", "`codex login status` reports logged in.".into()))
    } else {
        None
    }
}

/// BEST-EFFORT, non-interactive auth state for a chat agent: `("yes"|"no"|"unknown",
/// detail)`. NEVER prompts or hangs — each path is either a cheap LOCAL status
/// subcommand (bounded, stdin closed) or a pure file-presence check.  On any
/// ordinary-route probe miss it degrades to `auth_file_fallback` rather than
/// guessing.
fn chat_auth_state(agent: &str, resolved: Option<&Path>) -> (&'static str, String) {
    match agent {
        "claude" => {
            if let Some(path) = resolved {
                if let Some((_ok, output)) =
                    run_capture(path.as_os_str(), &["auth", "status"], Duration::from_secs(8))
                {
                    if let Some(status) = claude_auth_status(&output) {
                        return status;
                    }
                }
            }
            auth_file_fallback(
                "claude",
                &[".claude/.credentials.json", ".claude.json"],
                &["ANTHROPIC_API_KEY", "CLAUDE_API_KEY"],
            )
        }
        "codex" => {
            if let Some(path) = resolved {
                if let Some((_ok, output)) =
                    run_capture(path.as_os_str(), &["login", "status"], Duration::from_secs(8))
                {
                    if let Some(status) = codex_auth_status(&output) {
                        return status;
                    }
                }
            }
            auth_file_fallback("codex", &[".codex/auth.json"], &["OPENAI_API_KEY"])
        }
        "grok" => {
            let present = home_join(".grok/auth.json")
                .map(|path| path.exists())
                .unwrap_or(false)
                || std::env::var_os("GROK_API_KEY").is_some()
                || std::env::var_os("XAI_API_KEY").is_some();
            if present {
                (
                    "unknown",
                    "grok's auth file is present, but its stored token can expire while the file \
                     remains — the session can't be verified non-interactively. If a chat fails \
                     with an auth error, run `grok login`."
                        .into(),
                )
            } else {
                (
                    "no",
                    "no grok credentials found — run `grok login` to sign in.".into(),
                )
            }
        }
        "antigravity" => (
            "unknown",
            "Antigravity authentication cannot be confirmed non-interactively; the existing canonical CLI session is validated by the real turn."
                .into(),
        ),
        _ => ("unknown", "no auth probe for this agent.".into()),
    }
}

/// Read a provider's non-interactive status through its admitted command.  A
/// failed admitted probe stays unknown; Doctor must not inspect the app's HOME
/// as a substitute for the provider environment selected by the Runner.
fn admitted_chat_auth_state(
    agent: &str,
    provider: &crate::gen::ProviderChildCommand,
) -> (&'static str, String) {
    match agent {
        "claude" => run_capture_provider(provider, &["auth", "status"], Duration::from_secs(8))
            .and_then(|(_ok, output)| claude_auth_status(&output))
            .unwrap_or_else(|| {
                (
                    "unknown",
                    "Claude authentication could not be verified through the admitted provider environment."
                        .into(),
                )
            }),
        "codex" => run_capture_provider(provider, &["login", "status"], Duration::from_secs(8))
            .and_then(|(_ok, output)| codex_auth_status(&output))
            .unwrap_or_else(|| {
                (
                    "unknown",
                    "Codex authentication could not be verified through the admitted provider environment."
                        .into(),
                )
            }),
        "grok" => (
            "unknown",
            "Grok authentication has no safe non-interactive status probe in the admitted provider environment."
                .into(),
        ),
        "antigravity" => (
            "unknown",
            "Antigravity authentication cannot be confirmed non-interactively; the existing canonical CLI session is validated by the real turn."
                .into(),
        ),
        _ => ("unknown", "no auth probe for this agent.".into()),
    }
}

/// Check only the selected command's non-interactive status; never inspect a
/// provider's authentication files as a fallback for generation.
pub(crate) fn generation_auth_state(
    agent: &str,
    provider: &crate::gen::ProviderChildCommand,
) -> &'static str {
    admitted_chat_auth_state(agent, provider).0
}

/// The chat-agent state block for a judge card's `details`, or `Value::Null` for a
/// judge rung that is not a chat agent. 3-level: installed (resolved)
/// → authenticated (best-effort) → ready, plus the provider's launch posture.
fn chat_agent_block(
    provider: &str,
    found: bool,
    resolved: Option<&Path>,
    selected: Option<&crate::gen::ProviderChildCommand>,
    context_error: Option<&str>,
    capability_verified: bool,
) -> Value {
    if !crate::chat::CHAT_AGENTS.contains(&provider) {
        return Value::Null;
    }
    // Every version banner stays informational. Readiness is earned only by a
    // successful required-help probe that advertises every provider flag.
    let wired = crate::chat::is_wired(provider) && capability_verified;
    let (authenticated, auth_detail) = if let Some(error) = context_error {
        (
            "unknown",
            format!(
                "provider runtime context did not admit {provider}: {error}. Doctor did not run an unadmitted status probe or inspect credential locations."
            ),
        )
    } else {
        match selected.filter(|command| command.admitted_environment().is_some()) {
            Some(command) => admitted_chat_auth_state(provider, command),
            None => chat_auth_state(provider, resolved),
        }
    };
    // READY = installed && wired containment route && CONFIRMED auth. An
    // An installed CLI without verified required flags remains disabled.
    let ready = found && wired && authenticated == "yes";
    let posture = if found && !capability_verified {
        Some("disabled: required Agent Chat capability flags are unavailable")
    } else {
        crate::chat::security_posture(provider)
    };
    json!({
        "installed": found,
        "resolved": resolved.map(|p| p.display().to_string()),
        "wired": wired,
        "authenticated": authenticated,
        "auth_detail": auth_detail,
        "ready": ready,
        "capability_verified": capability_verified,
        "posture": posture,
    })
}

/// Why a judge rung cannot be admitted while the captions runtime is absent.
const JUDGE_CAPTIONS_MISSING_REASON: &str =
    "Captions and transcription are not installed; render review runs on that Python runtime";

/// The hint for a judge card whose CLI is installed but whose render-review
/// adapter or Python runtime is not usable, or `None` when both are there.
/// A missing captions runtime is named as such (the adapters ship inside the
/// app, so "reinstall" would be wrong advice); an adapter that is really
/// absent keeps the reinstall advice.
fn judge_runtime_hint(
    captions_missing: bool,
    adapter_present: bool,
    python_present: bool,
) -> Option<String> {
    if captions_missing {
        Some(
            "This CLI is installed, but render review runs on ShellX Cut's captions runtime, \
             which is not installed yet. Choose Install captions (Settings > AI & transcription) or \
             call system.setup_perception, then re-scan. Agent chat can still use this CLI \
             meanwhile."
                .into(),
        )
    } else if !adapter_present {
        Some(
            "The bundled render-review adapter is missing. Reinstall ShellX Cut, \
             or, in an ordinary development run, correct CUTD_JUDGE_ADAPTER if you set an override. Prepared native context only accepts the bundled adapter. Agent chat can \
             still use this CLI, but Get AI review cannot run yet."
                .into(),
        )
    } else if !python_present {
        Some(
            "This CLI is installed, but render review still needs a Python runtime \
             for frame sampling and provider orchestration. Choose Install captions \
             to add Cut's managed runtime, or set CUTD_ADAPTER_PYTHON. Agent chat can \
             still use the CLI in the meantime."
                .into(),
        )
    } else {
        None
    }
}

struct JudgeCliProbeResult {
    discovered: Option<PathBuf>,
    context_error: Option<String>,
    found: bool,
    resolved: Option<PathBuf>,
    version: Option<String>,
    chat: Value,
}

fn judge_cli_probe(
    provider: &'static str,
    bin: &'static str,
    vflag: &'static str,
) -> JudgeCliProbeResult {
    let discovered = crate::gen::resolve_agent(bin);
    let selected_result = crate::chat::provider_child_command(provider);
    let context_error = selected_result.as_ref().err().cloned();
    let selected = selected_result
        .as_ref()
        .ok()
        .filter(|command| command.available());
    let found = selected.is_some();
    let resolved = selected
        .map(|command| command.executable().to_path_buf())
        .or_else(|| {
            context_error
                .is_none()
                .then_some(discovered.clone())
                .flatten()
        });
    let (version, capability_verified, auth_res) = std::thread::scope(|scope| {
        let j_ver = scope.spawn(|| {
            selected.and_then(|command| {
                provider_version_line(command, &[vflag], Duration::from_secs(2))
            })
        });
        let j_cap = scope.spawn(|| {
            selected
                .and_then(|path| {
                    crate::chat::broker::capability_probe_args(provider, Path::new(".")).and_then(
                        |arguments| {
                            successful_provider_command_output(
                                path,
                                &arguments,
                                Duration::from_secs(15),
                            )
                        },
                    )
                })
                .map(|output| {
                    crate::chat::broker::verify_agent_capability_probe(provider, &output).is_ok()
                })
                .unwrap_or(false)
        });
        let j_auth = scope.spawn(|| {
            if !crate::chat::CHAT_AGENTS.contains(&provider) {
                return None;
            }
            if let Some(error) = context_error.as_deref() {
                Some((
                    "unknown",
                    format!(
                        "provider runtime context did not admit {provider}: {error}. Doctor did not run an unadmitted status probe or inspect credential locations."
                    ),
                ))
            } else {
                Some(
                    match selected.filter(|command| command.admitted_environment().is_some()) {
                        Some(command) => admitted_chat_auth_state(provider, command),
                        None => chat_auth_state(provider, resolved.as_deref()),
                    },
                )
            }
        });
        (
            j_ver.join().unwrap_or(None),
            j_cap.join().unwrap_or(false),
            j_auth.join().unwrap_or(None),
        )
    });
    let chat = match auth_res {
        None => Value::Null,
        Some((authenticated, auth_detail)) => {
            let wired = crate::chat::is_wired(provider) && capability_verified;
            let ready = found && wired && authenticated == "yes";
            let posture = if found && !capability_verified {
                Some("disabled: required Agent Chat capability flags are unavailable")
            } else {
                crate::chat::security_posture(provider)
            };
            json!({
                "installed": found,
                "resolved": resolved.as_ref().map(|p| p.display().to_string()),
                "wired": wired,
                "authenticated": authenticated,
                "auth_detail": auth_detail,
                "ready": ready,
                "capability_verified": capability_verified,
                "posture": posture,
            })
        }
    };
    let _ = chat_agent_block
        as fn(
            &str,
            bool,
            Option<&Path>,
            Option<&crate::gen::ProviderChildCommand>,
            Option<&str>,
            bool,
        ) -> Value;
    JudgeCliProbeResult {
        discovered,
        context_error,
        found,
        resolved,
        version,
        chat,
    }
}

/// Build one card per judge rung from the already-parallel CLI and admission probes.
#[allow(clippy::too_many_arguments)]
fn finish_judge_card(
    provider: &'static str,
    bin: &'static str,
    adapter: Option<&Path>,
    adapter_python: Option<&Path>,
    adapter_runtime_ready: bool,
    captions_missing: bool,
    admissions: &judge_admission::JudgeAdmissions,
    cli: JudgeCliProbeResult,
) -> Card {
    let JudgeCliProbeResult {
        discovered,
        context_error,
        found,
        resolved,
        version,
        chat,
    } = cli;
    let mut admission =
        judge_admission::resolve(provider, found, adapter_runtime_ready, admissions);
    if found && captions_missing {
        admission.availability_reason = Some(JUDGE_CAPTIONS_MISSING_REASON.into());
    }
    let hint = if let Some(error) = context_error.as_deref() {
        Some(format!(
            "{provider} was not admitted by the provider runtime context: {error}. Repair the enrolled provider selection, then re-scan."
        ))
    } else if !found {
        Some(format!(
            "{provider} CLI ({bin}) not found on PATH or in the standard \
                     install dirs. Install + log in to enable verify.judge via your \
                     {provider} subscription (no API key — the CLI drives the review). \
                     Any one admitted judge rung is enough."
        ))
    } else if let Some(hint) = judge_runtime_hint(
        captions_missing,
        adapter.is_some(),
        adapter_python.is_some(),
    ) {
        Some(hint)
    } else if admission.judge_ready {
        None
    } else {
        Some(format!(
            "{} Agent Chat is checked separately. Re-scan to check again.",
            admission
                .availability_reason
                .as_deref()
                .unwrap_or("Could not check whether this agent can review exports.")
        ))
    };
    Card {
        id: format!("judge.{provider}"),
        kind: "judge".into(),
        status: admission.status,
        source: Some(if found {
            CardSource::Path
        } else {
            CardSource::Missing
        }),
        version,
        hint,
        details: json!({
            "provider": provider,
            "binary": bin,
            // Installed presence is intentionally independent from whether this
            // provider is admitted to read copied frames as a render judge.
            "found": found,
            // Kept as a compatibility alias for consumers that used the old
            // field. It now has the truthful admission meaning.
            "review_ready": admission.judge_ready,
            "judge_ready": admission.judge_ready,
            "availability_reason": admission.availability_reason,
            "adapter_runtime_ready": adapter_runtime_ready,
            "adapter": adapter.map(|p| p.display().to_string()),
            "adapter_python": adapter_python.map(|p| p.display().to_string()),
            // Where it resolved (e.g. ~/.grok/bin/grok) — null when absent.
            // Lets the UI/agent (and the agent-dropdown) see the path.
            "resolved": resolved.as_ref().map(|p| p.display().to_string()),
            "discovered": discovered.as_ref().map(|p| p.display().to_string()),
            "provider_context_error": context_error,
            "role": "render judge (verify.judge) — drives the user's own coding-agent CLI as a vision reviewer; NO API key, NO model call during admission detection",
            // The agent-chat dropdown state (3-level: absent / present-but-
            // unauthenticated / ready) + the security-posture badge — folded
            // here for the chat agents (claude/codex/grok); null for the
            // provider-specific chat wiring is attached below when available.
            "chat": chat,
        }),
    }
}

#[allow(dead_code)]
pub(crate) fn judge_cards() -> Vec<Card> {
    judge_cards_with_pool(&fast_scan::PythonScanPool::default())
}

fn judge_cards_with_pool(py_pool: &fast_scan::PythonScanPool) -> Vec<Card> {
    let (adapter, adapter_python, native_context, captions_missing) = match resolve_adapter_runtime(
        "judge/adapters/ladder_judge.py",
        crate::dispatch::configured_judge_adapter,
    ) {
        Ok(AdapterRuntime {
            script,
            python,
            native_context,
        }) => (
            script,
            python.filter(|python| py_pool.python_runnable(python)),
            native_context,
            false,
        ),
        // No captions runtime: the sidecar cannot be resolved, so neither the
        // adapter nor its Python is known. That is not a missing adapter.
        Err(error) => (
            None,
            None,
            false,
            cut_perception::is_captions_not_installed(&error),
        ),
    };
    // Run the single ladder_judge admission probe IN PARALLEL with the 4 CLI
    // version/capability/auth checks so judge cards finish in max(detect, cli)
    // instead of serializing detect before the 4 CLI threads.
    let judge_cli_path = crate::dispatch::configured_judge_cli_path();
    std::thread::scope(|scope| {
        let admission_handle =
            scope.spawn(|| match (adapter.as_deref(), adapter_python.as_deref()) {
                (Some(adapter), Some(python)) => judge_admission::probe(
                    adapter,
                    python,
                    judge_cli_path.as_deref(),
                    native_context,
                ),
                _ => judge_admission::JudgeAdmissions::Unverified,
            });
        let adapter_runtime_ready = adapter.is_some() && adapter_python.is_some();
        let cli_probes: Vec<_> = JUDGE_RUNGS
            .iter()
            .map(|&(provider, bin, vflag)| {
                scope.spawn(move || judge_cli_probe(provider, bin, vflag))
            })
            .collect();
        let admissions = admission_handle
            .join()
            .unwrap_or(judge_admission::JudgeAdmissions::Unverified);
        let cli_results: Vec<_> = cli_probes
            .into_iter()
            .map(|h| h.join().expect("doctor judge CLI probe panicked"))
            .collect();
        JUDGE_RUNGS
            .iter()
            .zip(cli_results)
            .map(|(&(provider, bin, _vflag), cli)| {
                finish_judge_card(
                    provider,
                    bin,
                    adapter.as_deref(),
                    adapter_python.as_deref(),
                    adapter_runtime_ready,
                    captions_missing,
                    &admissions,
                    cli,
                )
            })
            .collect()
    })
}

// ---------------------------------------------------------------------------
// Disk card — free space on the app-data tools volume (downloads need it)
// ---------------------------------------------------------------------------

/// Free-space card for the volume that holds the app-data tools dir (where
/// fetch_tool downloads land). Degraded under 500 MB free (an ffmpeg build
/// + its temp extraction needs headroom). Best-effort: a platform whose free
/// space we cannot read reports unknown (status ok, no false alarm).
fn disk_card() -> Card {
    let dir = cut_media::toolpath::appdata_tools_dir();
    let (free, total, probe_path) = match &dir {
        Some(d) => {
            // Probe the nearest existing ancestor (the tools dir may not exist
            // yet on a fresh install).
            let probe = nearest_existing(d);
            let (f, t) = free_total_bytes(&probe);
            (f, t, Some(probe.display().to_string()))
        }
        None => (None, None, None),
    };
    const MIN_FREE: u64 = 500 * 1024 * 1024; // 500 MB headroom for a build
    let (status, hint) = match free {
        Some(f) if f < MIN_FREE => (
            CardStatus::Degraded,
            Some(format!(
                "Only {} free on the disk where ShellX Cut keeps downloaded tools — \
                 an ffmpeg build needs about 250 MB plus room to unpack. Free up some \
                 space before downloading more tools.",
                human_bytes(f)
            )),
        ),
        _ => (CardStatus::Ok, None),
    };
    Card {
        id: "disk".into(),
        kind: "disk".into(),
        status,
        source: None,
        version: None,
        hint,
        details: json!({
            "free_bytes": free,
            "total_bytes": total,
            "free_human": free.map(human_bytes),
            "volume": probe_path,
            "min_free_bytes": MIN_FREE,
        }),
    }
}

/// The hardware-encoding card when there is no ffmpeg at all: nothing can
/// export, so it must not claim that software renders work.
const NO_FFMPEG_EXPORT_HINT: &str =
    "Exports need video processing first. Set up Video processing above; faster \
     exports are checked after that.";

/// The calm, one-line message shown when no installed ffmpeg has GPU encoders.
/// Software encoding ALWAYS works, so this is reassurance + a gentle nudge — never
/// a fault. Deliberately free of encoder acronyms, download URLs, and env-var
/// syntax: the step-by-step "how to enable" lives in `details.enable_help`,
/// rendered behind a COLLAPSED disclosure so it never becomes an always-on wall.
/// The cause (old driver, no graphics card, no encoder in the ffmpeg build) is
/// added after it by [`no_hardware_explanation`].
const NO_HW_ENCODER_HINT: &str =
    "Using the software video encoder (no GPU acceleration detected). Renders work \
     fine — just slower for large exports.";

/// Why there is no hardware encoder, split into what the card shows: the hint,
/// the "how to enable" help (each cause has its own), and ffmpeg's own error line.
struct NoHardwareExplanation {
    shortfall: cut_media::hwencode::HwShortfall,
    hint: String,
    help: String,
    technical_detail: Option<String>,
}

/// Build the explanation from the probe's diagnosis. The old advice ("install an
/// ffmpeg build with GPU encoders") is right only when the build has no hardware
/// encoder; with an encoder that cannot open, another build changes nothing and the
/// driver is what to fix.
fn no_hardware_explanation(diagnosis: &cut_media::hwencode::HwDiagnosis) -> NoHardwareExplanation {
    use cut_media::hwencode::HwShortfall;
    let shortfall = diagnosis.shortfall(None);
    let hint = match shortfall {
        HwShortfall::Unknown => NO_HW_ENCODER_HINT.to_string(),
        other => format!(
            "Using the software video encoder; renders work, just slower for large exports. \
             {} {}",
            other.reason(),
            other.action()
        ),
    };
    let help = match shortfall {
        HwShortfall::NoEncoderInBuild | HwShortfall::Unknown => gpu_enable_help().to_string(),
        other => other.action().to_string(),
    };
    NoHardwareExplanation {
        shortfall,
        hint,
        help,
        technical_detail: diagnosis.technical_detail(None),
    }
}

/// Platform-specific, plain-language steps to ENABLE GPU encoding. Surfaced ONLY
/// when no accelerated ffmpeg exists, and ONLY inside the collapsed "How to enable
/// GPU encoding" disclosure (never the default view). Points the user at the
/// panel's own "Change ffmpeg" control instead of naming the SHELLX_CUT_FFMPEG env
/// var, and spells out "NVIDIA / Intel / AMD" rather than NVENC/QSV/AMF.
fn gpu_enable_help() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "Install an ffmpeg build that includes GPU encoders (NVIDIA, Intel, or AMD): \
         the 'full' build from https://www.gyan.dev/ffmpeg/builds/ , or the 'gpl' \
         build from https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases . Then pick it \
         with the 'Change ffmpeg' button below."
    }
    #[cfg(target_os = "macos")]
    {
        "Install the complete Homebrew build (`brew install ffmpeg-full`) — it includes \
         Apple VideoToolbox GPU encoding plus Cut's required media filters — then restart \
         Cut or re-scan."
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "Install your distribution's ffmpeg (e.g. `apt install ffmpeg`) or a static \
         build with NVIDIA/VAAPI encoders from https://johnvansickle.com/ffmpeg/ , \
         then pick it with the 'Change ffmpeg' button below."
    }
}

fn gpu_encode_status(any_hw: bool) -> CardStatus {
    if any_hw {
        CardStatus::Ok
    } else {
        CardStatus::Degraded
    }
}

/// GPU/hardware video tier card (the accelerated render path). SCANS every
/// installed ffmpeg ("find any installed ffmpeg"), probing each for working HW
/// encoders + the full CUDA fast-track (a real test encode per candidate), and
/// reports the MOST CAPABLE one. Always "ok" (software encoding always works);
/// the hint is gentle guidance, not a fault:
///   • no accelerated ffmpeg anywhere → suggest the official download for the OS;
///   • a better ffmpeg exists but isn't the default → say where + how to use it;
///   • the default is already best → no hint.
/// render.final `hardware:auto` uses what the resolved binary detects; this card
/// is also how the user/agent learns a better binary is one env-var away.
fn gpu_encode_card_with_pool(
    pool: &fast_scan::FfmpegScanPool,
    defer_slow: bool,
) -> (
    Card,
    Option<(PathBuf, cut_media::hwencode::HwCaps)>,
    Option<PathBuf>,
) {
    let candidates: Vec<cut_media::hwencode::FfmpegCaps> = pool.all_candidate_caps();

    // The binary the engine uses TODAY, canonicalized so we can tell it apart
    // from a more-capable one found elsewhere.
    let resolved_path = std::fs::canonicalize(PathBuf::from(&pool.selection().program)).ok();
    let is_resolved = |c: &cut_media::hwencode::FfmpegCaps| -> bool {
        match (std::fs::canonicalize(&c.path).ok(), &resolved_path) {
            (Some(cp), Some(rp)) => &cp == rp,
            _ => false,
        }
    };

    // Best by acceleration rank; ties prefer the resolved/default binary.
    let best = candidates
        .iter()
        .cloned()
        .max_by_key(|c| (c.rank(), is_resolved(c) as u8));
    let resolved_caps = candidates.iter().find(|c| is_resolved(c)).cloned();

    let any_hw = best.as_ref().map(|b| b.hw.any()).unwrap_or(false);
    let full_fasttrack = best.as_ref().map(|b| b.cuda_filters).unwrap_or(false);
    let backend = best.as_ref().and_then(|b| b.backend());
    // Does the DEFAULT already give the best we found?
    let default_is_best = match (&best, &resolved_caps) {
        (Some(b), Some(r)) => r.rank() >= b.rank(),
        _ => false,
    };
    // Did the user explicitly pick an ffmpeg (manual override)? If so, respect it
    // — never nag them to switch (the "ask only when the user must decide" rule).
    let has_override = std::env::var(cut_media::toolpath::ENV_FFMPEG)
        .map(|v| !v.is_empty())
        .unwrap_or(false);

    // No ffmpeg anywhere: nothing renders, in software or hardware.
    let ffmpeg_missing =
        candidates.is_empty() && cut_media::toolpath::locate_media_tool("ffmpeg").is_none();

    let chosen_missing = chosen_ffmpeg::missing_chosen_path();
    let active_hw = resolved_caps
        .as_ref()
        .filter(|c| c.hw.any())
        .or_else(|| best.as_ref().filter(|c| c.hw.any()));
    let size_target = (any_hw && !ffmpeg_missing && chosen_missing.is_none())
        .then(|| active_hw.map(|c| (PathBuf::from(&c.path), c.hw.clone())))
        .flatten();
    let (size_limits, size_limits_pending, deferred_size_target, deferred_cuda_target) =
        match size_target {
            Some((ffmpeg_path, hw_caps)) if defer_slow => {
                let cuda_target = (pool.cuda_deferred()
                    && hw_caps.h264.as_deref() == Some("h264_nvenc"))
                .then(|| ffmpeg_path.clone());
                (Vec::new(), true, Some((ffmpeg_path, hw_caps)), cuda_target)
            }
            Some((ffmpeg_path, hw_caps)) => (
                cut_media::hwencode_limits::size_limits_for_cancelable(
                    &ffmpeg_path,
                    &hw_caps,
                    None,
                ),
                false,
                None,
                None,
            ),
            None => (Vec::new(), false, None, None),
        };

    // The ffmpeg the engine really uses explains why there is no hardware tier;
    // fall back to the best candidate when the default is not among the scanned.
    // Without any ffmpeg there is nothing to explain: setup comes first.
    let explanation = (!any_hw && !ffmpeg_missing).then(|| {
        let diagnosis = resolved_caps
            .as_ref()
            .or(best.as_ref())
            .map(|c| c.diagnosis.clone())
            .unwrap_or_default();
        no_hardware_explanation(&diagnosis)
    });
    let hint = if ffmpeg_missing {
        Some(NO_FFMPEG_EXPORT_HINT.to_string())
    } else if let Some(explanation) = explanation.as_ref() {
        // No accelerated ffmpeg anywhere → a calm explanation of the cause
        // (software always works). The how-to-enable steps ride in
        // details.enable_help and surface behind a collapsed disclosure.
        Some(explanation.hint.clone())
    } else if !default_is_best && !has_override {
        // A better ffmpeg exists and the user hasn't chosen one. With auto-select
        // on this never fires (the default IS the best); it only surfaces in a
        // manual/dev setup. De-jargoned: point at the panel's "Change ffmpeg"
        // control, not the raw SHELLX_CUT_FFMPEG env var.
        best.as_ref().map(|b| {
            format!(
                "A faster, hardware-accelerated ffmpeg is installed at {} ({}{}). \
                 Pick it with the 'Change ffmpeg' button below to use it for GPU renders.",
                b.path,
                b.backend().unwrap_or_else(|| "hardware".into()),
                if b.cuda_filters { " + GPU filters" } else { "" },
            )
        })
    } else {
        // Seamless: the best is already in use, OR the user made an explicit choice.
        None
    };

    let mut card = Card {
        id: "gpu-encode".into(),
        kind: "tool".into(), // grouped with the render tools (ffmpeg) in the UI
        status: gpu_encode_status(any_hw),
        source: None,
        version: backend.clone().or_else(|| Some("software".into())),
        hint,
        details: json!({
            "hardware_available": any_hw,
            // True when no ffmpeg exists: the UI says exports need setup first.
            "ffmpeg_missing": ffmpeg_missing,
            "backend": backend,
            // Full CUDA fast-track (scale_cuda/overlay_cuda + nvenc) actually runs.
            "full_fasttrack": full_fasttrack,
            // Plain-language "how to enable GPU encoding" steps — present ONLY when
            // there's no accelerated ffmpeg, so the UI shows the collapsed disclosure
            // exactly when it's actionable (null = nothing to enable).
            "enable_help": explanation.as_ref().map(|e| e.help.clone()),
            // Why there is no hardware encoder: one of switched_off | driver_too_old |
            // cannot_open | no_gpu | no_encoder_in_build | unknown (null when there is
            // one), the plain sentence, and ffmpeg's own error line for an engineer.
            "hardware_reason": explanation.as_ref().map(|e| e.shortfall),
            "hardware_reason_text": explanation.as_ref().map(|e| e.shortfall.reason()),
            "hardware_detail": explanation.as_ref().and_then(|e| e.technical_detail.clone()),
            "best_ffmpeg": best.as_ref().map(|b| b.path.clone()),
            "default_is_best": default_is_best,
            // The persisted MANUAL choice (system.set_ffmpeg), if any — the UI's
            // "Change ffmpeg" control shows/clears it. null = automatic.
            "override_setting": cut_media::toolpath::read_override_setting(),
            "h264": best.as_ref().and_then(|b| b.hw.h264.clone()),
            "hevc": best.as_ref().and_then(|b| b.hw.hevc.clone()),
            "av1": best.as_ref().and_then(|b| b.hw.av1.clone()),
            // Largest delivery size each working encoder of the ffmpeg renders use
            // accepted (UHD, DCI 4K, 8K, DCI 8K ladder), and the first it refused.
            // A render larger than that uses software and says so in its plan.
            "size_limits": size_limits,
            "size_limits_pending": size_limits_pending,
            "cuda_filters_pending": deferred_cuda_target.is_some(),
            // Every ffmpeg found + what each can do (the scan, for the UI/agent).
            "candidates": candidates.iter().map(|c| json!({
                "path": c.path,
                "version": c.version,
                "backend": c.backend(),
                "cuda_filters": c.cuda_filters,
                // libass/vidstab/zscale per candidate: WHY a render may use a different
                // ffmpeg than the fastest one — caption burn-in routes to a libass
                // build, and a color-managed render to a zscale (libzimg) build, even
                // when a faster build lacks it (toolpath::ffmpeg_for).
                "libass": c.libass,
                "vidstab": c.vidstab,
                "zscale": c.zscale,
            })).collect::<Vec<_>>(),
        }),
    };
    if let Some(chosen) = chosen_missing {
        chosen_ffmpeg::apply_missing_to_gpu_card(&mut card, &chosen);
    }
    (card, deferred_size_target, deferred_cuda_target)
}

/// Walk up from `dir` to the first ancestor that exists (so statvfs/GetDiskFree
/// has a real path to stat even before the tools dir is created).
pub(crate) fn nearest_existing(dir: &Path) -> PathBuf {
    let mut cur: &Path = dir;
    loop {
        if cur.exists() {
            return cur.to_path_buf();
        }
        match cur.parent() {
            Some(p) => cur = p,
            None => return cur.to_path_buf(),
        }
    }
}

/// Free + total bytes on the filesystem containing `path`. Platform-specific;
/// returns (None, None) where we cannot read it (never a false low-disk alarm).
#[cfg(unix)]
#[allow(clippy::unnecessary_cast)] // Field widths differ between Linux and macOS.
pub(crate) fn free_total_bytes(path: &Path) -> (Option<u64>, Option<u64>) {
    use std::os::unix::ffi::OsStrExt;
    let c = match std::ffi::CString::new(path.as_os_str().as_bytes()) {
        Ok(c) => c,
        Err(_) => return (None, None),
    };
    // SAFETY: statvfs writes into a zeroed struct we own; we only read scalar
    // fields on success. libc supplies the CORRECT per-platform struct layout -
    // the hand-rolled version sized fsblkcnt_t as u64, true on Linux but u32 on
    // macOS, which mis-aligned every field past f_frsize there (garbage counts +
    // a debug multiply-overflow panic). `as u64` normalizes the differing field
    // widths; saturating_mul is defense-in-depth so a pathological value can
    // never panic the doctor.
    // SAFETY: statvfs invariants are documented immediately above.
    unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut st) != 0 {
            return (None, None);
        }
        let bsize = if st.f_frsize != 0 {
            st.f_frsize
        } else {
            st.f_bsize
        } as u64;
        let free = (st.f_bavail as u64).saturating_mul(bsize);
        let total = (st.f_blocks as u64).saturating_mul(bsize);
        (Some(free), Some(total))
    }
}

#[cfg(windows)]
pub(crate) fn free_total_bytes(path: &Path) -> (Option<u64>, Option<u64>) {
    use std::os::windows::ffi::OsStrExt;
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    let mut free_avail: u64 = 0;
    let mut total: u64 = 0;
    let mut free_total: u64 = 0;
    // SAFETY: GetDiskFreeSpaceExW writes only the three out-params we own; the
    // path is a valid NUL-terminated wide string we just built.
    // SAFETY: Windows FFI invariants are documented immediately above.
    let ok =
        unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_avail, &mut total, &mut free_total) };
    if ok == 0 {
        (None, None)
    } else {
        (Some(free_avail), Some(total))
    }
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn free_total_bytes(_path: &Path) -> (Option<u64>, Option<u64>) {
    (None, None)
}

// Disk-free FFI: unix uses libc::statvfs (correct per-platform layout — see
// free_total_bytes); Windows uses GetDiskFreeSpaceExW below.
#[cfg(windows)]
extern "system" {
    fn GetDiskFreeSpaceExW(
        lpDirectoryName: *const u16,
        lpFreeBytesAvailableToCaller: *mut u64,
        lpTotalNumberOfBytes: *mut u64,
        lpTotalNumberOfFreeBytes: *mut u64,
    ) -> i32;
}

/// Human-readable byte count for hints (1 decimal, binary units).
fn human_bytes(n: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

// ---------------------------------------------------------------------------
// The scan
// ---------------------------------------------------------------------------

/// Run the full environment scan and build the report. `addr` is the server's
/// bind address (passed by the caller — only main.rs/dispatch know it). This is
/// the ONE place capability is computed; everything else reads the cached
/// `DoctorReport`. Cost: a handful of bounded `-version`/import spawns —
/// acceptable on startup + explicit refresh, never on the hot verb path.
/// Background-removal (matte) capability: an AI subject cutout WITHOUT a green
/// screen (`edit.matte`). Needs onnxruntime (it rides the perception venv) + the
/// 14 MB RVM model. The ffmpeg pattern: AUTODETECT → `system.setup_matte`
/// downloads the model (one click), or `system.setup_matte{path}` points at an
/// rvm `.onnx` the user already has. OPTIONAL — core editing + render work
/// without it.
fn matte_card_with_pool(
    py_pool: &fast_scan::PythonScanPool,
    candidate: Option<&std::path::Path>,
) -> Card {
    let native_context = match cut_perception::native_runtime_context() {
        Ok(context) => context,
        Err(error) => return prepared_matte_card_failure(&error.message),
    };
    if native_context.is_some() {
        return match crate::matte::native_runtime::prepared_rvm_runtime() {
            Ok(Some(runtime)) => prepared_matte_card_with_pool(&runtime, py_pool),
            Ok(None) => prepared_matte_card_failure(
                "the prepared native-runtime context disappeared while Doctor was checking RVM",
            ),
            Err(error) => prepared_matte_card_failure(&error.message),
        };
    }

    let perc_py = cut_perception::configured_sidecar_python().ok().flatten();
    let mods = perc_py
        .as_deref()
        .map(|p| {
            py_pool.probe_modules(
                p,
                &["onnxruntime", "numpy", "PIL"],
                false,
                Duration::from_secs(10),
            )
        })
        .unwrap_or_default();
    let ort_ok = mods.get("onnxruntime").copied().unwrap_or(false);
    let numpy_ok = mods.get("numpy").copied().unwrap_or(false);
    let pillow_ok = mods.get("PIL").copied().unwrap_or(false);
    let model = candidate
        .map(std::path::PathBuf::from)
        .or_else(crate::matte::read_model_setting)
        .or_else(|| crate::matte::appdata_matte_dir().map(|d| d.join("rvm.onnx")));
    let model_present = model.as_ref().map(|p| p.exists()).unwrap_or(false);
    let deps_ok = ort_ok && numpy_ok && pillow_ok;
    let ready = deps_ok && crate::matte::runtime_with_model(candidate).is_some();
    let (status, hint) = if ready {
        (CardStatus::Ok, None)
    } else if !model_present {
        (
            CardStatus::Missing,
            Some(
                "AI background removal needs its model (14 MB). Run system.setup_matte to download it \
                 (one click, no setup), or system.setup_matte{path} to point at an rvm .onnx you already \
                 have. Optional — core editing + render work without it."
                    .to_string(),
            ),
        )
    } else {
        (
            CardStatus::Degraded,
            Some(
                "The background-removal model is installed but the local runner dependencies are incomplete. \
                 Install captions or reinstall the Background Removal tool so \
                 the local runtime carries onnxruntime, numpy, and Pillow."
                    .to_string(),
            ),
        )
    };
    Card {
        id: "matte".into(),
        kind: "matte".into(),
        status,
        source: None,
        version: None,
        hint,
        details: json!({
            "onnxruntime": ort_ok,
            "numpy": numpy_ok,
            "pillow": pillow_ok,
            "model_present": model_present,
            "model_path": model.map(|p| p.display().to_string()),
            "unlocks": "AI background removal/replace (edit.matte) — no green screen",
        }),
    }
}

fn prepared_matte_card_with_pool(
    runtime: &crate::matte::native_runtime::PreparedRvmRuntime,
    py_pool: &fast_scan::PythonScanPool,
) -> Card {
    let mods = py_pool.probe_modules(
        &runtime.python,
        &["onnxruntime", "numpy", "PIL"],
        true,
        Duration::from_secs(10),
    );
    let ort_ok = mods.get("onnxruntime").copied().unwrap_or(false);
    let numpy_ok = mods.get("numpy").copied().unwrap_or(false);
    let pillow_ok = mods.get("PIL").copied().unwrap_or(false);
    let ready = ort_ok && numpy_ok && pillow_ok;
    Card {
        id: "matte".into(),
        kind: "matte".into(),
        status: if ready {
            CardStatus::Ok
        } else {
            CardStatus::Degraded
        },
        source: None,
        version: None,
        hint: (!ready).then(|| {
            "The admitted RVM model is present, but its immutable Python runtime cannot import all background-removal dependencies. Repair the prepared runtime inventory."
                .to_string()
        }),
        details: json!({
            "onnxruntime": ort_ok,
            "numpy": numpy_ok,
            "pillow": pillow_ok,
            "model_present": true,
            "model_path": runtime.model.display().to_string(),
            "prepared_runtime": {
                "contract": runtime.binding.contract,
                "manifest_sha256": runtime.binding.manifest_sha256,
                "receipt_sha256": runtime.binding.receipt_sha256,
                "model_id": runtime.binding.model_id,
                "model_sha256": runtime.binding.model_sha256,
            },
            "unlocks": "AI background removal/replace (edit.matte) — no green screen",
        }),
    }
}

fn prepared_matte_card_failure(reason: &str) -> Card {
    Card {
        id: "matte".into(),
        kind: "matte".into(),
        status: CardStatus::Degraded,
        source: None,
        version: None,
        hint: Some(format!(
            "Prepared native runtime cannot supply the pinned RVM model: {reason}. Doctor did not fall back to user settings, app-data, a download, or HTTP."
        )),
        details: json!({
            "onnxruntime": false,
            "numpy": false,
            "pillow": false,
            "model_present": false,
            "model_path": Value::Null,
            "prepared_runtime": { "rejected": true, "reason": reason },
            "unlocks": "AI background removal/replace (edit.matte) — no green screen",
        }),
    }
}

pub fn scan(addr: Option<String>) -> DoctorReport {
    scan_inner(addr, false, None).0
}

pub(crate) fn scan_fast(addr: Option<String>) -> (DoctorReport, Option<fast_scan::DeferredWork>) {
    scan_inner(addr, true, None)
}

pub(crate) fn scan_with_matte_candidate(
    addr: Option<String>,
    path: &std::path::Path,
    premium: bool,
) -> DoctorReport {
    scan_inner(addr, false, Some((path, premium))).0
}

fn scan_inner(
    addr: Option<String>,
    defer_slow: bool,
    candidate: Option<(&std::path::Path, bool)>,
) -> (DoctorReport, Option<fast_scan::DeferredWork>) {
    // Notice an ffmpeg installed or chosen since the last scan, so "Check
    // again" picks it up (and re-probes its hardware encoders) without a restart.
    if cut_media::toolpath::refresh_media_tools() {
        tracing::info!("doctor: media tools changed since the last scan");
    }
    let candidates = cut_media::toolpath::ffmpeg_candidates();
    let has_env_or_override = std::env::var_os(cut_media::toolpath::ENV_FFMPEG)
        .is_some_and(|v| !v.is_empty())
        || cut_media::toolpath::read_override_setting().is_some();
    let need_cuda_for_ranking = !defer_slow
        || (candidates.len() > 1
            && cut_media::toolpath::automatic_pick().is_on()
            && !has_env_or_override);
    let ffmpeg_pool = fast_scan::FfmpegScanPool::new(candidates, need_cuda_for_ranking);
    let python_pool = fast_scan::PythonScanPool::default();
    // Every group is observational and independent. Run them together so one
    // slow optional CLI/model never turns the total Doctor scan into the sum of
    // every individual timeout. Card order remains stable below.
    let (
        ffmpeg,
        (gpu, deferred_size_limits, deferred_cuda_filters),
        perception,
        matte,
        matte_premium_scan,
        dub,
        diarize,
        judges,
        disk,
    ) = std::thread::scope(|scope| {
        let ffmpeg = scope.spawn(|| ffmpeg_cards_with_pool(&ffmpeg_pool));
        let gpu = scope.spawn(|| gpu_encode_card_with_pool(&ffmpeg_pool, defer_slow));
        let perception = scope.spawn(|| perception_card_with_pool(&python_pool));
        let matte = scope.spawn(|| {
            matte_card_with_pool(
                &python_pool,
                candidate
                    .filter(|(_, premium)| !premium)
                    .map(|(path, _)| path),
            )
        });
        let matte_premium = scope.spawn(|| {
            premium_matte::scan_matte_premium(
                defer_slow,
                candidate
                    .filter(|(_, premium)| *premium)
                    .map(|(path, _)| path),
            )
        });
        let dub = scope.spawn(service_cards::dub_card);
        let diarize = scope.spawn(service_cards::diarize_card);
        let judges = scope.spawn(|| judge_cards_with_pool(&python_pool));
        let disk = scope.spawn(disk_card);
        (
            ffmpeg.join().expect("doctor ffmpeg probe panicked"),
            gpu.join().expect("doctor GPU probe panicked"),
            perception.join().expect("doctor perception probe panicked"),
            matte.join().expect("doctor matte probe panicked"),
            matte_premium
                .join()
                .expect("doctor premium matte probe panicked"),
            dub.join().expect("doctor dub probe panicked"),
            diarize.join().expect("doctor diarize probe panicked"),
            judges.join().expect("doctor judge group panicked"),
            disk.join().expect("doctor disk probe panicked"),
        )
    });
    let (matte_premium, deferred_matte_premium) = match matte_premium_scan {
        premium_matte::MattePremiumScan::Ready(card) => (card, None),
        premium_matte::MattePremiumScan::Deferred {
            card,
            python,
            native_context,
        } => (card.clone(), Some((python, native_context, card))),
    };
    let mut cards = Vec::new();
    cards.extend(ffmpeg);
    // Windows: Microsoft's Visual C++ runtime that captions need (vc_runtime.rs).
    cards.extend(crate::vc_runtime::doctor_card());
    cards.push(gpu);
    cards.push(perception);
    cards.push(matte);
    cards.push(matte_premium);
    // Optional remote AI microservices (dub/diarize). NEUTRAL — never factor into
    // `essential_ok` (the gate below keys only off ffmpeg), so an absent service
    // (the normal case on a plain editing box) never pops the first-run wizard.
    cards.push(dub);
    cards.push(diarize);
    cards.extend(judges);
    cards.push(disk);

    let essential_ok = essential_ok_for(&cards);

    let report = DoctorReport {
        schema: DOCTOR_SCHEMA.to_string(),
        scanned_at: chrono::Utc::now().to_rfc3339(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        availability: Some(crate::screen_record::system_availability::fixed()),
        addr,
        cards,
        essential_ok,
    };
    let deferred = fast_scan::DeferredWork {
        size_limits: deferred_size_limits,
        cuda_filters: deferred_cuda_filters,
        matte_premium: deferred_matte_premium,
    };
    (report, (!deferred.is_empty()).then_some(deferred))
}

/// A minimal, never-fails report used only if the blocking scan task itself
/// panics/cancels (it never should — every probe is best-effort). Reports os/
/// arch/version with NO cards rather than crashing the verb. The next refresh
/// recovers the full scan.
pub fn scan_minimal() -> DoctorReport {
    DoctorReport {
        schema: DOCTOR_SCHEMA.to_string(),
        scanned_at: chrono::Utc::now().to_rfc3339(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        availability: Some(crate::screen_record::system_availability::fixed()),
        addr: None,
        cards: Vec::new(),
        essential_ok: false,
    }
}

#[cfg(test)]
mod tests {
    use super::service_cards::service_card;
    use super::*;

    #[test]
    fn system_availability_is_fixed_device_free_and_additive() {
        let mut report = serde_json::to_value(scan_minimal()).unwrap();
        let facts = &report["availability"];
        for key in [
            "pause",
            "camera",
            "live_timer",
            "microphone_choice",
            "source_preview",
            "managed_motion",
        ] {
            assert!(facts[key].is_boolean(), "missing fixed fact: {key}");
        }
        assert_eq!(facts["pause"], cfg!(target_os = "macos"));
        assert_eq!(
            facts["camera"],
            cfg!(any(windows, target_os = "macos", target_os = "linux"))
        );
        assert_eq!(facts["live_timer"], cfg!(any(unix, windows)));
        assert_eq!(
            facts["microphone_choice"],
            cfg!(any(windows, target_os = "macos"))
        );
        assert_eq!(facts["managed_motion"], false);
        assert_eq!(
            facts,
            &serde_json::to_value(scan_minimal()).unwrap()["availability"]
        );
        report.as_object_mut().unwrap().remove("availability");
        assert!(
            serde_json::from_value::<DoctorReport>(report).is_ok(),
            "old reports still deserialize"
        );
    }
    #[test]
    fn stt_preference_keeps_default_and_explicit_language() {
        let (model, is_default, language) = stt_preference(None, None);
        assert_eq!(model, DEFAULT_STT_MODEL);
        assert!(is_default);
        assert_eq!(language, None);

        let (model, is_default, language) =
            stt_preference(Some("nemo-canary-1b-v2".into()), Some("lv".into()));
        assert_eq!(model, "nemo-canary-1b-v2");
        assert!(!is_default);
        assert_eq!(language.as_deref(), Some("lv"));
    }

    #[test]
    fn native_stt_preference_uses_the_effective_child_selection() {
        let persisted = (Some(DEFAULT_STT_MODEL.into()), Some("fr".into()));
        let inherited = cut_perception::EffectiveSttSelection {
            model: Some("nemo-canary-1b-v2".into()),
            language: Some("lv".into()),
        };
        let (model, is_default, language) =
            doctor_stt_preference(true, persisted.clone(), inherited.clone());
        assert_eq!(model, "nemo-canary-1b-v2");
        assert!(!is_default);
        assert_eq!(language.as_deref(), Some("lv"));

        let (model, is_default, language) = doctor_stt_preference(false, persisted, inherited);
        assert_eq!(model, DEFAULT_STT_MODEL);
        assert!(!is_default);
        assert_eq!(language.as_deref(), Some("fr"));

        let (model, is_default, language) = doctor_stt_preference(
            true,
            (None, None),
            cut_perception::EffectiveSttSelection {
                model: None,
                language: Some("lv".into()),
            },
        );
        assert_eq!(model, DEFAULT_STT_MODEL);
        assert!(
            is_default,
            "weak language must retain the default-route signal"
        );
        assert_eq!(language.as_deref(), Some("lv"));
    }

    #[test]
    fn prepared_stt_readiness_requires_admission_and_onnx_not_whisper_fallback() {
        let admitted = Ok(cut_perception::PreparedSttModel {
            model: DEFAULT_STT_MODEL.into(),
        });
        let ready = perception_stt_readiness(Some(&admitted), true, false);
        assert!(ready.ready);
        assert_eq!(ready.status, CardStatus::Ok);
        assert_eq!(ready.tier, "prepared-stt-structurally-admitted");

        let whisper_only = perception_stt_readiness(Some(&admitted), false, true);
        assert!(!whisper_only.ready);
        assert_eq!(whisper_only.status, CardStatus::Degraded);

        let unavailable = Err("prepared STT model is incomplete".to_string());
        let unavailable = perception_stt_readiness(Some(&unavailable), true, false);
        assert!(!unavailable.ready);
        assert_eq!(unavailable.tier, "prepared-stt-unavailable");
    }

    #[test]
    fn failed_primary_import_closure_needs_a_working_fallback_to_be_ready() {
        let missing_decoder = perception_stt_readiness(None, false, false);
        assert!(!missing_decoder.ready);
        assert_eq!(missing_decoder.status, CardStatus::Degraded);

        let fallback = perception_stt_readiness(None, false, true);
        assert!(fallback.ready);
        assert_eq!(fallback.engine, "whisperX (fallback)");
    }

    #[test]
    fn prepared_stt_details_do_not_claim_model_load_or_inference() {
        let admitted = Ok(cut_perception::PreparedSttModel {
            model: DEFAULT_STT_MODEL.into(),
        });
        let details = prepared_stt_details(Some(&admitted));
        assert_eq!(details["status"], "structurally-admitted");
        assert_eq!(details["model_loaded"], false);
        assert_eq!(details["inference_not_run"], true);
    }

    #[test]
    fn missing_perception_card_retains_stt_preferences() {
        let default = missing_perception_card(
            json!(null),
            Some(false),
            "missing Python",
            DEFAULT_STT_MODEL.into(),
            true,
            None,
        );
        assert_eq!(default.status, CardStatus::Missing);
        assert_eq!(
            default.details.get("stt_model").and_then(Value::as_str),
            Some(DEFAULT_STT_MODEL)
        );
        assert_eq!(
            default
                .details
                .get("stt_model_default")
                .and_then(Value::as_bool),
            Some(true)
        );
        assert!(default
            .details
            .get("stt_language")
            .is_some_and(Value::is_null));
        assert_eq!(
            default
                .details
                .get("python_configured")
                .and_then(Value::as_bool),
            Some(false)
        );

        let configured = missing_perception_card(
            json!("C:/owned/missing-python.exe"),
            None,
            "unusable Python",
            "nemo-canary-1b-v2".into(),
            false,
            Some("lv".into()),
        );
        assert_eq!(
            configured.details.get("stt_model").and_then(Value::as_str),
            Some("nemo-canary-1b-v2")
        );
        assert_eq!(
            configured
                .details
                .get("stt_model_default")
                .and_then(Value::as_bool),
            Some(false)
        );
        assert_eq!(
            configured
                .details
                .get("stt_language")
                .and_then(Value::as_str),
            Some("lv")
        );
        assert!(configured.details.get("python_configured").is_none());
    }

    /// A Mac without ffmpeg gets complete, truthful steps: where Homebrew comes
    /// from, the exact install command, and Check again (no restart).
    #[test]
    fn mac_missing_hint_is_complete_and_needs_no_restart() {
        let silicon = cut_media::tool_setup::ffmpeg_setup_guide_for("macos", "aarch64");
        let hint = ffmpeg_missing_hint_for("ffmpeg", &silicon);
        assert!(hint.contains("Download"), "{hint}");
        assert!(hint.contains("Martin Riedl"), "{hint}");
        assert!(hint.contains("Homebrew"), "{hint}");
        assert!(!hint.contains("restart"), "{hint}");
        let intel = cut_media::tool_setup::ffmpeg_setup_guide_for("macos", "x86_64");
        let hint = ffmpeg_missing_hint_for("ffmpeg", &intel);
        assert!(hint.contains("https://brew.sh"), "{hint}");
        assert!(
            hint.contains("/usr/local/bin/brew install ffmpeg-full"),
            "{hint}"
        );
        assert!(hint.contains("Check again"), "{hint}");
        assert!(!hint.contains("restart"), "{hint}");
        assert!(
            !hint.contains("Download"),
            "no download exists on Intel Macs"
        );
        let linux_arm = cut_media::tool_setup::ffmpeg_setup_guide_for("linux", "aarch64");
        assert!(!ffmpeg_missing_hint_for("ffmpeg", &linux_arm).contains("Download"));
    }

    /// With no ffmpeg at all the hardware-encoding card must not claim that
    /// renders work in software.
    #[test]
    fn no_ffmpeg_export_hint_does_not_claim_renders_work() {
        assert!(!NO_FFMPEG_EXPORT_HINT.contains("work"));
        assert!(NO_FFMPEG_EXPORT_HINT.contains("Video processing"));
    }

    /// The capability note names exactly the missing feature(s), frames ffmpeg
    /// as the user's external tool, states the license type, and never gates on it.
    #[test]
    fn ffmpeg_capability_hint_names_missing_features() {
        // Param order: (libass, libvidstab, zscale, libx265, vp9, av1). All-capable
        // except the one under test, so only that feature is named.
        let no_ass = ffmpeg_capability_hint(false, true, true, true, true, true);
        assert!(no_ass.contains("caption burn-in (libass)"));
        assert!(!no_ass.contains("libvidstab)")); // vidstab present → not named
        let no_stab = ffmpeg_capability_hint(true, false, true, true, true, true);
        assert!(no_stab.contains("video stabilize (libvidstab)"));
        assert!(!no_stab.contains("libass)"));
        let neither = ffmpeg_capability_hint(false, false, true, true, true, true);
        assert!(neither.contains("libass") && neither.contains("libvidstab"));
        // Color management: a missing libzimg/zscale is named AND carries the explicit
        // "color-managed (rec2020) renders will fail" warning with a fix-it source.
        let no_zscale = ffmpeg_capability_hint(true, true, false, true, true, true);
        assert!(no_zscale.contains("color-managed (rec2020) render (libzimg/zscale)"));
        assert!(no_zscale.contains("color-managed (rec2020) renders will fail"));
        assert!(no_zscale.contains("libzimg/zscale"));
        assert!(no_zscale.contains("ffmpeg-full"));
        // When zscale IS present the hard-fail warning is absent (no false alarm).
        assert!(!no_ass.contains("color-managed (rec2020) renders will fail"));
        // Missing software encoders are named too (HEVC/VP9/AV1 export).
        let no_hevc = ffmpeg_capability_hint(true, true, true, false, true, true);
        assert!(no_hevc.contains("HEVC export (libx265)"));
        assert!(!no_hevc.contains("libass)") && !no_hevc.contains("libvidstab)"));
        let no_av1 = ffmpeg_capability_hint(true, true, true, true, true, false);
        assert!(no_av1.contains("AV1 export (libsvtav1)"));
        // External-tool framing + license info + no gating, on every variant.
        for h in [&no_ass, &no_stab, &neither, &no_zscale, &no_hevc, &no_av1] {
            assert!(h.contains("external tool"));
            assert!(h.contains("GPL"));
            assert!(h.contains("your choice"));
        }
    }

    #[test]
    fn report_serializes_camel_and_has_all_card_kinds() {
        let r = scan(Some("127.0.0.1:6166".into()));
        assert_eq!(r.schema, DOCTOR_SCHEMA);
        // Every expected card id is present (contract tripwire).
        let ids: Vec<&str> = r.cards.iter().map(|c| c.id.as_str()).collect();
        for want in [
            "ffmpeg",
            "ffprobe",
            "perception",
            // Optional remote AI microservices (audio.dub / media.diarize).
            "dub",
            "diarize",
            "judge.claude",
            "judge.codex",
            "judge.antigravity",
            "judge.grok",
            "disk",
        ] {
            assert!(ids.contains(&want), "missing card {want}; got {ids:?}");
        }
        // The four kinds the UI groups by.
        let kinds: std::collections::HashSet<&str> =
            r.cards.iter().map(|c| c.kind.as_str()).collect();
        for k in ["tool", "perception", "judge", "disk"] {
            assert!(kinds.contains(k), "missing kind {k}");
        }
        // JSON round-trips and status serializes lowercase.
        let j = serde_json::to_string(&r).unwrap();
        assert!(j.contains("\"schema\":\"shellx-cut/doctor/1\""));
        // status enum lowercase.
        let _: DoctorReport = serde_json::from_str(&j).unwrap();
    }

    #[test]
    fn judge_hint_names_missing_captions_not_a_missing_adapter() {
        let hint = judge_runtime_hint(true, false, false).expect("a hint");
        assert!(hint.contains("Install captions"), "{hint}");
        assert!(hint.contains("system.setup_perception"), "{hint}");
        assert!(hint.contains("Settings > AI & transcription"), "{hint}");
        assert!(!hint.contains("Environment"), "{hint}");
        assert!(!hint.contains("Reinstall"), "{hint}");
        assert!(!hint.contains("adapter is missing"), "{hint}");
        // An adapter that is really absent keeps the reinstall advice.
        let real = judge_runtime_hint(false, false, true).expect("a hint");
        assert!(real.contains("Reinstall ShellX Cut"), "{real}");
        // Adapter present, Python absent: Install captions too.
        let py = judge_runtime_hint(false, true, false).expect("a hint");
        assert!(py.contains("Install captions"), "{py}");
        assert_eq!(judge_runtime_hint(false, true, true), None);
    }

    #[test]
    fn grok_card_replaced_gemini() {
        // The rung set mirrors shellX's providers: grok is a
        // first-class rung; the legacy gemini card is GONE entirely.
        let cards = judge_cards();
        assert!(
            cards.iter().any(|c| c.id == "judge.grok"),
            "judge.grok card missing"
        );
        assert!(
            !cards.iter().any(|c| c.id == "judge.gemini"),
            "judge.gemini must be removed, not kept alongside grok"
        );
    }

    #[test]
    fn judge_cards_carry_chat_agent_state_and_posture() {
        // The agent-dropdown reads the 3-level chat state folded into the judge
        // cards: installed / wired / authenticated (yes|no|unknown) / ready + the
        // launch posture — for each detectable chat-agent CLI.
        let cards = judge_cards();
        for (id, posture) in [
            (
                "judge.claude",
                crate::chat::broker::CONTAINED_CLAUDE_CAPABILITY_POSTURE,
            ),
            (
                "judge.codex",
                "native CLI: disposable workspace with automatic approval review",
            ),
            (
                "judge.grok",
                "isolated turn: only Cut MCP, existing Grok login",
            ),
            (
                "judge.antigravity",
                "sandboxed unattended turn: disposable Cut-only MCP plugin",
            ),
        ] {
            let c = cards.iter().find(|c| c.id == id).expect("chat-agent card");
            let chat = &c.details["chat"];
            assert!(chat.is_object(), "{id} must carry a chat-state block");
            assert!(chat["capability_verified"].is_boolean());
            if chat["capability_verified"] == serde_json::json!(true) {
                assert_eq!(chat["posture"], posture, "{id} posture tag");
                assert_eq!(chat["wired"], serde_json::json!(true), "{id} wired state");
            } else {
                assert_eq!(
                    chat["wired"],
                    serde_json::json!(false),
                    "{id} disabled state"
                );
                if chat["installed"] == serde_json::json!(true) {
                    assert_eq!(
                        chat["posture"],
                        "disabled: required Agent Chat capability flags are unavailable"
                    );
                } else {
                    assert_eq!(chat["posture"], posture, "{id} absent posture tag");
                }
            }
            assert!(chat["installed"].is_boolean());
            assert!(chat["ready"].is_boolean());
            let auth = chat["authenticated"].as_str().unwrap();
            assert!(
                ["yes", "no", "unknown"].contains(&auth),
                "{id} authenticated must be tri-state, got {auth}"
            );
            // ready is never asserted off an UNCONFIRMED auth.
            if auth != "yes" {
                assert_eq!(
                    chat["ready"],
                    serde_json::json!(false),
                    "{id} not ready unless auth=yes"
                );
            }
        }
    }

    #[test]
    fn antigravity_auth_is_capability_driven_not_credential_path_pinned() {
        let (state, detail) = chat_auth_state("antigravity", Some(std::path::Path::new("agy")));
        assert_eq!(state, "unknown");
        assert!(detail.contains("real turn"));
    }

    #[cfg(unix)]
    #[test]
    fn rejected_provider_context_skips_legacy_status_and_auth_fallback() {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;

        let fixture = tempfile::Builder::new()
            .prefix("doctor-rejected-provider-")
            .tempdir_in(crate::provider_runtime::test_fixture_root())
            .unwrap();
        let marker = fixture.path().join("status-probe-ran");
        let executable = fixture.path().join("unadmitted-claude");
        std::fs::write(
            &executable,
            format!(
                "#!/bin/sh\ntouch '{}'\nprintf 'logged in\\n'\n",
                marker.display()
            ),
        )
        .unwrap();
        let mut permissions = std::fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o700);
        std::fs::set_permissions(&executable, permissions).unwrap();

        let home = fixture.path().join("canonical-home");
        let document = serde_json::json!({
            "schema": "release-runner.provider-runtime/v1",
            "admission": {
                "schema": "release-runner.provider-runtime/v1",
                "resourceLease": "provider-login:test:antigravity",
                "enrollment": {
                    "id": "doctor-antigravity",
                    "provider": "antigravity",
                    "userIdentity": "uid:1000",
                    "executable": {
                        "path": fixture.path().join("selected-antigravity"),
                        "sha256": "a".repeat(64)
                    },
                    "runtimeCode": [],
                    "canonicalEnvironment": { "home": home }
                }
            },
            "effectiveEnvironment": {
                "HOME": fixture.path().join("canonical-home"),
                "PATH": fixture.path().join("provider-bin")
            }
        });
        let mut context = tempfile::NamedTempFile::new_in(fixture.path()).unwrap();
        context
            .write_all(serde_json::to_string(&document).unwrap().as_bytes())
            .unwrap();
        context.flush().unwrap();
        let _context =
            crate::provider_runtime::install_test_provider_context(context.path().as_os_str());
        let context_error = crate::chat::provider_child_command("claude")
            .expect_err("selected Claude must be absent from the valid Antigravity context");

        let block = chat_agent_block(
            "claude",
            false,
            Some(&executable),
            None,
            Some(&context_error),
            false,
        );
        assert_eq!(block["authenticated"], "unknown");
        assert!(block["auth_detail"]
            .as_str()
            .unwrap()
            .contains("did not admit claude"));
        assert!(!marker.exists(), "unadmitted status executable was invoked");
    }

    #[test]
    fn same_capabilities_ignores_timestamp() {
        let a = scan(None);
        let mut b = a.clone();
        b.scanned_at = "different".into();
        assert!(
            a.same_capabilities(&b),
            "timestamp must not count as a change"
        );
        // Flipping a status IS a change.
        b.cards[0].status = match b.cards[0].status {
            CardStatus::Ok => CardStatus::Missing,
            _ => CardStatus::Ok,
        };
        assert!(!a.same_capabilities(&b));
    }

    #[test]
    fn human_bytes_scales() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert!(human_bytes(3 * 1024 * 1024 * 1024).ends_with("GiB"));
    }

    #[test]
    fn python_import_snippet_quotes_module_name() {
        let snippet = python_imports_snippet(&["PIL.Image"]).expect("valid module");
        assert!(snippet.contains("importlib.import_module"));
        assert!(snippet.contains("\"PIL.Image\""));
        let closure = python_imports_snippet(&["onnx_asr", "onnxruntime", "numpy", "soundfile"])
            .expect("valid base STT closure");
        assert_eq!(closure.matches("importlib.import_module").count(), 4);
        for module in ["onnx_asr", "onnxruntime", "numpy", "soundfile"] {
            assert!(closure.contains(&format!("\"{module}\"")));
        }
        assert!(python_imports_snippet(&[]).is_none());
        assert!(python_imports_snippet(&["soundfile", "os; import subprocess"]).is_none());
        assert!(python_imports_snippet(&["os; import subprocess"]).is_none());
        assert!(python_imports_snippet(&["../bad"]).is_none());
    }

    /// The new `Unknown` ("unverified") status is the honest middle state a
    /// timed-out probe degrades to — it serializes lowercase (the UI mirror in
    /// doctor.ts adds 'unknown' to CardStatus) and is explicitly NOT a confirmed
    /// absence, so it must not gate the first-run wizard.
    /// The ffmpeg card reads the FFmpeg 9 `-filters` listing (two-character
    /// flags column) with the same parser as the per-candidate scan.
    #[cfg(unix)]
    #[test]
    fn ffmpeg_card_reads_the_ffmpeg_9_filter_listing() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("ffmpeg");
        std::fs::write(
            &fake,
            "#!/bin/sh\nprintf 'Filters:\\n .. ass               V->V  x\\n \
             .. vidstabtransform  V->V  x\\n .S zscale            V->V  x\\n'\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut caps = ffmpeg_filter_caps(fake.as_os_str());
        for _ in 0..5 {
            if caps.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            caps = ffmpeg_filter_caps(fake.as_os_str());
        }
        assert_eq!(caps, Some((true, true, true)));
    }

    /// An absent ffmpeg or ffprobe is MISSING (never an unverified timeout),
    /// and either one missing turns the essential gate off — the condition the
    /// UI opens the first-run wizard on. Uses a real spawn of a program that
    /// does not exist, so it covers each platform's error path.
    #[test]
    fn an_absent_media_tool_is_missing_and_closes_the_essential_gate() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["ffmpeg", "ffprobe", "ffmpeg.exe", "ffprobe.exe"] {
            let outcome = probe_essential_version(dir.path().join(name).as_os_str());
            assert!(
                matches!(outcome, ProbeOutcome::NotFound),
                "{name}: {outcome:?}"
            );
        }
        let missing_ffmpeg = media_tool_card("ffmpeg", dir.path().join("ffmpeg").into_os_string());
        assert_eq!(missing_ffmpeg.status, CardStatus::Missing);
        let missing_ffprobe =
            media_tool_card("ffprobe", dir.path().join("ffprobe").into_os_string());
        assert_eq!(missing_ffprobe.status, CardStatus::Missing);

        let with = |status: CardStatus, id: &str| Card {
            status,
            ..media_tool_card(id, dir.path().join(id).into_os_string())
        };
        assert!(!essential_ok_for(&[
            missing_ffmpeg.clone(),
            missing_ffprobe.clone()
        ]));
        assert!(!essential_ok_for(&[
            missing_ffmpeg,
            with(CardStatus::Ok, "ffprobe")
        ]));
        assert!(!essential_ok_for(&[
            with(CardStatus::Ok, "ffmpeg"),
            missing_ffprobe
        ]));
        assert!(essential_ok_for(&[
            with(CardStatus::Ok, "ffmpeg"),
            with(CardStatus::Ok, "ffprobe")
        ]));
        // An unverified (timed-out) probe stays non-blocking, as before.
        assert!(essential_ok_for(&[
            with(CardStatus::Unknown, "ffmpeg"),
            with(CardStatus::Degraded, "ffprobe")
        ]));
    }

    #[test]
    fn unknown_status_is_honest_middle_state() {
        // Serializes/deserializes lowercase, matching doctor.ts's CardStatus union.
        let j = serde_json::to_string(&CardStatus::Unknown).unwrap();
        assert_eq!(j, "\"unknown\"");
        let back: CardStatus = serde_json::from_str("\"unknown\"").unwrap();
        assert_eq!(back, CardStatus::Unknown);
        // The essential-gate rule (scan()'s `!matches!(status, Missing)`): ONLY a
        // CONFIRMED-missing essential pops the wizard. Ok / Degraded / Unknown (a
        // timed-out probe) all keep essential_ok TRUE, so a transient slow probe
        // never auto-pops the wizard.
        for s in [CardStatus::Ok, CardStatus::Degraded, CardStatus::Unknown] {
            assert!(
                !matches!(s, CardStatus::Missing),
                "{s:?} must not read as the essential-missing blocker"
            );
        }
        assert!(matches!(CardStatus::Missing, CardStatus::Missing));
    }

    #[test]
    fn gpu_encode_without_hardware_is_degraded_not_ok() {
        assert_eq!(gpu_encode_status(false), CardStatus::Degraded);
        assert_eq!(gpu_encode_status(true), CardStatus::Ok);
    }

    /// `probe_exec` distinguishes a confirmed absence (spawn failed —
    /// the only outcome that may read as Missing) from the other outcomes. A name
    /// that resolves on no PATH fails the spawn ⇒ `NotFound`, never `Timeout`.
    #[test]
    fn probe_exec_spawn_failure_is_notfound() {
        let missing = probe_exec(
            std::ffi::OsStr::new("shellx-cut-no-such-binary-zzz-9f3"),
            &["--version"],
            Duration::from_secs(2),
        );
        assert_eq!(
            missing,
            ProbeOutcome::NotFound,
            "a binary that cannot spawn is a CONFIRMED absence, not a timeout"
        );
        // version_line collapses any non-Ran outcome to None (existing contract).
        assert!(version_line(
            std::ffi::OsStr::new("shellx-cut-no-such-binary-zzz-9f3"),
            &["--version"],
            Duration::from_secs(2),
        )
        .is_none());
    }

    /// An OPTIONAL remote service (dub/diarize) that can't be reached must read as
    /// the NEUTRAL `Unknown` — NEVER `Missing` (which would look like a broken
    /// essential and is dishonest for a service that's normally absent). Probing a
    /// loopback port nothing listens on refuses INSTANTLY (no timeout), so this is
    /// fast + deterministic.
    #[test]
    fn optional_service_unreachable_reads_unknown_not_missing() {
        let c = service_card(
            "dub",
            "http://127.0.0.1:1".to_string(),
            false,
            "dubbing (OmniVoice TTS)",
            "audio.dub",
            "CUT_DUB_ENDPOINT",
            "OmniVoice TTS",
            false,
        );
        assert_eq!(c.kind, "service");
        assert_eq!(c.id, "dub");
        assert_eq!(
            c.status,
            CardStatus::Unknown,
            "an unreachable optional service must be Unknown, not Missing"
        );
        // The three load-bearing facts an agent reads.
        assert_eq!(c.details["endpoint"], "http://127.0.0.1:1");
        assert_eq!(c.details["secret_set"], json!(false));
        assert_eq!(c.details["reachable"], json!(false));
        assert_eq!(c.details["model"], json!("OmniVoice TTS"));
        assert_eq!(c.details["runner_available"], json!(false));
        assert_eq!(c.details["optional"], json!(true));
        // No install verb — the hint guides ONLY the endpoint env var.
        let hint = c.hint.as_deref().unwrap_or("");
        assert!(
            hint.contains("CUT_DUB_ENDPOINT"),
            "hint must name the endpoint env var"
        );
        assert!(
            !hint.contains("setup_dub"),
            "there is NO setup_dub verb to suggest"
        );

        // diarize mirrors dub (different defaults), with its secret reported set.
        let d = service_card(
            "diarize",
            "http://127.0.0.1:1".to_string(),
            true,
            "speaker diarization",
            "media.diarize",
            "CUT_DIARIZE_ENDPOINT",
            "Sortformer v2",
            true,
        );
        assert_eq!(d.status, CardStatus::Unknown);
        assert_eq!(d.details["secret_set"], json!(true));
        assert_eq!(d.details["runner_available"], json!(true));
    }

    #[test]
    fn optional_service_needs_both_health_and_local_connector() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind test service");
        let addr = listener.local_addr().expect("test service address");
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().expect("accept health request");
                let mut request = [0_u8; 1024];
                let size = stream.read(&mut request).expect("read health request");
                assert!(String::from_utf8_lossy(&request[..size]).starts_with("GET /health "));
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK",
                    )
                    .expect("write health response");
            }
        });

        let card = |runner_available| {
            service_card(
                "dub",
                format!("http://{addr}"),
                false,
                "dubbing (OmniVoice TTS)",
                "audio.dub",
                "CUT_DUB_ENDPOINT",
                "OmniVoice TTS",
                runner_available,
            )
        };
        let missing_connector = card(false);
        assert_eq!(missing_connector.status, CardStatus::Unknown);
        assert_eq!(missing_connector.details["reachable"], json!(true));
        assert_eq!(missing_connector.details["runner_available"], json!(false));
        assert!(missing_connector
            .hint
            .unwrap_or_default()
            .contains("perception connector"));

        let ready = card(true);
        assert_eq!(ready.status, CardStatus::Ok);
        assert_eq!(ready.details["reachable"], json!(true));
        assert_eq!(ready.details["runner_available"], json!(true));
        assert!(ready.hint.is_none());
        server.join().expect("complete health responses");
    }

    /// A stale service proxy can accept TCP and then reset before returning an
    /// HTTP health response. That must not read as "reachable" in Environment.
    #[test]
    fn optional_service_resetting_connection_is_not_reachable() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind test listener");
        let addr = listener.local_addr().expect("test listener address");
        std::thread::spawn(move || {
            for _ in 0..3 {
                if let Ok((stream, _)) = listener.accept() {
                    drop(stream);
                }
            }
        });

        let c = service_card(
            "diarize",
            format!("http://{addr}"),
            false,
            "speaker diarization",
            "media.diarize",
            "CUT_DIARIZE_ENDPOINT",
            "Sortformer v2",
            true,
        );
        assert_eq!(c.status, CardStatus::Unknown);
        assert_eq!(c.details["reachable"], json!(false));
    }

    fn encoder_failure(
        encoder: &str,
        kind: cut_media::hwencode::EncoderFailureKind,
        detail: &str,
    ) -> cut_media::hwencode::EncoderFailure {
        cut_media::hwencode::EncoderFailure {
            encoder: encoder.into(),
            kind,
            detail: Some(detail.into()),
        }
    }

    /// An ffmpeg that has the NVIDIA encoder on a machine whose driver is too old
    /// is told to update the driver, with ffmpeg's own line kept as technical
    /// detail, and is not sent to download another ffmpeg.
    #[test]
    fn no_hardware_explanation_blames_an_old_driver_not_the_ffmpeg_build() {
        use cut_media::hwencode::{EncoderFailureKind, HwDiagnosis, HwShortfall};
        let diagnosis = HwDiagnosis {
            disabled_by_setting: false,
            failures: vec![
                encoder_failure(
                    "h264_nvenc",
                    EncoderFailureKind::DriverTooOld,
                    "Driver does not support the required nvenc API version. Required: 13.1 Found: 13.0",
                ),
                encoder_failure("h264_qsv", EncoderFailureKind::NoDevice, "no device"),
            ],
        };
        let explanation = no_hardware_explanation(&diagnosis);
        assert_eq!(explanation.shortfall, HwShortfall::DriverTooOld);
        assert!(explanation.hint.contains("Update the graphics driver"));
        assert!(!explanation.hint.contains("ffmpeg build"));
        assert!(!explanation.help.contains("gyan.dev"));
        assert!(explanation.help.contains("Update the graphics driver"));
        assert!(explanation
            .technical_detail
            .as_deref()
            .is_some_and(|d| d.contains("Found: 13.0")));
    }

    /// With no hardware encoder in the build the old advice stays: pick an ffmpeg
    /// that has GPU encoders.
    #[test]
    fn no_hardware_explanation_keeps_the_build_advice_when_the_build_lacks_encoders() {
        use cut_media::hwencode::{EncoderFailureKind, HwDiagnosis, HwShortfall};
        let diagnosis = HwDiagnosis {
            disabled_by_setting: false,
            failures: vec![encoder_failure(
                "h264_nvenc",
                EncoderFailureKind::NotInBuild,
                "Unknown encoder 'h264_nvenc'",
            )],
        };
        let explanation = no_hardware_explanation(&diagnosis);
        assert_eq!(explanation.shortfall, HwShortfall::NoEncoderInBuild);
        assert!(explanation.hint.contains("no hardware video encoder"));
        assert_eq!(explanation.help, gpu_enable_help());
        assert_eq!(explanation.technical_detail, None);
    }

    /// No graphics card is its own message.
    #[test]
    fn no_hardware_explanation_names_a_missing_graphics_card() {
        use cut_media::hwencode::{EncoderFailureKind, HwDiagnosis, HwShortfall};
        let diagnosis = HwDiagnosis {
            disabled_by_setting: false,
            failures: vec![encoder_failure(
                "h264_nvenc",
                EncoderFailureKind::NoDevice,
                "Cannot load libcuda.so.1",
            )],
        };
        let explanation = no_hardware_explanation(&diagnosis);
        assert_eq!(explanation.shortfall, HwShortfall::NoGpu);
        assert!(explanation.hint.contains("No graphics card"));
        assert!(explanation
            .technical_detail
            .as_deref()
            .is_some_and(|d| d.contains("libcuda")));
    }
}
