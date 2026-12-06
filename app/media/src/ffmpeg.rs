//! ffmpeg.rs — subprocess plumbing for ffmpeg/ffprobe (media-engine contract).
//!
//! Role: the ONLY place that spawns ffmpeg/ffprobe. Centralizes binary
//! discovery, deterministic flag policy, stderr capture (for actionable
//! CutError causes) and progress parsing.
//! Dependencies: std::process, cut-core (CutError). Primary callers:
//! probe.rs, proxy.rs, render.rs, frame extraction.

use cut_core::{error_codes, CutError};
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

mod decode_counts;
pub use decode_counts::ffprobe_decode_counts;
pub mod escape;
mod graph_file;
#[cfg(test)]
mod input_policy_tests;
mod process;
#[cfg(test)]
mod real_tool_escape_tests;
#[doc(hidden)]
pub use process::attach_cleanup_failure;
pub(crate) use process::bounded_current_control;
pub(crate) use process::current_render_process_control;
pub(crate) use process::scoped_render_process_control;
pub use process::{
    run_bounded_command, run_owned_command, run_owned_command_with_input,
    run_owned_command_with_stdout_lines, with_render_process_control, OwnedProcessControl,
    ProcessStderrLineObserver, ProcessStdoutLineObserver, RenderProcessControl,
};

/// Flags applied to EVERY encode for determinism (media-engine contract): no wall-clock
/// metadata, bitexact where possible. Same input + EDL ⇒ same output hash.
pub const DETERMINISM_FLAGS: &[&str] = &[
    "-map_metadata",
    "-1",
    "-fflags",
    "+bitexact",
    "-flags:v",
    "+bitexact",
    "-flags:a",
    "+bitexact",
];

/// AVIO protocols needed by local media, generated concat lists and pipes.
/// Keep network transports out even when a local playlist names one.
pub const LOCAL_INPUT_PROTOCOLS: &str = "file,pipe,crypto,data";

/// Self-contained editing media only. FFmpeg checks this before opening a
/// demuxer, so an HLS/concat manifest cannot open its referenced local files.
/// Names are demuxer identities, not filename extensions. Unknown names in a
/// build do not enable additional formats; unsupported inputs fail closed.
pub const LOCAL_INPUT_FORMATS: &str = "mov,matroska,webm,avi,asf,mpeg,mpegts,mpegtsraw,mxf,flv,ogg,flac,wav,aiff,mp3,aac,ac3,eac3,dts,amr,au,caf,wv,ape,tta,mpc,mpc8,loas,png_pipe,jpeg_pipe,jpegls_pipe,bmp_pipe,webp_pipe,tiff_pipe,jpegxl_pipe,exr_pipe,dpx_pipe,ppm_pipe,pgm_pipe,pbm_pipe,pam_pipe,pcx_pipe,tga_pipe,image2,gif,apng,ico,rawvideo,s16le,lavfi";

const FORMAT_PROBE_OUTPUT_CAP_BYTES: usize = 8 * 1024;

/// ffmpeg program path. Delegates to [`crate::toolpath::ffmpeg`]: resolves
/// a CONFIGURED / BUNDLED / app-data ffmpeg before falling back to PATH, so the
/// cold Windows install finds the downloaded/bundled binary instead of assuming
/// one is on PATH. Returns an OsString (full path or bare "ffmpeg") — every
/// call site passes it straight to `Command::new`, so no call site changes.
pub fn ffmpeg_bin() -> OsString {
    crate::toolpath::ffmpeg()
}

/// ffprobe program path (same resolution as [`ffmpeg_bin`]).
pub fn ffprobe_bin() -> OsString {
    crate::toolpath::ffprobe()
}

/// ffmpeg program path for a render whose `args` may need a FEATURE-specific build.
/// Scans the filter graph for caption burn-in (`ass=filename=`/`subtitles=`),
/// stabilize (`vidstab*`) and color management (`zscale` — the colorspace hop
/// render::colorspace_filter emits when the project working/output space or a tagged
/// clip input ≠ rec709); when present it resolves a libass/vidstab/libzimg-capable
/// ffmpeg via [`crate::toolpath::ffmpeg_for`] — so on a box whose FASTEST ffmpeg
/// lacks the library (Homebrew 8.x dropped libass AND libzimg) the render still
/// runs on a capable build instead of silently dropping the caption (libass) or
/// hard-failing exit-8 with "No such filter: 'zscale'" (libzimg). No feature filter
/// in the graph ⇒ the normal [`ffmpeg_bin`] (auto-best-HW), so a plain render with
/// NO color hop keeps hardware accel and never forces a zscale-capable build.
///
/// Self-contained seam: EVERY render funnels through `run_ffmpeg` / `render_command`,
/// and the filtergraph is passed INLINE as `-filter_complex` (render::graph_args), so
/// routing the binary here means no render call site has to thread feature context.
/// (Fixes the macOS caption-burn-in regression + the color-managed
/// rec2020 exit-8 render failure.)
fn ffmpeg_bin_for_args(args: &[String]) -> Result<OsString, CutError> {
    let mut filters = Vec::new();
    let mut sdr_av1 = false;
    for feature in render_features(args) {
        match feature {
            RenderFeature::Filter(filter) => filters.push(filter),
            RenderFeature::SdrAv1 => sdr_av1 = true,
        }
    }
    if sdr_av1 {
        return crate::toolpath::ffmpeg_for_av1(&filters).ok_or_else(missing_av1_error);
    }
    Ok(if filters.is_empty() {
        ffmpeg_bin()
    } else {
        crate::toolpath::ffmpeg_for(&filters)
    })
}

fn missing_av1_error() -> CutError {
    CutError::new(
        error_codes::TOOL_MISSING,
        "AV1 export needs FFmpeg with the libsvtav1 encoder",
        "Cut could not find an allowed FFmpeg build with the AV1 encoder and the filters this export needs.",
    )
    .with_suggested_action(
        "Choose or install an FFmpeg build with libsvtav1 in Settings > Video tool. If FFmpeg is configured externally, update that choice, then retry the export.",
    )
    .with_requirement("ffmpeg")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenderFeature {
    Filter(crate::toolpath::FfmpegFeature),
    SdrAv1,
}

fn render_features(args: &[String]) -> Vec<RenderFeature> {
    use crate::toolpath::FfmpegFeature;
    let needs = |needle: &str| args.iter().any(|a| a.contains(needle));
    let mut feats = Vec::new();
    if needs("ass=filename=") || needs("subtitles=") {
        feats.push(RenderFeature::Filter(FfmpegFeature::Libass));
    }
    if needs("vidstab") {
        feats.push(RenderFeature::Filter(FfmpegFeature::Vidstab));
    }
    // A `zscale` colorspace hop is present ONLY for a color-managed render (working/
    // output/input space ≠ rec709). A default rec709 render emits no hop → no zscale
    // in args → plain ffmpeg_bin(), so it is never forced onto a zscale build.
    if needs("zscale") {
        feats.push(RenderFeature::Filter(FfmpegFeature::Zscale));
    }
    if args
        .windows(2)
        .any(|a| a[0] == "-pix_fmt" && a[1] == "yuv420p10le")
    {
        if args.windows(2).any(|a| a[0] == "-c:v" && a[1] == "libx265") {
            feats.push(RenderFeature::Filter(FfmpegFeature::X26510Bit));
        } else if args
            .windows(2)
            .any(|a| a[0] == "-c:v" && a[1] == "libsvtav1")
        {
            feats.push(RenderFeature::Filter(FfmpegFeature::SvtAv110Bit));
        }
    } else if args
        .windows(2)
        .any(|a| a[0] == "-c:v" && a[1] == "libsvtav1")
    {
        feats.push(RenderFeature::SdrAv1);
    }
    feats
}

/// Strip the Windows verbatim-path prefix before handing a path to ffmpeg.
///
/// Rust/Windows file APIs accept `\\?\C:\…` and `\\?\UNC\server\share\…`,
/// but ffmpeg's own URL/path parser does not consistently accept those forms.
/// In particular, segmented renders fail to open both their concat list and
/// the segment files named inside it. Keep ordinary arguments unchanged.
fn normalize_ffmpeg_arg(arg: &str) -> String {
    if let Some(path) = arg.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{path}");
    }
    arg.strip_prefix(r"\\?\").unwrap_or(arg).to_string()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputMode {
    /// Imported or single media files: `image2` must read the literal path.
    Literal,
    /// Cut-owned concat manifest (`render.rs`, `draft_preview.rs`).
    OwnedConcat,
    /// Cut-owned numbered image sequence (`render.storyboard`).
    OwnedImageSequence,
}

/// True when `arg` contains characters FFmpeg's `image2` demuxer interprets as
/// printf sequences (`%`) or filename globs (`*`, `?`, `[`). Assumes `\\?\` has
/// already been stripped by [`normalize_ffmpeg_arg`].
fn has_image2_pattern_chars(arg: &str) -> bool {
    arg != "-" && arg.bytes().any(|b| matches!(b, b'%' | b'*' | b'?' | b'['))
}

/// Identify the literal file's demuxer before deciding whether FFmpeg needs
/// image2's private `-pattern_type none` option. An undecidable answer must
/// stop the operation before FFmpeg can interpret the name as a sequence.
fn probe_selects_image2(path: &Path) -> Result<bool, CutError> {
    let control = process::bounded_current_control(std::time::Duration::from_secs(60));
    let answer = probe_literal_format(path, &[], &control)?;
    Ok(answer.split(',').any(|name| name == "image2"))
}

pub(crate) fn probe_literal_format(
    path: &Path,
    probe_args: &[&str],
    control: &OwnedProcessControl,
) -> Result<String, CutError> {
    let mut command = Command::new(ffprobe_bin());
    command.args(["-v", "error"]).args(probe_args);
    push_ffprobe_literal_input(&mut command, path);
    command.args([
        "-show_entries",
        "format=format_name",
        "-of",
        "default=nw=1:nk=1",
    ]);
    let control = control
        .clone()
        .with_output_cap(FORMAT_PROBE_OUTPUT_CAP_BYTES);
    let output = run_owned_command(&mut command, &control, "identify literal media format")
        .map_err(|e| {
            if e.code == error_codes::RENDER_CANCELLED
                || e.code == error_codes::TOOL_MISSING
                || e.message == "operation timed out"
            {
                e
            } else {
                literal_input_error(path, format!("ffprobe could not inspect this file: {e}"))
            }
        })?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(literal_input_error(
            path,
            if detail.trim().is_empty() {
                format!(
                    "ffprobe exited with {} without identifying this file",
                    output.status
                )
            } else {
                format!("ffprobe exited with {}: {}", output.status, detail.trim())
            },
        ));
    }
    if output.stdout.len() >= FORMAT_PROBE_OUTPUT_CAP_BYTES {
        return Err(literal_input_error(
            path,
            "ffprobe format answer exceeded its output limit",
        ));
    }
    let answer = std::str::from_utf8(&output.stdout)
        .ok()
        .and_then(|text| {
            let mut lines = text.lines();
            let first = lines.next()?.trim();
            (!first.is_empty() && lines.next().is_none()).then_some(first)
        })
        .ok_or_else(|| literal_input_error(path, "ffprobe gave no clear media format"))?;
    if answer.split(',').any(|name| {
        LOCAL_INPUT_FORMATS
            .split(',')
            .any(|allowed| name == allowed)
    }) {
        return Ok(answer.to_owned());
    }
    Err(literal_input_error(
        path,
        format!("ffprobe reported an unsupported or unclear media format: {answer}"),
    ))
}

fn literal_input_error(path: &Path, reason: impl std::fmt::Display) -> CutError {
    CutError::new(
        error_codes::UNREADABLE_MEDIA,
        "cannot safely read media file with pattern characters",
        format!("{}: {reason}", path.display()),
    )
    // The reason can hold ffprobe's stderr and the path: a failed job shows a fixed cause.
    .with_outside_cause()
    .with_suggested_action(
        "use a readable copy of this file, or rename it without %, *, ? or [ and try again",
    )
}

fn should_disable_image2_pattern(
    explicit_format: Option<&str>,
    has_pattern_type: bool,
    normalized_input: &str,
) -> Result<bool, CutError> {
    if has_pattern_type {
        return if has_image2_pattern_chars(normalized_input) {
            Err(literal_input_error(
                Path::new(normalized_input),
                "an input pattern mode was already selected",
            ))
        } else {
            Ok(false)
        };
    }
    match explicit_format {
        Some("image2") => Ok(true),
        Some(_) => Ok(false),
        None => {
            if has_image2_pattern_chars(normalized_input) {
                probe_selects_image2(Path::new(normalized_input))
            } else {
                Ok(false)
            }
        }
    }
}

fn normalize_ffmpeg_args(args: &[String]) -> Result<Vec<String>, CutError> {
    normalize_input_args_with(args, InputMode::Literal)
}

fn normalize_input_args(args: &[String], owned_concat: bool) -> Result<Vec<String>, CutError> {
    normalize_input_args_with(
        args,
        if owned_concat {
            InputMode::OwnedConcat
        } else {
            InputMode::Literal
        },
    )
}

fn normalize_input_args_with(args: &[String], mode: InputMode) -> Result<Vec<String>, CutError> {
    let mut restricted = Vec::with_capacity(args.len() + 2);
    let mut explicit_format: Option<&str> = None;
    let mut has_pattern_type = false;
    let mut expect_format = false;
    let mut expect_input_path = false;
    let mut skip_next_value = false;

    for (idx, arg) in args.iter().enumerate() {
        let normalized = normalize_ffmpeg_arg(arg);
        if expect_input_path {
            restricted.push(normalized);
            expect_input_path = false;
            continue;
        }
        if expect_format {
            explicit_format = Some(arg.as_str());
            expect_format = false;
            restricted.push(normalized);
            continue;
        }
        if skip_next_value {
            skip_next_value = false;
            restricted.push(normalized);
            continue;
        }
        if arg == "-i" {
            restricted.push("-protocol_whitelist".into());
            restricted.push(LOCAL_INPUT_PROTOCOLS.into());
            restricted.push("-format_whitelist".into());
            restricted.push(if mode == InputMode::OwnedConcat {
                format!("{LOCAL_INPUT_FORMATS},concat")
            } else {
                LOCAL_INPUT_FORMATS.into()
            });
            if mode != InputMode::OwnedImageSequence {
                if let Some(target) = args.get(idx + 1) {
                    let target_norm = normalize_ffmpeg_arg(target);
                    if should_disable_image2_pattern(
                        explicit_format,
                        has_pattern_type,
                        &target_norm,
                    )? {
                        restricted.push("-pattern_type".into());
                        restricted.push("none".into());
                    }
                }
            }
            explicit_format = None;
            has_pattern_type = false;
            expect_input_path = true;
            restricted.push(normalized);
            continue;
        }
        match arg.as_str() {
            "-f" => expect_format = true,
            "-pattern_type" => {
                has_pattern_type = true;
                skip_next_value = true;
            }
            "-filter_complex"
            | "-vf"
            | "-af"
            | "-metadata"
            | "-protocol_whitelist"
            | "-format_whitelist" => {
                skip_next_value = true;
            }
            _ => {}
        }
        restricted.push(normalized);
    }
    Ok(restricted)
}

/// Whether the selected vidstab-capable ffmpeg exposes the optional
/// `fileformat` setting on each half of the two-pass pipeline. Some builds mix
/// a newer detector with a legacy transform filter; in that configuration the
/// detector defaults to binary while the transform still reads text, producing
/// an unreadable `.trf`. Probe the two filters independently so render.rs can
/// request portable ASCII only where the option exists.
pub(crate) fn vidstab_fileformat_support() -> Result<(bool, bool), CutError> {
    static SUPPORT: crate::toolpath::ToolCache<(bool, bool)> = crate::toolpath::ToolCache::new();
    if let Some(support) = SUPPORT.get() {
        return Ok(support);
    }
    let bin = crate::toolpath::ffmpeg_for(&[crate::toolpath::FfmpegFeature::Vidstab]);
    let detect = vidstab_filter_support(&bin, "filter=vidstabdetect")?;
    let transform = vidstab_filter_support(&bin, "filter=vidstabtransform")?;
    let Some(support) = detect.zip(transform) else {
        // An unavailable/broken executable remains a normal render fallback,
        // but never turns a transient probe failure into permanent capability
        // state. Cancellation/deadline errors returned above remain terminal.
        return Ok((false, false));
    };
    SUPPORT.set(support);
    Ok(support)
}

fn vidstab_filter_support(bin: &std::ffi::OsStr, filter: &str) -> Result<Option<bool>, CutError> {
    let mut command = Command::new(bin);
    command.args(["-hide_banner", "-h", filter]);
    match run_bounded_command(&mut command, "inspect vidstab filter") {
        Ok(output) => {
            if !output.status.success() {
                return Ok(Some(false));
            }
            let mut help = output.stdout;
            help.extend_from_slice(&output.stderr);
            Ok(Some(String::from_utf8_lossy(&help).contains("fileformat")))
        }
        Err(error) if is_owner_interruption(&error) => Err(error),
        Err(_) => Ok(None),
    }
}

// --- render resource governance ---------------------------------------------
// A heavy / long render must FINISH THE JOB without being able to wedge the box.
// We do NOT hard-cap memory (that would kill the job). Instead, on Linux a render
// runs inside a transient systemd scope with cgroup-v2 `MemoryHigh` (~75% of RAM,
// for memory-heavy desktop media work): at that ceiling the kernel THROTTLES + reclaims pages to
// swap/disk, so memory stops growing and the render keeps going (slower) rather
// than OOM-ing the machine during a large composite.
// `MemoryMax` (leave ~1GB for the OS) is a last-resort backstop confining any kill
// to the render's OWN cgroup — never sshd / the desktop. Every render is `nice`d.
// `MemoryHigh` throttles allocations while `MemoryMax` is a hard stop.
// macOS/Windows have no cgroups but auto-compress /
// page to disk, so the fallback there is a plain nice'd spawn. The real memory
// BOUND is segmented rendering (render.rs) — this is the safety net beneath it.
// Tunables: SHELLX_CUT_RENDER_MEM_HIGH_PCT (75, range 10..=95), SHELLX_CUT_RENDER_NICE (10).

#[cfg(target_os = "linux")]
pub(crate) fn total_ram_bytes() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                l.strip_prefix("MemTotal:")
                    .and_then(|r| r.split_whitespace().next())
                    .and_then(|n| n.parse::<u64>().ok())
            })
        })
        .map(|kb| kb.saturating_mul(1024))
        .unwrap_or(0)
}
#[cfg(not(target_os = "linux"))]
pub(crate) fn total_ram_bytes() -> u64 {
    0
}

/// True when renders can be cgroup-soft-limited (the parallel segmented path uses
/// this to decide whether to bound each window's memory + fan out). Re-exports the
/// cached probe so render.rs doesn't duplicate it.
pub(crate) fn cgroup_governance_available() -> Result<bool, CutError> {
    soft_limit_available()
}

// A parent service may place Cut in its own child cgroup and own the whole
// process tree. Starting a sibling `systemd-run --scope` would move ffmpeg out
// of that owner's subtree, defeating its lifecycle and cleanup. Ordinary
// desktop apps live directly in app.slice/*.scope and still get Cut's render
// MemoryHigh/Max scope below.
#[cfg(any(target_os = "linux", test))]
fn externally_owned_cgroup_path(path: &str) -> bool {
    let mut components = path.trim_end_matches('/').rsplit('/');
    let current = components.next().unwrap_or("");
    let parent = components.next().unwrap_or("");
    !current.is_empty()
        && !current.ends_with(".slice")
        && !current.ends_with(".service")
        && parent.ends_with(".service")
}

#[cfg(target_os = "linux")]
fn externally_owned_cgroup() -> bool {
    std::fs::read_to_string("/proc/self/cgroup")
        .ok()
        .is_some_and(|contents| {
            contents.lines().any(|line| {
                line.splitn(3, ':')
                    .nth(2)
                    .is_some_and(externally_owned_cgroup_path)
            })
        })
}

#[cfg(not(target_os = "linux"))]
fn externally_owned_cgroup() -> bool {
    false
}

/// Probe ONCE whether renders can be cgroup-soft-limited via `systemd-run --user
/// --scope` (needs Linux + systemd + a working user session). Cached.
fn soft_limit_available() -> Result<bool, CutError> {
    if externally_owned_cgroup() {
        return Ok(false);
    }
    static AVAIL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if let Some(available) = AVAIL.get() {
        return Ok(*available);
    }
    if total_ram_bytes() == 0 {
        let _ = AVAIL.set(false);
        return Ok(false);
    }
    let mut command = Command::new("systemd-run");
    command
        .args([
            "--user",
            "--scope",
            "--quiet",
            "-p",
            "MemoryHigh=64M",
            "--",
            "true",
        ])
        .stdin(std::process::Stdio::null());
    match run_bounded_command(&mut command, "probe systemd render governance") {
        Ok(output) => {
            let available = output.status.success();
            let _ = AVAIL.set(available);
            Ok(available)
        }
        Err(error) if is_owner_interruption(&error) => Err(error),
        Err(_) => Ok(false),
    }
}

fn is_owner_interruption(error: &CutError) -> bool {
    error.code == error_codes::RENDER_CANCELLED || error.message == "operation timed out"
}

fn render_nice() -> i32 {
    std::env::var("SHELLX_CUT_RENDER_NICE")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(10)
}

/// Opt-in render thread cap (`SHELLX_CUT_RENDER_THREADS`). Returns the global
/// `-threads N -filter_complex_threads N` flag pair, or an empty vec when unset.
///
/// WHY OPT-IN (default = ffmpeg auto = one thread per core): each encode/filter
/// thread carries its OWN frame buffers, so on a constrained box fewer threads =
/// a smaller resident footprint (it fits under the cgroup `MemoryHigh` ceiling
/// and spills less) at the cost of speed — the "work within fewer resources"
/// lever that complements the memory governance. We do NOT cap by default
/// because (a) it would slow every render on a healthy box and (b) changing the
/// thread count changes the libx264 frame-threading bitstream, so leaving it at
/// the per-machine auto value keeps same-machine render reproducibility intact.
/// Only the RENDER path uses this (it routes through `render_command`); probe /
/// fast-scrub go through the plain `run_ffmpeg` and are never capped.
/// `-filter_complex_threads` is the lever that matters most for the overlay /
/// composite graph; `-threads` caps the encoder. Both are global options, so
/// they sit before `-i` (ahead of `-filter_complex` and the output).
fn render_thread_flags() -> Vec<String> {
    match std::env::var("SHELLX_CUT_RENDER_THREADS")
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|n| *n >= 1)
    {
        Some(n) => vec![
            "-threads".into(),
            n.to_string(),
            "-filter_complex_threads".into(),
            n.to_string(),
        ],
        None => Vec::new(),
    }
}

/// `(MemoryHigh, MemoryMax)` bytes for a render cgroup, or `None` if total RAM is
/// unknown. High = soft throttle+spill ceiling (~75%); Max = total − 1GB backstop.
pub(crate) fn render_mem_budget() -> Option<(u64, u64)> {
    let total = total_ram_bytes();
    if total == 0 {
        return None;
    }
    let pct = std::env::var("SHELLX_CUT_RENDER_MEM_HIGH_PCT")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|p| (10..=95).contains(p))
        .unwrap_or(75);
    let high = total / 100 * pct;
    let one_gb = 1024 * 1024 * 1024;
    let max = total.saturating_sub(one_gb).max(high + 256 * 1024 * 1024);
    Some((high, max))
}

/// Build the ffmpeg `Command` for a RENDER, governed so it cannot wedge the box:
/// a soft memory ceiling (cgroup `MemoryHigh`, throttle+spill — NOT a kill) + nice
/// on Linux+systemd; a plain `nice`d spawn elsewhere. `flags` precede `args`.
fn render_command(
    flags: &[&str],
    args: &[String],
) -> Result<(Command, graph_file::GraphFiles), CutError> {
    render_command_governed(flags, args, None, None)
}

/// `render_command` with explicit governance overrides for the PARALLEL segmented
/// path: `mem_override = Some((high, max))` pins this window's cgroup memory cap
/// (so N concurrent windows collectively fit under the budget — each gets
/// budget/N), and `threads_override = Some(n)` pins its thread count (so N windows
/// × n threads ≈ cores). `None` for either falls back to the single-render
/// defaults (75%-of-total ceiling / the env thread cap).
fn render_command_governed(
    flags: &[&str],
    args: &[String],
    mem_override: Option<(u64, u64)>,
    threads_override: Option<u32>,
) -> Result<(Command, graph_file::GraphFiles), CutError> {
    let normalized_args = normalize_ffmpeg_args(args)?;
    let bin = ffmpeg_bin_for_args(&normalized_args)?;
    tracing::debug!(ffmpeg = ?bin, "selected FFmpeg for render");
    // After the build choice (it reads the graph): a long graph goes in a file,
    // owned by the caller until ffmpeg has exited.
    let (normalized_args, graphs) = graph_file::long_graphs_from_files(&bin, &normalized_args)?;
    let nice = render_nice();
    // Thread cap, injected after the global flags (precedes `-i`/`-filter_complex`/
    // output). An explicit override (parallel path) wins; else the env knob.
    let threads = match threads_override {
        Some(n) => vec![
            "-threads".into(),
            n.to_string(),
            "-filter_complex_threads".into(),
            n.to_string(),
        ],
        None => render_thread_flags(),
    };
    if soft_limit_available()? {
        if let Some((high, max)) = mem_override.or_else(render_mem_budget) {
            // Nice= is not a valid SCOPE property (no exec context) — apply nice
            // by running ffmpeg under the `nice` tool INSIDE the memory-governed
            // scope. The scope gives cgroup MemoryHigh/Max; `nice` gives CPU courtesy.
            let mut cmd = Command::new("systemd-run");
            cmd.args(["--user", "--scope", "--collect", "--quiet"])
                .arg("-p")
                .arg(format!("MemoryHigh={high}"))
                .arg("-p")
                .arg(format!("MemoryMax={max}"))
                .arg("--")
                .arg("nice")
                .arg("-n")
                .arg(nice.to_string())
                .arg(&bin)
                .args(flags)
                .args(&threads)
                .args(&normalized_args);
            return Ok((cmd, graphs));
        }
    }
    // Fallback: nice'd plain ffmpeg (`nice` is POSIX — present on Linux/macOS).
    #[cfg(unix)]
    {
        let mut cmd = Command::new("nice");
        cmd.arg("-n")
            .arg(nice.to_string())
            .arg(&bin)
            .args(flags)
            .args(&threads)
            .args(&normalized_args);
        Ok((cmd, graphs))
    }
    #[cfg(not(unix))]
    {
        let mut cmd = Command::new(&bin);
        cmd.args(flags).args(&threads).args(&normalized_args);
        Ok((cmd, graphs))
    }
}

/// Run ffmpeg with `args`, capturing stderr. On nonzero exit returns a
/// CutError with code "ffmpeg" whose cause carries the stderr TAIL (last
/// ~2KB) — that is where ffmpeg puts the actual reason.
pub fn run_ffmpeg(args: &[String]) -> Result<(), CutError> {
    let normalized_args = normalize_ffmpeg_args(args)?;
    run_normalized_ffmpeg(&normalized_args)
}

/// Only generated lists of Cut-owned, rendered segments use this route.
/// Imported files never receive concat admission, including renamed manifests.
pub(crate) fn run_owned_concat_atomic_output(args: &[String], out: &Path) -> Result<(), CutError> {
    crate::atomic_output::run_with_atomic_output(args, out, |args| {
        run_normalized_ffmpeg(&normalize_input_args(args, true)?)
    })
}

fn stderr_cause(stderr: &[u8]) -> String {
    let details = String::from_utf8_lossy(stderr);
    if details.trim().is_empty() {
        "the video tool stopped without an error detail".to_string()
    } else {
        details.into_owned()
    }
}

fn run_normalized_ffmpeg(normalized_args: &[String]) -> Result<(), CutError> {
    let bin = ffmpeg_bin_for_args(normalized_args)?;
    let mut command = Command::new(&bin);
    let (normalized_args, _graphs) = graph_file::long_graphs_from_files(&bin, normalized_args)?;
    let normalized_args = &normalized_args; // `_graphs` lives until ffmpeg exits
    command
        .args(["-hide_banner", "-nostdin", "-y"])
        .args(normalized_args);
    let out = process::command_output_with_current_control(&mut command, "ffmpeg")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let tail: String = stderr
            .chars()
            .skip(stderr.chars().count().saturating_sub(2000))
            .collect();
        return Err(CutError::new(
            error_codes::FFMPEG,
            "ffmpeg exited with an error",
            if tail.trim().is_empty() {
                format!("ffmpeg exited with {}: video processing stopped without an error detail", out.status)
            } else {
                format!("ffmpeg exited with {}: {tail}", out.status)
            },
        )
        .with_outside_detail()
        .with_outside_cause()
        .with_suggested_action("Check the source file and the video tool in Settings > Video tool, then retry the export or preview that stopped."));
    }
    Ok(())
}

/// Run ffmpeg where the last arg is the output path, publishing it atomically.
/// ffmpeg writes a unique temp sibling first; only a successful encode is renamed
/// to `out`. This prevents killed/failed encodes from becoming permanent cache
/// hits at the final path.
pub fn run_ffmpeg_atomic_output(args: &[String], out: &Path) -> Result<(), CutError> {
    crate::atomic_output::run_with_atomic_output(args, out, run_ffmpeg)
}

/// Like [`run_ffmpeg_atomic_output`], but lets the caller inspect the completed
/// temporary output before it is atomically published at `out`.
pub(crate) fn run_ffmpeg_validated_atomic_output(
    args: &[String],
    out: &Path,
    validate: impl FnOnce(&Path) -> Result<(), CutError>,
) -> Result<(), CutError> {
    crate::atomic_output::run_with_validated_atomic_output(args, out, run_ffmpeg, validate)
}

/// Run ffmpeg streaming `-progress` to stdout, mapping `out_time_us` against
/// `total_ms` into `on_progress(0.0..=1.0)` callbacks (server contract job_progress
/// events). stderr is collected on a side thread so a chatty encode can never
/// deadlock the pipe; on failure its tail becomes the CutError cause.
pub fn run_ffmpeg_with_progress(
    args: &[String],
    total_ms: u64,
    on_progress: &dyn Fn(f32),
) -> Result<(), CutError> {
    // Renders run governed (cgroup MemoryHigh soft-limit + nice) so a heavy / long
    // timeline throttles+spills instead of OOM-wedging the box. See render_command.
    let (cmd, _graphs) = render_command(
        &["-hide_banner", "-nostdin", "-y", "-progress", "pipe:1"],
        args,
    )?;
    drive_ffmpeg(cmd, total_ms, on_progress) // `_graphs` lives until ffmpeg exits
}

/// Progress-reporting counterpart to [`run_ffmpeg_atomic_output`]. Long final
/// renders retain job progress while their final path is published only after a
/// successful encode.
pub fn run_ffmpeg_with_progress_atomic_output(
    args: &[String],
    out: &Path,
    total_ms: u64,
    on_progress: &dyn Fn(f32),
) -> Result<(), CutError> {
    crate::atomic_output::run_with_atomic_output(args, out, |tmp_args| {
        run_ffmpeg_with_progress(tmp_args, total_ms, on_progress)
    })
}

/// Progress-reporting atomic output with validation before publication.
pub(crate) fn run_ffmpeg_with_progress_validated_atomic_output(
    args: &[String],
    out: &Path,
    total_ms: u64,
    on_progress: &dyn Fn(f32),
    validate: impl FnOnce(&Path) -> Result<(), CutError>,
) -> Result<(), CutError> {
    crate::atomic_output::run_with_validated_atomic_output(
        args,
        out,
        |tmp_args| run_ffmpeg_with_progress(tmp_args, total_ms, on_progress),
        validate,
    )
}

/// Run ONE segmented-render window with an explicit per-window cgroup memory cap
/// (`mem` = (high, max) bytes; None = the single-render budget) + thread count — the parallel path runs N of these at
/// once, each capped at budget/N so they collectively fit under the RAM budget
/// (and each pinned to cores/N threads). Falls back to the same streamed-progress
/// driver. On non-Linux / no-systemd boxes the caps are inert (plain nice'd spawn).
pub fn run_render_window(
    args: &[String],
    total_ms: u64,
    on_progress: &dyn Fn(f32),
    mem: Option<(u64, u64)>,
    threads: u32,
) -> Result<(), CutError> {
    let (cmd, _graphs) = render_command_governed(
        &["-hide_banner", "-nostdin", "-y", "-progress", "pipe:1"],
        args,
        mem,
        Some(threads),
    )?;
    drive_ffmpeg(cmd, total_ms, on_progress) // `_graphs` lives until ffmpeg exits
}

/// Spawn a prepared ffmpeg `Command`, stream its `-progress` to `on_progress`,
/// drain stderr concurrently, and surface a CutError (with the stderr tail) on a
/// nonzero exit. Shared by the single-render and per-window paths.
fn drive_ffmpeg(
    mut cmd: Command,
    total_ms: u64,
    on_progress: &dyn Fn(f32),
) -> Result<(), CutError> {
    process::drive_with_current_control(&mut cmd, total_ms, on_progress)
}

/// A filesystem path as one literal option value inside a filtergraph
/// (`ass=filename=<here>`, `lut3d=file=<here>`, `sendcmd=f=<here>`).
///
/// Returns a single-quoted token; callers embed it WITHOUT adding their own
/// quotes. Both parsing levels of a filtergraph are handled by
/// [`escape::filter_path`]: quoting protects `[ ] , ;` at the graph level, and
/// `\:`, `\\`, `\'` protect the option level. On Windows `\` is written as
/// `/` and the drive colon is escaped (`'C\:/Users/…'`, the form verified
/// against Windows FFmpeg); on Unix a backslash is part of the file name and
/// is kept as one.
pub fn escape_filter_path(path: &Path) -> String {
    escape::filter_path(path)
}

/// Build one concat-demuxer list-file line for `path`.
///
/// The concat demuxer reads one directive per line and the path as one quoted
/// token, so an apostrophe or a line break in a folder name would otherwise
/// end the path early or add directives of its own. A path with a line break
/// is refused (see [`escape::concat_file_line`]).
pub fn concat_demuxer_file_line(path: &Path) -> Result<String, CutError> {
    escape::concat_file_line(path)
}

/// A generated list may open its entries only as ordinary media. Cached segment
/// names alone do not prove their bytes are MP4; never inherit root concat
/// admission into a child that may have been replaced by an imported project.
pub(crate) fn owned_concat_file_lines(path: &Path) -> Result<String, CutError> {
    Ok(format!(
        "{}\noption format_whitelist {LOCAL_INPUT_FORMATS}",
        concat_demuxer_file_line(path)?
    ))
}

/// The input of an ffprobe run, given as the value of `-i` so a file name
/// that starts with `-` is read as a file, never as an option.
/// Run ffmpeg for an internal numbered frame sequence generated by the engine
/// itself (for example storyboard frame tiles `f%03d.jpg`). Imported paths must
/// never use this entry point.
pub fn run_ffmpeg_image_sequence(args: &[String]) -> Result<(), CutError> {
    let normalized_args = normalize_input_args_with(args, InputMode::OwnedImageSequence)?;
    run_normalized_ffmpeg(&normalized_args)
}

/// Escape `%` as `%%` in an internal folder path before joining a deliberate
/// `image2` sequence filename pattern such as `f%03d.jpg`.
pub fn escape_image2_pattern_dir(dir: &Path) -> String {
    dir.to_string_lossy().replace('%', "%%")
}

/// Append a single literal FFmpeg input with local protocol/format whitelists
/// and `-pattern_type none` when FFmpeg would select `image2`.
pub fn push_ffmpeg_literal_input(command: &mut Command, path: &Path) -> Result<(), CutError> {
    push_ffmpeg_literal_input_with_probe(command, path, probe_selects_image2)
}

pub(crate) fn push_ffmpeg_literal_input_with_probe(
    command: &mut Command,
    path: &Path,
    selects_image2: impl FnOnce(&Path) -> Result<bool, CutError>,
) -> Result<(), CutError> {
    let normalized = normalize_ffmpeg_arg(&path.to_string_lossy());
    let image2 = has_image2_pattern_chars(&normalized) && selects_image2(Path::new(&normalized))?;
    command.args([
        "-protocol_whitelist",
        LOCAL_INPUT_PROTOCOLS,
        "-format_whitelist",
        LOCAL_INPUT_FORMATS,
    ]);
    if image2 {
        command.args(["-pattern_type", "none"]);
    }
    command.arg("-i").arg(normalized);
    Ok(())
}

/// Return the argument list for a single literal FFmpeg input (whitelists,
/// optional `-pattern_type none`, `-i`, and normalized path).
pub fn ffmpeg_literal_input_args(path: &Path) -> Result<Vec<String>, CutError> {
    let normalized = normalize_ffmpeg_arg(&path.to_string_lossy());
    let image2 = should_disable_image2_pattern(None, false, &normalized)?;
    let mut args = vec![
        "-protocol_whitelist".into(),
        LOCAL_INPUT_PROTOCOLS.into(),
        "-format_whitelist".into(),
        LOCAL_INPUT_FORMATS.into(),
    ];
    if image2 {
        args.push("-pattern_type".into());
        args.push("none".into());
    }
    args.push("-i".into());
    args.push(normalized);
    Ok(args)
}

/// Return the argument list for a single literal `ffprobe` input (whitelists,
/// `-pattern_type none`, `-i`, and normalized path).
pub fn ffprobe_literal_input_args(path: &Path) -> Vec<String> {
    vec![
        "-protocol_whitelist".into(),
        LOCAL_INPUT_PROTOCOLS.into(),
        "-format_whitelist".into(),
        LOCAL_INPUT_FORMATS.into(),
        "-pattern_type".into(),
        "none".into(),
        "-i".into(),
        normalize_ffmpeg_arg(&path.to_string_lossy()),
    ]
}

/// Append a single literal `ffprobe` input with local protocol/format
/// whitelists and `-pattern_type none`.
pub fn push_ffprobe_literal_input(command: &mut Command, path: &Path) {
    command.args([
        "-protocol_whitelist",
        LOCAL_INPUT_PROTOCOLS,
        "-format_whitelist",
        LOCAL_INPUT_FORMATS,
    ]);
    push_ffprobe_input(command, path);
}

fn push_ffprobe_input(command: &mut Command, path: &Path) {
    command.args(["-pattern_type", "none", "-i"]);
    // Windows canonicalize() produces \\?\ paths, which ffprobe can misread as
    // a different image format. Keep the original path for error reporting.
    #[cfg(windows)]
    {
        if let Some(path_str) = path.to_str() {
            command.arg(normalize_ffmpeg_arg(path_str));
            return;
        }
    }
    command.arg(path);
}

/// Run ffprobe in JSON mode against `path` → parsed `serde_json::Value`
/// (`-show_format -show_streams`). Raw shape; probe.rs normalizes it.
pub fn ffprobe_json(path: &Path) -> Result<serde_json::Value, CutError> {
    let mut command = Command::new(ffprobe_bin());
    command.args([
        "-v",
        "error",
        "-protocol_whitelist",
        LOCAL_INPUT_PROTOCOLS,
        "-format_whitelist",
        LOCAL_INPUT_FORMATS,
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
    ]);
    push_ffprobe_input(&mut command, path);
    let out = run_bounded_command(&mut command, "ffprobe").map_err(|e| {
        // A missing ffprobe already carries its reason and the way to get it.
        if e.code == error_codes::TOOL_MISSING {
            return e;
        }
        CutError::new(
            error_codes::FFMPEG,
            "failed to spawn ffprobe",
            e.to_string(),
        ).with_outside_cause().with_suggested_action("Choose a working video tool with its matching media inspector in Settings > Video tool, then retry the media check.")
    })?;
    if !out.status.success() {
        // Cut's own sentences: ffprobe's words and the file's path stay out. The
        // typed marker (not this text) is how `probe_source` knows the file was
        // read and rejected.
        return Err(CutError::new(
            error_codes::FFMPEG,
            "The media inspector could not check the file",
            crate::probe::ffprobe_reason(&String::from_utf8_lossy(&out.stderr)),
        )
        .with_marker(cut_core::ErrorMarker::ProbeRejected)
        .with_suggested_action("Check that the source file is readable, then check Settings > Video tool and retry the media check."));
    }
    let mut raw: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| {
        CutError::new(
            error_codes::FFMPEG,
            "ffprobe emitted unparseable JSON",
            e.to_string(),
        ).with_outside_cause().with_suggested_action("Choose a working video tool with its matching media inspector in Settings > Video tool, then retry the media check.")
    })?;
    maybe_enrich_hdr10_frame_side_data(path, &mut raw);
    Ok(raw)
}

/// FFmpeg writes HEVC/AV1 HDR10 static metadata into frame SEI even when the
/// container stream header omits `side_data_list`. For PQ (`smpte2084`) video
/// streams without stream-level mastering/MaxCLL side data, inspect only the
/// first video frame (`%+#1`) and merge those two HDR10 entries onto the stream.
/// Non-PQ files pay zero extra cost.
fn maybe_enrich_hdr10_frame_side_data(path: &Path, raw: &mut serde_json::Value) {
    let Some(streams) = raw.get_mut("streams").and_then(|v| v.as_array_mut()) else {
        return;
    };
    let Some(video) = streams.iter_mut().find(|s| {
        s["codec_type"] == "video" && s["disposition"]["attached_pic"].as_i64().unwrap_or(0) == 0
    }) else {
        return;
    };
    if video["color_transfer"].as_str() != Some("smpte2084") {
        return;
    }
    let has_type = |list: &serde_json::Value, kind: &str| {
        list.as_array()
            .is_some_and(|arr| arr.iter().any(|item| item["side_data_type"] == kind))
    };
    let existing = &video["side_data_list"];
    let need_md = !has_type(existing, "Mastering display metadata");
    let need_cll = !has_type(existing, "Content light level metadata");
    if !need_md && !need_cll {
        return;
    }
    let mut cmd = Command::new(ffprobe_bin());
    cmd.args([
        "-v",
        "error",
        "-protocol_whitelist",
        LOCAL_INPUT_PROTOCOLS,
        "-format_whitelist",
        LOCAL_INPUT_FORMATS,
        "-select_streams",
        "v:0",
        "-show_frames",
        "-read_intervals",
        "%+#1",
        "-show_entries",
        "frame=side_data_list",
        "-print_format",
        "json",
    ]);
    push_ffprobe_input(&mut cmd, path);
    let Ok(out) = run_bounded_command(&mut cmd, "ffprobe hdr10 side data") else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let Ok(frame_json) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return;
    };
    let Some(frame_sd) = frame_json["frames"]
        .as_array()
        .and_then(|f| f.first())
        .and_then(|f| f["side_data_list"].as_array())
    else {
        return;
    };
    let mut merged = video
        .get("side_data_list")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    for item in frame_sd {
        match item["side_data_type"].as_str() {
            Some("Mastering display metadata")
                if !merged
                    .iter()
                    .any(|m| m["side_data_type"] == "Mastering display metadata") =>
            {
                merged.push(item.clone());
            }
            Some("Content light level metadata")
                if !merged
                    .iter()
                    .any(|m| m["side_data_type"] == "Content light level metadata") =>
            {
                merged.push(item.clone());
            }
            _ => {}
        }
    }
    if !merged.is_empty() {
        if let Some(obj) = video.as_object_mut() {
            obj.insert("side_data_list".into(), serde_json::Value::Array(merged));
        }
    }
}

/// Count each stream's packets by reading the file (demux only, no decode):
/// `(stream index, packets)`. For containers that do not state a frame count.
pub fn ffprobe_packet_counts(path: &Path) -> Result<Vec<(u32, u64)>, CutError> {
    let mut command = Command::new(ffprobe_bin());
    command.args([
        "-v",
        "error",
        "-protocol_whitelist",
        LOCAL_INPUT_PROTOCOLS,
        "-format_whitelist",
        LOCAL_INPUT_FORMATS,
        "-count_packets",
        "-print_format",
        "json",
        "-show_entries",
        "stream=index,nb_read_packets",
    ]);
    push_ffprobe_input(&mut command, path);
    let out = run_bounded_command(&mut command, "ffprobe")?;
    if !out.status.success() {
        return Err(CutError::new(
            error_codes::FFMPEG,
            format!("ffprobe could not count the packets of {}", path.display()),
            stderr_cause(&out.stderr),
        ).with_path_in_text_outside_cause(path).with_suggested_action("Check that the source file is readable, then choose a working video tool in Settings > Video tool before retrying the media check."));
    }
    let raw: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| {
        CutError::new(
            error_codes::FFMPEG,
            "ffprobe emitted unparseable JSON",
            e.to_string(),
        ).with_outside_cause().with_suggested_action("Choose a working video tool with its matching media inspector in Settings > Video tool, then retry the packet check.")
    })?;
    Ok(raw["streams"]
        .as_array()
        .map(|streams| {
            streams
                .iter()
                .filter_map(|s| {
                    let index = s["index"].as_u64()? as u32;
                    let n = s["nb_read_packets"].as_str()?.parse::<u64>().ok()?;
                    Some((index, n))
                })
                .collect()
        })
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn ordinary_av1_render_requests_an_eight_bit_encoder() {
        use crate::toolpath::FfmpegFeature;

        let sdr = vec![
            "-c:v".into(),
            "libsvtav1".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
        ];
        let features = render_features(&sdr);
        assert_eq!(features.len(), 1, "SDR AV1 needs a capable FFmpeg build");
        assert_eq!(features, [RenderFeature::SdrAv1]);

        let hdr = vec![
            "-c:v".into(),
            "libsvtav1".into(),
            "-pix_fmt".into(),
            "yuv420p10le".into(),
            "-filter_complex".into(),
            "zscale=t=linear".into(),
        ];
        assert_eq!(
            render_features(&hdr),
            [
                RenderFeature::Filter(FfmpegFeature::Zscale),
                RenderFeature::Filter(FfmpegFeature::SvtAv110Bit)
            ]
        );

        let captioned = vec![
            "-c:v".into(),
            "libsvtav1".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-filter_complex".into(),
            "ass=filename=caption.ass,zscale=t=linear".into(),
        ];
        assert_eq!(
            render_features(&captioned),
            [
                RenderFeature::Filter(FfmpegFeature::Libass),
                RenderFeature::Filter(FfmpegFeature::Zscale),
                RenderFeature::SdrAv1
            ]
        );
    }

    #[test]
    fn missing_av1_encoder_has_an_actionable_refusal() {
        let error = missing_av1_error();
        assert_eq!(error.code, error_codes::TOOL_MISSING);
        assert!(error.message.contains("libsvtav1"));
        assert!(error.cause.contains("filters this export needs"));
        assert!(error
            .suggested_action
            .as_deref()
            .is_some_and(|action| action.contains("Settings > Video tool")));
        assert_eq!(
            error
                .requirement
                .as_ref()
                .map(|requirement| requirement.id.as_str()),
            Some("ffmpeg")
        );
    }

    #[test]
    fn ordinary_av1_route_encodes_a_real_sdr_frame() {
        if crate::toolpath::ffmpeg_for_av1(&[]).is_none() {
            eprintln!("No AV1-capable FFmpeg build available for the native encode check");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("av1.mp4");
        let args = [
            "-f".to_string(),
            "lavfi".into(),
            "-i".into(),
            "color=c=black:s=64x64:d=0.1".into(),
            "-frames:v".into(),
            "1".into(),
            "-c:v".into(),
            "libsvtav1".into(),
            "-preset".into(),
            "6".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
            output.display().to_string(),
        ];
        run_ffmpeg(&args).expect("ordinary SDR AV1 encode");
        let probe = ffprobe_json(&output).expect("inspect encoded AV1 frame");
        assert_eq!(probe["streams"][0]["codec_name"], "av1");
    }

    /// Locks in the verified ffmpeg filtergraph path escaping,
    ///. The ONLY form that parses on Windows ffmpeg is
    /// single-quoted + forward-slashed + escaped-colon; the previous output
    /// (`C\:\\Users\\…`, escaped but unquoted) failed with
    /// `No option name near '\Users…'` whenever a render burned in captions
    /// (`ass=filename=`) or applied a LUT grade (`lut3d=file=`).
    #[test]
    fn escape_filter_path_quotes_forward_slashes_and_escapes_colon() {
        // `\\` in the Rust literal = one real backslash → a Windows-style path.
        let got = escape::filter_path_for(
            "C:\\Users\\Example\\proj\\burnin.ass",
            escape::PathStyle::Windows,
        );
        assert_eq!(got, "'C\\:/Users/Example/proj/burnin.ass'");
        assert!(
            got.starts_with('\'') && got.ends_with('\''),
            "must be single-quoted"
        );
    }

    /// Unix paths get the same quoting (also makes spaces-in-path work) and
    /// have no colon/backslash to transform.
    #[test]
    fn escape_filter_path_quotes_unix_path_with_space() {
        let got = escape_filter_path(Path::new("/home/u/My Clips/burnin.ass"));
        assert_eq!(got, "'/home/u/My Clips/burnin.ass'");
    }

    #[test]
    fn escape_filter_path_preserves_apostrophe_across_both_parsers() {
        let got = escape_filter_path(Path::new("/home/u/editor's assets/identity.cube"));
        // Option level `\'`, then the quote closed, escaped and reopened at
        // the graph level. Checked against real FFmpeg in real_tool_escape_tests.
        assert_eq!(got, r"'/home/u/editor\'\''s assets/identity.cube'");
    }

    #[test]
    fn concat_demuxer_file_line_escapes_token_syntax() {
        // Inside quotes a backslash is literal; a quote is written `'\''`.
        let got = concat_demuxer_file_line(Path::new("/tmp/bob's cut/seg\\01.mp4")).unwrap();
        assert_eq!(got, r"file '/tmp/bob'\''s cut/seg\01.mp4'");
    }

    #[test]
    fn normalize_ffmpeg_args_strips_windows_verbatim_paths() {
        let got = normalize_ffmpeg_args(&[
            r"\\?\C:\Users\Example\project\concat.txt".into(),
            r"\\?\UNC\server\share\segment.mp4".into(),
            "-filter_complex".into(),
        ])
        .unwrap();
        assert_eq!(
            got,
            vec![
                r"C:\Users\Example\project\concat.txt",
                r"\\server\share\segment.mp4",
                "-filter_complex",
            ]
        );
    }

    #[test]
    fn image2_pattern_guards_handle_explicit_and_sequence_modes() {
        assert!(!has_image2_pattern_chars("-"));
        assert!(!has_image2_pattern_chars("clip.mp4"));
        assert!(has_image2_pattern_chars("shot%03d.png"));
        assert!(has_image2_pattern_chars("shot*.png"));
        assert!(has_image2_pattern_chars("shot?.png"));
        assert!(has_image2_pattern_chars("shot[0].png"));

        let explicit_image2 = normalize_ffmpeg_args(&[
            "-f".into(),
            "image2".into(),
            "-i".into(),
            "plain.tga".into(),
        ])
        .unwrap();
        assert_eq!(
            explicit_image2,
            vec![
                "-f",
                "image2",
                "-protocol_whitelist",
                LOCAL_INPUT_PROTOCOLS,
                "-format_whitelist",
                LOCAL_INPUT_FORMATS,
                "-pattern_type",
                "none",
                "-i",
                "plain.tga",
            ]
        );

        let lavfi = normalize_ffmpeg_args(&[
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            "color=c=red:s=16x16".into(),
        ])
        .unwrap();
        assert!(!lavfi.iter().any(|arg| arg == "-pattern_type"));

        let owned_sequence = normalize_input_args_with(
            &[
                "-framerate".into(),
                "1".into(),
                "-pattern_type".into(),
                "sequence".into(),
                "-i".into(),
                "f%03d.jpg".into(),
            ],
            InputMode::OwnedImageSequence,
        )
        .unwrap();
        assert_eq!(
            owned_sequence,
            vec![
                "-framerate",
                "1",
                "-pattern_type",
                "sequence",
                "-protocol_whitelist",
                LOCAL_INPUT_PROTOCOLS,
                "-format_whitelist",
                LOCAL_INPUT_FORMATS,
                "-i",
                "f%03d.jpg",
            ]
        );

        assert_eq!(
            escape_image2_pattern_dir(Path::new("/tmp/proj%03d/work")),
            "/tmp/proj%%03d/work"
        );
        assert_eq!(
            ffprobe_literal_input_args(Path::new("a%03d.png")),
            vec![
                "-protocol_whitelist",
                LOCAL_INPUT_PROTOCOLS,
                "-format_whitelist",
                LOCAL_INPUT_FORMATS,
                "-pattern_type",
                "none",
                "-i",
                "a%03d.png",
            ]
        );
    }

    #[test]
    fn ffprobe_reads_jpeg_bytes_named_png_from_canonical_path() {
        if Command::new(ffprobe_bin())
            .arg("-version")
            .output()
            .is_err()
            || Command::new(ffmpeg_bin()).arg("-version").output().is_err()
        {
            return;
        }
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../server/assets/first-edit-sample.mp4");
        let temp = tempfile::tempdir().unwrap();
        let jpeg = temp.path().join("frame.jpg");
        let output = Command::new(ffmpeg_bin())
            .args(["-v", "error", "-i"])
            .arg(&source)
            .args(["-frames:v", "1", "-y"])
            .arg(&jpeg)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let png_name = temp.path().join("generated.png");
        std::fs::copy(&jpeg, &png_name).unwrap();
        let canonical = png_name.canonicalize().unwrap();
        #[cfg(windows)]
        assert!(canonical.to_string_lossy().starts_with(r"\\?\"));
        let raw = ffprobe_json(&canonical).unwrap();
        assert_eq!(raw["streams"][0]["codec_name"], "mjpeg");
        assert!(raw["streams"][0]["width"].as_u64().unwrap() > 0);
        assert!(raw["streams"][0]["height"].as_u64().unwrap() > 0);
    }

    #[test]
    fn local_media_inputs_reject_embedded_http_and_keep_local_formats() {
        if Command::new(ffprobe_bin())
            .arg("-version")
            .output()
            .is_err()
            || Command::new(ffmpeg_bin()).arg("-version").output().is_err()
        {
            return;
        }
        let sample =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../server/assets/first-edit-sample.mp4");
        assert!(
            ffprobe_json(&sample).is_ok(),
            "local MP4 must remain readable"
        );
        let png = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../branding/shellx-cut-icon.png");
        assert!(ffprobe_json(&png).is_ok(), "local PNG must remain readable");

        let temp = crate::atomic_output::private_test_tempdir();
        let playlist = temp.path().join("embedded.m3u8");
        std::fs::write(&playlist, "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:1.0,\nhttp://127.0.0.1:9/segment.ts\n#EXT-X-ENDLIST\n").unwrap();
        let error = ffprobe_json(&playlist).expect_err("nested HTTP must be denied");
        assert_eq!(error.cause, crate::probe::INPUT_REFUSED_REASON);
        let args = vec![
            "-i".into(),
            playlist.display().to_string(),
            "-f".into(),
            "null".into(),
            "-".into(),
        ];
        let error = run_ffmpeg(&args).expect_err("render must deny nested HTTP");
        assert!(
            error.cause.to_ascii_lowercase().contains("format")
                && error.cause.contains("not on whitelist"),
            "{}",
            error.cause
        );

        let args = vec![
            "-f".into(),
            "concat".into(),
            "-safe".into(),
            "0".into(),
            "-i".into(),
            temp.path().join("internal.ffcat").display().to_string(),
            "-c".into(),
            "copy".into(),
            temp.path().join("output.mp4").display().to_string(),
        ];
        std::fs::write(
            temp.path().join("internal.ffcat"),
            format!(
                "ffconcat version 1.0\n{}\n",
                owned_concat_file_lines(&sample).unwrap()
            ),
        )
        .unwrap();
        assert!(
            run_owned_concat_atomic_output(&args, &temp.path().join("output.mp4")).is_ok(),
            "generated local concat must remain readable"
        );
    }

    #[test]
    fn concat_demuxer_file_line_strips_windows_verbatim_prefix() {
        let got = concat_demuxer_file_line(Path::new(r"\\?\C:\Users\Example\project\seg_01.mp4"))
            .unwrap();
        assert_eq!(got, r"file 'C:\Users\Example\project\seg_01.mp4'");
    }

    #[test]
    fn nested_service_cgroup_keeps_render_under_its_existing_owner() {
        assert!(externally_owned_cgroup_path(
            "/user.slice/user-1000.slice/user@1000.service/app.slice/release-runner.service/run-r123"
        ));
        assert!(!externally_owned_cgroup_path(
            "/user.slice/user-1000.slice/user@1000.service/app.slice/app-shellx-cut.scope"
        ));
        assert!(!externally_owned_cgroup_path(
            "/user.slice/user-1000.slice/user@1000.service/app.slice"
        ));
    }

    /// Render thread cap is OFF by default (empty → ffmpeg auto = output
    /// unchanged) and, when set, emits BOTH the encoder (`-threads`) and the
    /// filter-graph (`-filter_complex_threads`) caps at the requested count.
    /// Env is process-global, so serialize the set/clear within one test.
    #[test]
    fn render_thread_flags_off_by_default_and_caps_both_when_set() {
        // Default (unset): no flags — every render keeps ffmpeg's per-core auto.
        std::env::remove_var("SHELLX_CUT_RENDER_THREADS");
        assert!(render_thread_flags().is_empty());

        // Set: caps the encoder AND the filter graph at N.
        std::env::set_var("SHELLX_CUT_RENDER_THREADS", "4");
        assert_eq!(
            render_thread_flags(),
            vec![
                "-threads".to_string(),
                "4".into(),
                "-filter_complex_threads".into(),
                "4".into(),
            ]
        );

        // Garbage / zero is ignored (treated as unset — never emits `-threads 0`).
        std::env::set_var("SHELLX_CUT_RENDER_THREADS", "0");
        assert!(render_thread_flags().is_empty());
        std::env::set_var("SHELLX_CUT_RENDER_THREADS", "notanumber");
        assert!(render_thread_flags().is_empty());
        std::env::remove_var("SHELLX_CUT_RENDER_THREADS");
    }
}
