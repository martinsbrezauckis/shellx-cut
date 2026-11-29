//! matte.rs — server-side matte BAKE.
//!
//! Role: turn a clip's SOURCE into a baked straight-alpha matte by calling the
//! matting sidecar (RVM `POST /video/matte`), and cache the result
//! content-addressed under the project's `cache/matte/` dir. This is the ONLY
//! place that talks to the sidecar (network) — `edit.matte` triggers it (so the
//! agent gets the quality receipt immediately and the cache is warm), while
//! op-replay and the renderer stay fully OFFLINE (the renderer just reads the
//! cached `.mkv`, see render.rs `collect_graph_inputs`).
//!
//! Cache key: the alpha depends only on the source pixels + model + quality
//! (see `ClipMatte::cache_filename`), so a re-apply / re-render reuses it. The
//! whole ASSET is baked (not just the clip's range) so the render can trim the
//! alpha in lock-step with the foreground (frame-aligned alphamerge).
//!
//! Endpoint: `CUT_MATTE_ENDPOINT` (default `http://127.0.0.1:8745`) — a loopback
//! sidecar; set it before launch when the service uses a custom address.
//!
//! Dependencies: cut_core (ClipMatte, CutError), ureq (the server's blocking
//! HTTP client). Primary caller: dispatch.rs `edit_matte`.

use std::path::{Path, PathBuf};

#[path = "matte_cache_bake.rs"]
mod cache_bake;
#[cfg(test)]
#[path = "matte_download_tests.rs"]
mod download_tests;
#[cfg(test)]
#[path = "matte_http_stream_tests.rs"]
mod http_stream_tests;
#[path = "matte_native_runtime.rs"]
pub(crate) mod native_runtime;
#[path = "matte_output.rs"]
mod output;
#[path = "matte_premium_runtime.rs"]
pub(crate) mod premium_runtime;
#[path = "matte_prepared.rs"]
pub(crate) mod prepared;
#[cfg(test)]
#[path = "matte_seed_output_tests.rs"]
mod seed_output_tests;
#[path = "matte_trust.rs"]
pub(crate) mod trust;

use cut_core::{error_codes, ClipMatte, CutError, MatteModel, MatteQuality, MatteSeed};
use native_runtime::{
    prepared_matte_runtime, PreparedMatteBinding, PreparedMatteRuntime, RVM_MODEL_SHA256,
};
use serde::{Deserialize, Serialize};

/// The matte quality receipt (computed by the sidecar from the alpha
/// alone): subject COVERAGE (fraction of frame matted; a sudden drop = the matte
/// lost the subject) and TEMPORAL FLICKER (mean frame-to-frame alpha delta; high
/// = a jittery edge). Cheap, model-agnostic, ships first.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatteStats {
    pub frames: u64,
    pub fps: f64,
    pub width: u32,
    pub height: u32,
    /// RVM downsample ratio (RVM only; the MatAnyone2 runner omits it).
    #[serde(default)]
    pub downsample_ratio: f64,
    pub coverage_mean: f64,
    pub cov_min: f64,
    pub cov_max: f64,
    pub temporal_flicker: f64,
    /// Fraction of pixels in the soft alpha transition band (0.05..0.95) — a
    /// feathered matte (hair, fine edges) carries more than a hard cut. Emitted by
    /// the MatAnyone2 runner as an honest quality descriptor (the learned MQE is
    /// unreleased upstream → not faked). `None` for RVM.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge_softness: Option<f64>,
    /// Matting model that produced the alpha ("rvm" | "matanyone2"). MatAnyone2 only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Compute device the bake ran on ("cuda" | "cpu"). MatAnyone2 only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// True when this came from the content-addressed cache (no re-bake).
    #[serde(default)]
    pub cached: bool,
    /// Present only when this alpha was baked through the admitted prepared
    /// matte runtime. An ordinary cache receipt cannot satisfy a prepared-context bake.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) native_runtime: Option<PreparedMatteBinding>,
}

/// The matting sidecar endpoint (loopback). Override with `CUT_MATTE_ENDPOINT`.
fn endpoint() -> String {
    std::env::var("CUT_MATTE_ENDPOINT").unwrap_or_else(|_| "http://127.0.0.1:8745".to_string())
}

fn io_err(ctx: &str, e: impl std::fmt::Display) -> CutError {
    CutError::new(
        error_codes::IO,
        format!("Could not prepare Background Removal: {ctx}"),
        format!("the file operation failed: {e}"),
    )
    .with_suggested_action(
        "Check disk space and access to the project and Cut folders, then retry; report the failure if it continues.",
    )
}

/// Ensure the baked alpha for `(asset, model, quality)` exists under
/// `project_dir/cache/matte/`, baking it via the sidecar on a cache miss.
/// Idempotent + content-addressed: a warm cache returns instantly (`cached`).
/// Returns the matte quality receipt.
pub fn ensure_baked(
    project_dir: &Path,
    asset_path: &Path,
    asset_hash: &str,
    m: &ClipMatte,
) -> Result<MatteStats, CutError> {
    cut_core::matte_cache::validate_asset_hash(asset_hash)?;
    let prepared_runtime = prepared_matte_runtime(&m.model)?;
    let expected_runtime = prepared_runtime.as_ref().map(PreparedMatteRuntime::binding);

    // Transport, by model:
    //  - `matanyone` (PREMIUM, opt-in): the local torch runtime; the bake first
    //    seeds a first-frame subject mask via RVM (zero-click) then propagates it
    //    with MatAnyone2. A prepared context binds that entire runtime/model group.
    //  - `rvm` (DEFAULT): prefer the LOCAL onnxruntime runner (shippable, cutd-
    //    managed, invisible) when installed; else the HTTP sidecar
    //    (CUT_MATTE_ENDPOINT — dev / a remote GPU box). The doctor detects + reports
    //    each runtime (the ffmpeg pattern: autodetect → setup_matte fetch / browse).
    cache_bake::ensure(
        project_dir,
        asset_hash,
        m,
        expected_runtime,
        |dir, staged_alpha| match (m.model, prepared_runtime) {
            (MatteModel::Matanyone, Some(PreparedMatteRuntime::Matanyone(runtime))) => {
                prepared::bake_matanyone(dir, asset_path, asset_hash, staged_alpha, m, &runtime)
            }
            (MatteModel::Matanyone, None) => {
                bake_matanyone(dir, asset_path, asset_hash, staged_alpha, m)
            }
            (MatteModel::Rvm, Some(PreparedMatteRuntime::Rvm(runtime))) => bake_local(
                &runtime.python,
                &runtime.script,
                &runtime.model,
                asset_path,
                staged_alpha,
                m,
                true,
            ),
            (MatteModel::Rvm, None) => match runtime() {
                Some(rt) => bake_local(
                    &rt.python,
                    &rt.script,
                    &rt.model,
                    asset_path,
                    staged_alpha,
                    m,
                    false,
                ),
                None => bake_http(asset_path, staged_alpha, m),
            },
            // The resolver selects exactly the requested model before returning.
            _ => Err(io_err(
                "select prepared matte runtime",
                "model selection mismatch",
            )),
        },
    )
}

/// Bake via the LOCAL one-shot CLI (`matte_runner.py`): cutd spawns it per bake
/// exactly like the perception sidecar; the runner writes the FFV1 alpha to
/// `alpha_out` and prints ONE JSON stats line on stdout. No network, no second
/// window — one app.
fn bake_local(
    python: &Path,
    script: &Path,
    model: &Path,
    in_path: &Path,
    alpha_out: &Path,
    m: &ClipMatte,
    native_context: bool,
) -> Result<MatteStats, CutError> {
    let mut cmd = matte_runner_command(python, script, native_context);
    cmd.arg(in_path).arg(alpha_out);
    // Keep the model after paths to retain the runner's published CLI grammar.
    cmd.arg("--model").arg(model);
    if matches!(m.quality, MatteQuality::Fast) {
        cmd.arg("--downsample").arg("0.25");
    }
    let out =
        crate::dispatch::run_bounded_foreground_command(&mut cmd, "matte runner").map_err(|e| {
            CutError::new(
            error_codes::IO,
            format!("matte runner spawn failed: {e}"),
            "the local Background Removal runtime could not be started",
        )
        .with_suggested_action(
            "install Background removal again (Settings > AI & transcription, or system.setup_matte), then retry",
        )
        .with_requirement("matte_runtime")
        })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(CutError::new(
            error_codes::IO,
            format!("matte runner failed: {}", err.trim()),
            "the local Background Removal process failed",
        )
        .with_suggested_action("Check the Background Removal installation and try again."));
    }
    // The runner prints exactly one JSON stats line; tolerate any leading noise.
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
        .unwrap_or("")
        .trim();
    serde_json::from_str(line).map_err(|e| {
        CutError::new(
            error_codes::IO,
            format!("matte runner stats not JSON ({e}); got: {line}"),
            "Background Removal returned unreadable quality details",
        )
        .with_suggested_action("Try Background Removal again; report the failure if it continues.")
    })
}

pub(crate) fn matte_runner_command(
    python: &Path,
    script: &Path,
    native_context: bool,
) -> std::process::Command {
    let mut command = std::process::Command::new(python);
    cut_perception::apply_python_command_policy(&mut command, native_context);
    if native_context {
        // The prepared binding supplies the executable, runners, and model group.
        // Remove legacy per-user switches and hub locations so the Python runner
        // cannot inherit a mutable model/provider route while the context is active.
        for variable in [
            "MATTE_RUNNER_PY",
            "MATTE_RUNNER_SCRIPT",
            "MATTE_MODEL",
            "MATTE_PROVIDERS",
            "MATANYONE_PY",
            "MATANYONE_RUNNER",
            "MATANYONE_MODEL",
            "CUT_MATTE_ENDPOINT",
            "HF_HOME",
            "HUGGINGFACE_HUB_CACHE",
        ] {
            command.env_remove(variable);
        }
    }
    command.arg(script);
    command
}

pub(crate) fn cache_matches_prepared_runtime(
    stats: &MatteStats,
    expected: Option<&PreparedMatteBinding>,
) -> bool {
    match expected {
        Some(expected) => stats.native_runtime.as_ref() == Some(expected),
        None => true,
    }
}

/// Bake via the HTTP sidecar (`matte_service.py` at `CUT_MATTE_ENDPOINT`) — the
/// dev / remote-GPU path. POSTs the whole asset, streamed from the file (a
/// clip can be many gigabytes and is never held in memory), writes the
/// returned FFV1 alpha to `alpha`, parses the `X-Matte-Stats` header.
fn bake_http(asset_path: &Path, alpha: &Path, m: &ClipMatte) -> Result<MatteStats, CutError> {
    bake_http_at(&endpoint(), asset_path, alpha, m)
}

fn bake_http_at(
    endpoint: &str,
    asset_path: &Path,
    alpha: &Path,
    m: &ClipMatte,
) -> Result<MatteStats, CutError> {
    let source = std::fs::File::open(asset_path).map_err(|e| {
        CutError::new(
            error_codes::NOT_FOUND,
            format!(
                "matte bake: cannot read source {}: {e}",
                asset_path.display()
            ),
            "the clip source could not be opened",
        )
        .with_suggested_action(
            "Restore or relink the clip source, then try Background Removal again.",
        )
    })?;
    let mut url = format!("{endpoint}/video/matte");
    if matches!(m.quality, MatteQuality::Fast) {
        url.push_str("?downsample_ratio=0.25");
    }
    let resp = ureq::post(&url)
        .header("content-type", "application/octet-stream")
        .send(source)
        .map_err(|e| {
            CutError::new(
                error_codes::IO,
                format!("matte sidecar POST failed ({url}): {e}"),
                "no local Background Removal runtime is installed and the HTTP sidecar was unreachable",
            )
            .with_suggested_action(
                "install Background removal (Settings > AI & transcription, or system.setup_matte), or set CUT_MATTE_ENDPOINT to a running sidecar",
            )
            .with_requirement("matte_runtime")
        })?;
    let stats_hdr = resp
        .headers()
        .get("x-matte-stats")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .ok_or_else(|| {
            CutError::new(
                error_codes::IO,
                "matte sidecar response missing X-Matte-Stats header",
                "the Background Removal service omitted quality details",
            )
            .with_suggested_action("Check the Background Removal service and try again.")
        })?;
    // Stream the alpha (ureq's read_to_vec caps at 10 MB; a long clip's alpha
    // can exceed that).
    receive_http_alpha(alpha, &mut resp.into_body().into_reader(), &stats_hdr)
}

fn receive_http_alpha(
    alpha: &Path,
    body: &mut impl std::io::Read,
    stats_header: &str,
) -> Result<MatteStats, CutError> {
    let stats = serde_json::from_str(stats_header).map_err(|e| {
        CutError::new(
            error_codes::IO,
            format!("matte stats header is not valid JSON: {e}"),
            "the Background Removal service returned unreadable quality details",
        )
        .with_suggested_action("Check the Background Removal service and try again.")
    })?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(alpha)?;
    std::io::copy(body, &mut file).map_err(|e| io_err("read/write alpha body", e))?;
    file.sync_all()?;
    Ok(stats)
}

// ---------------------------------------------------------------------------
// The LOCAL runtime: resolve / install / persist (the ffmpeg-pattern install)
// ---------------------------------------------------------------------------

/// The pinned RVM model (PeterL1n/RobustVideoMatting v1.0.0, mobilenetv3 fp32,
/// 14 MB, opset 12). We ship integration; the USER fetches the model on consent.
const RVM_URL: &str =
    "https://github.com/PeterL1n/RobustVideoMatting/releases/download/v1.0.0/rvm_mobilenetv3_fp32.onnx";
// GitHub release asset is 14,975,696 bytes; 16 MiB allows 12% headroom.
const RVM_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// The resolved local matte runtime (the one-shot CLI): a python carrying
/// onnxruntime, the runner script (ships beside the perception payload), and the
/// RVM model.
pub struct MatteRuntime {
    pub python: PathBuf,
    pub script: PathBuf,
    pub model: PathBuf,
}

/// Managed dir for the matte model + settings — a sibling of the perception
/// appdata dir (e.g. `…/ShellX Cut/matte`).
pub fn appdata_matte_dir() -> Option<PathBuf> {
    cut_perception::appdata_sidecar_dir().and_then(|p| p.parent().map(|d| d.join("matte")))
}

/// The runner script ships beside `instruments.py` in the python payload dir.
fn runner_script() -> PathBuf {
    let (_py, instruments) = cut_perception::sidecar_paths();
    instruments
        .parent()
        .map(|d| d.join("matte_runner.py"))
        .unwrap_or_else(|| PathBuf::from("matte_runner.py"))
}

/// The default model location (the one-click fetch target).
fn default_model_path() -> Option<PathBuf> {
    appdata_matte_dir().map(|d| d.join("rvm.onnx"))
}

fn settings_path() -> Option<PathBuf> {
    appdata_matte_dir().map(|d| d.join("settings.json"))
}

/// Persisted model override (browse-to-existing) from `settings.json`.
pub fn read_model_setting() -> Option<PathBuf> {
    let txt = std::fs::read_to_string(settings_path()?).ok()?;
    let v: serde_json::Value = serde_json::from_str(&txt).ok()?;
    v.get("model")
        .and_then(|m| m.as_str())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Persist (or clear, with `None`) the browse-to-existing model path.
pub fn write_model_setting(path: Option<&str>) -> Result<(), CutError> {
    let dir = appdata_matte_dir().ok_or_else(|| io_err("matte dir", "HOME/LOCALAPPDATA unset"))?;
    std::fs::create_dir_all(&dir).map_err(|e| io_err("create matte dir", e))?;
    let body = match path {
        Some(p) => serde_json::json!({ "model": p }),
        None => serde_json::json!({}),
    };
    write_model_settings_atomically(&dir, &body, "write matte settings")
}

fn write_model_settings_atomically(
    dir: &std::path::Path,
    body: &serde_json::Value,
    context: &str,
) -> Result<(), CutError> {
    use std::io::Write;
    let mut temporary = tempfile::NamedTempFile::new_in(dir).map_err(|e| io_err(context, e))?;
    temporary
        .write_all(
            serde_json::to_string_pretty(body)
                .unwrap_or_default()
                .as_bytes(),
        )
        .map_err(|e| io_err(context, e))?;
    temporary
        .persist(dir.join("settings.json"))
        .map_err(|e| io_err(context, e.error))?;
    Ok(())
}

/// Resolve the local runtime. Override order: `MATTE_*` env (dev) → the persisted
/// browse setting → the default fetched location. `Some` iff python + runner +
/// model all exist on disk.
pub fn runtime() -> Option<MatteRuntime> {
    runtime_with_model(None)
}

pub(crate) fn runtime_with_model(candidate: Option<&std::path::Path>) -> Option<MatteRuntime> {
    let (perc_py, _instruments) = cut_perception::sidecar_paths();
    let python = std::env::var_os("MATTE_RUNNER_PY")
        .map(PathBuf::from)
        .unwrap_or(perc_py);
    let script = std::env::var_os("MATTE_RUNNER_SCRIPT")
        .map(PathBuf::from)
        .unwrap_or_else(runner_script);
    let model = std::env::var_os("MATTE_MODEL")
        .map(PathBuf::from)
        .or_else(|| candidate.map(PathBuf::from))
        .or_else(read_model_setting)
        .or_else(default_model_path)
        .unwrap_or_default();
    (python.exists() && script.exists() && model.exists()).then_some(MatteRuntime {
        python,
        script,
        model,
    })
}

/// Download the RVM model (sha-pinned) into the matte appdata dir — the SEAMLESS
/// one-click install. No user pip: onnxruntime rides the perception venv, so the
/// whole install is "fetch one 14 MB file". Idempotent (verifies a present file).
pub fn install_model(progress: &dyn Fn(f32, &str)) -> Result<PathBuf, CutError> {
    let dir = appdata_matte_dir().ok_or_else(|| io_err("matte dir", "HOME/LOCALAPPDATA unset"))?;
    std::fs::create_dir_all(&dir).map_err(|e| io_err("create matte dir", e))?;
    let dest = dir.join("rvm.onnx");
    if pinned_file_is_valid(&dest, RVM_MODEL_SHA256, RVM_MAX_BYTES) {
        progress(1.0, "model already installed");
        return Ok(dest);
    }
    progress(0.05, "downloading the background-removal model (14 MB)");
    let dest = install_pinned_model(RVM_URL, &dir, "rvm.onnx", RVM_MODEL_SHA256, RVM_MAX_BYTES)?;
    progress(1.0, "background-removal model installed");
    Ok(dest)
}

fn pinned_file_is_valid(path: &Path, expected: &str, limit: u64) -> bool {
    use sha2::{Digest, Sha256};
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut hash = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let Ok(n) = std::io::Read::read(&mut file, &mut buf) else {
            return false;
        };
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > limit {
            return false;
        }
        hash.update(&buf[..n]);
    }
    format!("{:x}", hash.finalize()) == expected
}

/// Download with the established fetch limit/hash path into a private sibling
/// temp file. Its guard removes every failed or mismatched download.
fn install_pinned_model(
    url: &str,
    dir: &Path,
    name: &str,
    expected: &str,
    limit: u64,
) -> Result<PathBuf, CutError> {
    let temp = tempfile::NamedTempFile::new_in(dir)
        .map_err(|e| io_err("create private model file", e))?
        .into_temp_path();
    let (_, got) =
        crate::fetch::download_file(url, temp.as_ref(), limit, &|_, _| {}).map_err(|e| {
            CutError::new(
                error_codes::IO,
                e.message.replace("tool archive", "model file"),
                e.cause,
            )
            .with_suggested_action("Check the network connection and retry installing the model.")
        })?;
    if got != expected {
        return Err(CutError::new(
            error_codes::IO,
            format!("model checksum mismatch (got {got})"),
            "the downloaded model did not match its expected checksum",
        )
        .with_suggested_action(
            "Try installing the model again; report the checksum if it still fails.",
        ));
    }
    let dest = dir.join(name);
    crate::output_paths::publish_output_atomic(temp.as_ref(), &dest)?;
    Ok(dest)
}

// ===========================================================================
// The optional MatAnyone2 premium runtime.
// ===========================================================================
//
// Target-assigned video matting: the first-frame mask picks WHICH subject (RVM
// mattes "the human" automatically, no choice), and a memory-propagation
// transformer gives much cleaner edges + temporal stability than RVM on hard
// real-world footage. PyTorch (NOT onnxruntime) → its OWN isolated torch venv,
// kept SEPARATE from the perception venv so the premium tier can never perturb
// transcription/captions/reframe. NVIDIA realistically (CPU = unusably slow) +
// NON-COMMERCIAL (NTU S-Lab License 1.0) → opt-in, fetch-on-consent with a
// notice. Pluggable through the SAME ClipMatte infra (`model: matanyone`): the
// cache key already includes the model, the renderer is model-blind.

/// The pinned MatAnyone2 checkpoint (pq-yang/MatAnyone2 release v1.0.0, ~141 MB).
/// We ship integration; the USER fetches the weights on consent (non-commercial).
const MATANYONE_URL: &str =
    "https://github.com/pq-yang/MatAnyone2/releases/download/v1.0.0/matanyone2.pth";
const MATANYONE_SHA256: &str = "5e9821e4087231427376b437c85bb6e072b41e582314f06fd524f75bc4af5914";
// GitHub release asset is 141,429,115 bytes; 152 MiB allows 12.7% headroom.
const MATANYONE_MAX_BYTES: u64 = 152 * 1024 * 1024;

/// The resolved premium runtime: a torch python (its own isolated venv), the
/// runner script (ships beside `instruments.py`), and the MatAnyone2 checkpoint.
pub struct MatanyoneRuntime {
    pub python: PathBuf,
    pub runner: PathBuf,
    pub model: PathBuf,
}

/// venv interpreter path, cross-platform.
fn venv_python(venv_dir: &Path) -> PathBuf {
    if cfg!(windows) {
        venv_dir.join("Scripts").join("python.exe")
    } else {
        venv_dir.join("bin").join("python")
    }
}

/// Managed dir for the premium runtime (venv + checkpoint + settings): a sibling
/// `matanyone` dir under the matte appdata dir (e.g. `…/ShellX Cut/matte/matanyone`).
pub fn matanyone_dir() -> Option<PathBuf> {
    appdata_matte_dir().map(|d| d.join("matanyone"))
}

/// The premium venv (built by `system.setup_matte{model:matanyone}`).
pub fn matanyone_venv_dir() -> Option<PathBuf> {
    matanyone_dir().map(|d| d.join("venv"))
}

fn matanyone_venv_python() -> Option<PathBuf> {
    matanyone_venv_dir().map(|d| venv_python(&d))
}

/// The default checkpoint location (the one-click fetch target).
pub fn matanyone_default_model() -> Option<PathBuf> {
    matanyone_dir().map(|d| d.join("matanyone2.pth"))
}

/// The MatAnyone2 runner ships beside `instruments.py` in the python payload dir.
fn matanyone_runner_script() -> PathBuf {
    let (_py, instruments) = cut_perception::sidecar_paths();
    instruments
        .parent()
        .map(|d| d.join("matanyone_runner.py"))
        .unwrap_or_else(|| PathBuf::from("matanyone_runner.py"))
}

fn matanyone_settings_path() -> Option<PathBuf> {
    matanyone_dir().map(|d| d.join("settings.json"))
}

/// Persisted browse-to-existing checkpoint override (`settings.json`).
pub fn read_matanyone_model_setting() -> Option<PathBuf> {
    let txt = std::fs::read_to_string(matanyone_settings_path()?).ok()?;
    let v: serde_json::Value = serde_json::from_str(&txt).ok()?;
    v.get("model")
        .and_then(|m| m.as_str())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Persist (or clear) the browse-to-existing checkpoint path.
pub fn write_matanyone_model_setting(path: Option<&str>) -> Result<(), CutError> {
    let dir = matanyone_dir().ok_or_else(|| io_err("matanyone dir", "HOME/LOCALAPPDATA unset"))?;
    std::fs::create_dir_all(&dir).map_err(|e| io_err("create matanyone dir", e))?;
    let body = match path {
        Some(p) => serde_json::json!({ "model": p }),
        None => serde_json::json!({}),
    };
    write_model_settings_atomically(&dir, &body, "write matanyone settings")
}

/// Resolve the premium runtime. Override order: `MATANYONE_*` env (dev) → the
/// persisted browse setting → the default fetched location. `Some` iff python +
/// runner + checkpoint all exist on disk.
pub fn runtime_matanyone() -> Option<MatanyoneRuntime> {
    runtime_matanyone_with_model(None)
}

pub(crate) fn runtime_matanyone_with_model(
    candidate: Option<&std::path::Path>,
) -> Option<MatanyoneRuntime> {
    let python = std::env::var_os("MATANYONE_PY")
        .map(PathBuf::from)
        .or_else(matanyone_venv_python)
        .unwrap_or_default();
    let runner = std::env::var_os("MATANYONE_RUNNER")
        .map(PathBuf::from)
        .unwrap_or_else(matanyone_runner_script);
    let model = std::env::var_os("MATANYONE_MODEL")
        .map(PathBuf::from)
        .or_else(|| candidate.map(PathBuf::from))
        .or_else(read_matanyone_model_setting)
        .or_else(matanyone_default_model)
        .unwrap_or_default();
    (python.exists() && runner.exists() && model.exists()).then_some(MatanyoneRuntime {
        python,
        runner,
        model,
    })
}

/// Parse the ONE JSON stats line a runner prints on stdout (tolerate leading noise).
fn parse_stats_line(stdout: &str, ctx: &str) -> Result<MatteStats, CutError> {
    let line = stdout
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
        .unwrap_or("")
        .trim();
    serde_json::from_str(line).map_err(|e| {
        CutError::new(
            error_codes::IO,
            format!("{ctx}: stats not JSON ({e}); got: {line}"),
            "Background Removal returned unreadable quality details",
        )
        .with_suggested_action("Try Background Removal again; report the failure if it continues.")
    })
}

/// The SAM2 runner ships beside `instruments.py` in the python payload dir.
fn sam2_runner_script() -> PathBuf {
    let (_py, instruments) = cut_perception::sidecar_paths();
    instruments
        .parent()
        .map(|d| d.join("sam2_runner.py"))
        .unwrap_or_else(|| PathBuf::from("sam2_runner.py"))
}

/// HF cache dir for the SAM2 weights (under the matanyone appdata dir, so the model
/// is fetched once by setup_matte and loaded offline thereafter).
fn matanyone_hf_dir() -> Option<PathBuf> {
    matanyone_dir().map(|d| d.join("hf"))
}

/// The pinned SAM2 HF revision fetched by `system.setup_matte{model:"matanyone"}`.
const SAM2_HF_REVISION: &str = "98efa66555fceff5f74ad281fb8003536dcfb6ff";

/// Resolve MatAnyone2's required first-frame subject mask: a SAM2 click/box seed
/// when the clip carries one (`pick which subject`), else the RVM auto-seed
/// (zero-click, finds "the human"). The torch runtime `rt` runs both (SAM2 lives in
/// the matanyone venv).
fn resolve_seed_mask(
    cache_dir: &Path,
    asset_path: &Path,
    asset_hash: &str,
    m: &ClipMatte,
    rt: &MatanyoneRuntime,
) -> Result<PathBuf, CutError> {
    match &m.seed {
        Some(seed) => sam2_seed_mask(cache_dir, asset_path, asset_hash, seed, rt),
        None => rvm_seed_mask(cache_dir, asset_path, asset_hash),
    }
}

/// SAM2 click/box → a binary first-frame subject mask (the premium target-selection
/// path). Runs `sam2_runner.py` in the matanyone venv; cached per-seed as
/// `{asset_hash}.{seed_hash}.seed.png` (a different pick caches separately).
fn sam2_seed_mask(
    cache_dir: &Path,
    asset_path: &Path,
    asset_hash: &str,
    seed: &MatteSeed,
    rt: &MatanyoneRuntime,
) -> Result<PathBuf, CutError> {
    cut_core::matte_cache::validate_asset_hash(asset_hash)?;
    let key = cut_core::matte_cache::portable_asset_key(asset_hash);
    let out = cache_dir.join(format!("{key}.{}.seed.png", seed.short_hash()));
    output::bake_seed(&out, |staged| {
        let script = sam2_runner_script();
        if !script.exists() {
            return Err(CutError::new(
            error_codes::SIDECAR,
            "the SAM2 click-to-pick-subject runner is not installed",
            "re-run system.setup_matte{model:\"matanyone\", accept_noncommercial:true} (it installs SAM2)",
        )
        .with_suggested_action("ask the person to install Premium background removal again (system.setup_matte {model:\"matanyone\", accept_noncommercial:true} after they accept its non-commercial license), then retry")
        .with_requirement("matte_premium"));
        }
        let mut cmd = std::process::Command::new(&rt.python);
        cmd.arg(&script)
            .arg(asset_path)
            .arg(staged)
            .arg("--at-ms")
            .arg(seed.at_ms.to_string());
        if let Some(hf) = matanyone_hf_dir() {
            cmd.arg("--hf-home")
                .arg(hf)
                .arg("--hf-revision")
                .arg(SAM2_HF_REVISION);
        }
        match (seed.point, seed.bbox) {
            (Some(p), _) => {
                cmd.arg("--point").arg(format!("{},{}", p[0], p[1]));
            }
            (None, Some(b)) => {
                cmd.arg("--box")
                    .arg(format!("{},{},{},{}", b[0], b[1], b[2], b[3]));
            }
            (None, None) => {
                return Err(CutError::new(
                    error_codes::INVALID_ARGS,
                    "matte seed needs a point [x,y] or a box [x,y,w,h]",
                    "the seed has no point or box marking the subject",
                )
                .with_suggested_action(
                    "Pass seed.point or seed.bbox to edit.matte to mark the subject.",
                ));
            }
        }
        let o = crate::dispatch::run_bounded_foreground_command(&mut cmd, "SAM2 seed runner")
            .map_err(|e| io_err("sam2 seed: spawn runner", e))?;
        if !o.status.success() {
            let err = String::from_utf8_lossy(&o.stderr);
            return Err(CutError::new(
                error_codes::IO,
                format!("SAM2 seed generation failed: {}", err.trim()),
                "the selected point or box did not produce a subject mask",
            )
            .with_suggested_action("Choose the subject again and retry Background Removal."));
        }
        Ok(())
    })
}

/// Seed MatAnyone2's first-frame subject mask by running RVM on frame 0 (the
/// zero-click bootstrap). Cached as `cache/matte/{asset_hash}.seed.png` (depends
/// only on the source). MatAnyone2 erodes/dilates the seed → a coarse mask is fine.
fn rvm_seed_mask(
    cache_dir: &Path,
    asset_path: &Path,
    asset_hash: &str,
) -> Result<PathBuf, CutError> {
    cut_core::matte_cache::validate_asset_hash(asset_hash)?;
    let key = cut_core::matte_cache::portable_asset_key(asset_hash);
    let seed = cache_dir.join(format!("{key}.seed.png"));
    output::bake_seed(&seed, |staged| {
        let rvm = runtime().ok_or_else(|| {
        CutError::new(
            error_codes::SIDECAR,
            "MatAnyone2 needs the RVM model to seed its first-frame subject mask, but RVM is not installed",
            "the standard background-removal model needed to start this mask is not installed",
        )
        .with_suggested_action("Ask the person to install Standard background removal in Settings, or call system.setup_matte to prepare the standard model before trying again.")
        .with_requirement("matte_runtime")
    })?;
        let mut command = std::process::Command::new(&rvm.python);
        command
            .arg(&rvm.script)
            .arg(asset_path)
            .arg("--first-frame-mask")
            .arg(staged)
            .arg("--model")
            .arg(&rvm.model);
        let out = crate::dispatch::run_bounded_foreground_command(&mut command, "RVM seed runner")
            .map_err(|e| io_err("seed mask: spawn RVM runner", e))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(CutError::new(
                error_codes::IO,
                format!("seed mask generation failed: {}", err.trim()),
                "Background Removal could not create a mask for the first frame",
            )
            .with_suggested_action(
                "Check the source clip and Background Removal installation, then try again.",
            ));
        }
        Ok(())
    })
}

/// Bake via the premium MatAnyone2 runtime: seed the first-frame mask (RVM), then
/// propagate it with MatAnyone2 (`matanyone_runner.py`). Writes the FFV1 gray alpha
/// to `alpha_out` — the SAME cache contract as RVM, so the renderer stays model-blind.
fn bake_matanyone(
    cache_dir: &Path,
    in_path: &Path,
    asset_hash: &str,
    alpha_out: &Path,
    m: &ClipMatte,
) -> Result<MatteStats, CutError> {
    let rt = runtime_matanyone().ok_or_else(|| {
        CutError::new(
            error_codes::SIDECAR,
            "the premium MatAnyone2 background-removal runtime is not installed",
            "the premium background-removal model is not installed on this computer",
        )
        .with_suggested_action("use the standard model (quality other than premium), or ask the person to install Premium background removal (system.setup_matte {model:\"matanyone\", accept_noncommercial:true} after they accept its non-commercial license)")
        .with_requirement("matte_premium")
    })?;
    let seed = resolve_seed_mask(cache_dir, in_path, asset_hash, m, &rt)?;
    // VRAM/quality: Good = up to 1080-px min side, Fast = 720. The alpha is always
    // upscaled back to source res inside the runner (frame-aligned alphamerge).
    let max_size = if matches!(m.quality, MatteQuality::Fast) {
        "720"
    } else {
        "1080"
    };
    let mut command = std::process::Command::new(&rt.python);
    command
        .arg(&rt.runner)
        .arg(in_path)
        .arg(alpha_out)
        .arg("--mask")
        .arg(&seed)
        .arg("--model")
        .arg(&rt.model)
        .arg("--max-size")
        .arg(max_size);
    let out = crate::dispatch::run_bounded_foreground_command(&mut command, "MatAnyone runner")
        .map_err(|e| {
            CutError::new(
                error_codes::IO,
                format!("matanyone runner spawn failed: {e}"),
                "the premium MatAnyone2 runtime could not be started",
            )
            .with_suggested_action("re-run system.setup_matte{model:\"matanyone\"}")
        })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(CutError::new(
            error_codes::IO,
            format!("matanyone runner failed: {}", err.trim()),
            "the high-quality Background Removal process failed",
        )
        .with_suggested_action(
            "Try quality fast, or check the Background Removal installation and retry.",
        ));
    }
    parse_stats_line(&String::from_utf8_lossy(&out.stdout), "matanyone runner")
}

/// Download the MatAnyone2 checkpoint (sha-pinned) into the matanyone appdata dir.
/// The weights are NON-COMMERCIAL (NTU S-Lab License 1.0) — the caller
/// (`system.setup_matte{model:matanyone}`) gates this behind EXPLICIT consent.
/// Idempotent (verifies a present file). Streaming read (ureq's read_to_vec caps
/// at 10 MB; the checkpoint is ~141 MB).
pub fn install_matanyone_model(progress: &dyn Fn(f32, &str)) -> Result<PathBuf, CutError> {
    let dir = matanyone_dir().ok_or_else(|| io_err("matanyone dir", "HOME/LOCALAPPDATA unset"))?;
    std::fs::create_dir_all(&dir).map_err(|e| io_err("create matanyone dir", e))?;
    let dest = dir.join("matanyone2.pth");
    if pinned_file_is_valid(&dest, MATANYONE_SHA256, MATANYONE_MAX_BYTES) {
        progress(1.0, "checkpoint already installed");
        return Ok(dest);
    }
    progress(0.05, "downloading the MatAnyone2 checkpoint (141 MB)");
    let dest = install_pinned_model(
        MATANYONE_URL,
        &dir,
        "matanyone2.pth",
        MATANYONE_SHA256,
        MATANYONE_MAX_BYTES,
    )?;
    progress(1.0, "MatAnyone2 checkpoint installed");
    Ok(dest)
}
