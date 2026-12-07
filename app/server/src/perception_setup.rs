//! perception_setup.rs — `system.setup_perception` consented runtime provisioner.
//!
//! ROLE
//!   The perception sidecar (transcription + silence/scenes/beats + auto-reframe)
//!   needs a Python venv. The installer bundles only the SCRIPT (instruments.py +
//!   requirements.txt); the heavy venv is provisioned here, on first run, with the
//!   user's consent — exactly like ffmpeg (fetch.rs), and for the same reasons
//!   (small installer, no multi-GB payload shipped, deps land on the USER's disk).
//!
//!   The hard part this solves: system Python on real desktops is too old
//!   (macOS ships 3.9; onnx-asr — the Parakeet STT engine — needs >=3.10) and
//!   unpinned. So we DON'T assume a system python. We fetch `uv` (Astral's single
//!   static binary, sha256-verified via the fetch.rs allow-list), have it select
//!   a standalone compatible CPython 3.12 patch, resolve its concrete executable,
//!   create the venv with that executable, and `uv pip install -r` the bundled
//!   perception requirement policy. The sidecar resolver then finds this venv at
//!   the app-data perception dir (cut_perception::appdata_sidecar_dir).
//!
//! SECURITY
//!   - uv is downloaded ONLY through fetch::install_tool — the same pinned-host,
//!     sha256-verified, staged-then-atomic path as ffmpeg. No caller-supplied URL.
//!   - The requirements file is the one bundled BESIDE instruments.py (resolved by
//!     cut_perception::sidecar_paths), never a caller path.
//!   - We invoke uv with explicit args (no shell), and only ever target the
//!     app-data perception venv dir.
//!
//! Dependencies: fetch.rs (uv download), cut-media toolpath (uv install dir),
//! cut-perception (venv dir + requirements path), jobs.rs (progress via the
//! shared ProgressFn). Primary caller: dispatch.rs (system.setup_perception).

use crate::fetch::{self, ProgressFn};
use crate::jobs::JobCancellation;
use cut_core::{error_codes, CutError};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;

mod pe_imports;
mod runtime_capabilities;
mod runtime_repair;
pub(crate) use runtime_repair::report_recovery_on_panic;
mod source_archive;
mod windows_runtime;

#[cfg(all(test, target_os = "linux"))]
use source_archive::{FETCH_SRC_PY, MATANYONE_SRC_ROOT};

#[cfg(all(test, unix))]
mod cancel_tests;

thread_local! {
    /// The cancellation of the job whose blocking worker is running a setup on
    /// this thread. Every helper below (uv, pip, the model download) runs on that
    /// one thread, so a thread-local reaches all of them without threading a
    /// parameter through each stage.
    static SETUP_CANCELLATION: RefCell<Option<JobCancellation>> = const { RefCell::new(None) };
}

/// Makes `cancellation` the one every helper command of this thread obeys until
/// dropped.
struct CancellationScope;

impl CancellationScope {
    fn enter(cancellation: &JobCancellation) -> Self {
        SETUP_CANCELLATION.with(|slot| *slot.borrow_mut() = Some(cancellation.clone()));
        Self
    }
}

impl Drop for CancellationScope {
    fn drop(&mut self) {
        SETUP_CANCELLATION.with(|slot| *slot.borrow_mut() = None);
    }
}

fn setup_cancelled() -> bool {
    SETUP_CANCELLATION.with(|slot| slot.borrow().as_ref().is_some_and(|c| c.is_cancelled()))
}

/// The refusal a cancelled setup ends with. Code `job_cancelled`, so the job
/// record reads cancelled and not failed.
fn cancelled_error() -> CutError {
    CutError::new(
        "job_cancelled",
        "Install captions was canceled",
        "the install was stopped; nothing was left half-installed",
    )
    .with_suggested_action("Choose Install captions again whenever you want to retry")
}

fn check_cancelled() -> Result<(), CutError> {
    if setup_cancelled() {
        Err(cancelled_error())
    } else {
        Ok(())
    }
}

/// Run one helper under the shared owned-process contract with this setup's
/// cancellation: a cancel kills the helper's whole process tree (uv, pip, the
/// model download and their children) and returns at once.
fn run_setup_command(command: &mut Command, what: &str) -> Result<std::process::Output, CutError> {
    let probe = SETUP_CANCELLATION.with(|slot| slot.borrow().clone());
    let control = cut_media::ffmpeg::OwnedProcessControl::bounded(
        std::time::Duration::from_secs(30 * 60),
        move || probe.as_ref().is_some_and(|c| c.is_cancelled()),
    );
    cut_media::ffmpeg::run_owned_command(command, &control, what)
}

/// Removes the venv this setup is building unless the setup finished. The
/// resolver trusts an existing `.venv` interpreter, so a cancelled or failed
/// install must not leave one behind that later reads as installed.
struct PartialVenv<'a> {
    dir: &'a Path,
    armed: bool,
}

impl Drop for PartialVenv<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_dir_all(self.dir);
        }
    }
}

/// Env override: use an EXISTING uv binary instead of downloading one. Test/dev
/// seam (the build box already has uv) — never a verb arg.
pub const ENV_UV: &str = "SHELLX_CUT_UV";

/// Python compatibility request for the sidecar venv. CPython 3.12 has wheels
/// for every dep (onnx-asr/onnxruntime, torch, mediapipe) on win/linux/mac and
/// satisfies the onnx-asr >=3.10 floor. `uv` selects the latest available 3.12
/// patch when it has to provision a new managed interpreter.
/// What the job says while it downloads the uv installer: a cancel cannot
/// interrupt the download and takes effect right after it.
const UV_DOWNLOAD_STEP: &str =
    "downloading the installer, about 20 MB; a cancel stops right after it";

const PYTHON_REQUEST: &str = "3.12";

/// Full-policy readiness requires real imports, not merely a solved dependency
/// graph. It intentionally exercises torch/audio/vision together because those
/// packages can resolve to individually valid but incompatible wheel releases.
const ONNX_ASR_IMPORT_SENTINEL: &str = "shellx-cut-onnx-asr-import-ok";
const BASE_STT_IMPORT_PROBE: &str =
    "import onnx_asr, onnxruntime, numpy, soundfile; print('shellx-cut-onnx-asr-import-ok')";
const FULL_PERCEPTION_IMPORT_SENTINEL: &str = "shellx-cut-full-perception-import-ok";
const FULL_PERCEPTION_IMPORT_PROBE: &str = "import onnx_asr, onnxruntime; import torch, torchaudio, torchvision; import whisperx, soundfile, silero_vad, transformers, sentencepiece, supervision, mediapipe, cv2; from scenedetect import open_video, SceneManager; from scenedetect.detectors import ContentDetector; from rapidocr_onnxruntime import RapidOCR; print('shellx-cut-full-perception-import-ok')";

/// Result of a successful provisioning — becomes the job result + drives the
/// doctor re-scan (the sidecar card flips missing → ready).
#[derive(Debug, serde::Serialize)]
pub struct SetupOutcome {
    /// Absolute path to the venv python that now runs the sidecar.
    pub venv_python: String,
    /// Concrete uv-managed CPython executable used to create the venv. This is
    /// resolved after selection so Windows never stores uv's floating minor
    /// junction in `pyvenv.cfg`.
    pub managed_python: String,
    /// Actual `MAJOR.MINOR.PATCH` reported by the freshly-created venv Python.
    pub python_version: String,
    /// uv version used.
    pub uv_version: Option<String>,
    /// True when the model loaded successfully during setup.
    pub model_warmed: bool,
    /// The selected model actually prepared by this job.
    pub prepared_model: Option<String>,
    /// Optional model preparation failure, preserved separately from successful
    /// package installation. None when warming was skipped or succeeded.
    pub model_warm_error: Option<CutError>,
    /// Supplemental metadata failure; never invalidates the installed tools.
    pub installation_record_error: Option<CutError>,
    /// Whether the direct base STT modules import in the new venv. This does not
    /// prove model loading or transcription; those can still fail independently.
    pub onnx_asr_ready: bool,
    /// Whether the FULL perception extras (whisperX fallback, auto-reframe detector,
    /// face framing, beat grid, OCR) passed dependency checking and their required
    /// module-import probe. This is package/runtime admission only; native product
    /// actions still require their own host qualification. BEST-EFFORT: false here
    /// does NOT mean the base dependency installation failed.
    pub full_perception_ready: bool,
    /// Human note about the extras outcome (e.g. why they were skipped) — surfaced
    /// for the audit trail; empty when everything installed.
    pub extras_note: Option<String>,
    /// Package-manager readback from the completed environment in `name==version`
    /// form. This records the actually resolved versions without treating a
    /// generated lock as a product contract.
    pub package_versions: Vec<String>,
    #[serde(skip)]
    record_dir: PathBuf,
    #[serde(skip)]
    pending_repair: Option<runtime_repair::RuntimeRepair>,
}

pub(crate) fn restoration_failure_result(error: &CutError) -> Option<serde_json::Value> {
    if !runtime_repair::is_restore_failure(error) {
        return None;
    }
    let name = if runtime_repair::recovery_is_live(error) {
        ".venv"
    } else {
        ".venv.previous"
    };
    let path = cut_perception::appdata_sidecar_dir()?.join(name);
    Some(serde_json::json!({
        "recovery_path": path.display().to_string(),
        "preservation_message": error.message,
        "suggested_action": error.suggested_action,
    }))
}

impl SetupOutcome {
    /// Record only when the job is ready to publish its outcome. Until then,
    /// dropping this value rolls any runtime replacement back.
    pub(crate) fn write_record(&mut self, prepared_online: bool) {
        if self.pending_repair.is_some() || self.model_warmed || prepared_online {
            self.installation_record_error =
                cut_perception::captions_installation::remember_captions_installation(
                    &self.record_dir,
                    &self.python_version,
                )
                .err();
        }
    }

    /// Explicitly restore the old runtime when a completed worker cannot publish.
    pub(crate) fn rollback_runtime(&mut self) -> Result<bool, CutError> {
        match self.pending_repair.take() {
            Some(mut repair) => repair.rollback(),
            None => Ok(false),
        }
    }

    /// Commit immediately before publishing the job outcome, without an await.
    pub(crate) fn commit_runtime(&mut self) -> Result<(), CutError> {
        if let Some(mut repair) = self.pending_repair.take() {
            repair.commit()?;
        }
        Ok(())
    }
}

/// Provision the perception venv. BLOCKING — call from a spawn_blocking task.
/// `warm_model` attempts to download and load the ONNX speech model.
/// Model preparation failures are retained separately from dependency setup. Every error is
/// actionable; nothing is left half-installed that the resolver would trust
/// (uv writes the venv atomically enough that a failed pip leaves an obviously
/// incomplete venv the doctor still reports as "deps missing").
///
/// `cancellation` is the job's: a cancel stops the running helper's process tree
/// and rolls back the unfinished venv. A restoration failure instead fails the
/// job with the recovery location and action.
pub(crate) fn setup_perception_for(
    warm_model: bool,
    progress: &ProgressFn,
    cancellation: &JobCancellation,
    selection: cut_perception::EffectiveSttSelection,
) -> Result<SetupOutcome, CutError> {
    setup_perception_inner(warm_model, progress, cancellation, &selection)
}

fn setup_perception_inner(
    warm_model: bool,
    progress: &ProgressFn,
    cancellation: &JobCancellation,
    selection: &cut_perception::EffectiveSttSelection,
) -> Result<SetupOutcome, CutError> {
    let _scope = CancellationScope::enter(cancellation);
    // Windows: the packages need Microsoft's Visual C++ runtime; refuse before
    // downloading anything when it is missing (vc_runtime.rs).
    crate::vc_runtime::require_for("Captions and transcription")?;
    // ---- 0. locate the bundled requirements + the venv target ----------------
    let (_py, script) = cut_perception::sidecar_paths();
    let requirements = script
        .parent()
        .map(|d| d.join("requirements.txt"))
        .filter(|p| p.is_file())
        .ok_or_else(|| {
            CutError::new(
                error_codes::IO,
                "perception requirements.txt not found beside instruments.py",
                format!("looked next to {}", script.display()),
            )
            .with_outside_cause()
            .with_suggested_action("reinstall the app — the perception payload is missing")
        })?;
    // The FULL perception policy (whisperX fallback, auto-reframe detector, face
    // framing, beat grid, OCR) is bundled beside the base policy. It is resolved
    // at consent time by uv against ready-to-install wheels; an older bundle
    // without this source input remains a valid base-only installation.
    let requirements_full = script.parent().and_then(|dir| {
        let path = dir.join("requirements-full.txt");
        path.is_file().then_some(path)
    });
    let sidecar_dir = cut_perception::appdata_sidecar_dir().ok_or_else(|| {
        CutError::new(
            error_codes::IO,
            "no app-data perception directory (HOME/LOCALAPPDATA unset)",
            "the account app-data folder could not be determined",
        )
        .with_suggested_action(
            "Restore the account home or app-data folder, then install captions again.",
        )
    })?;
    std::fs::create_dir_all(&sidecar_dir).map_err(io_err("create perception dir"))?;
    let default_venv_dir = sidecar_dir.join(".venv");
    // A healthy interpreter selected by Doctor may be outside app-data. Reuse
    // it without changing it, including when no installation receipt exists.
    if warm_model {
        let installation = cut_perception::captions_installation::inspect_captions_installation();
        if installation.state == cut_perception::captions_installation::InstallationState::Ready {
            if let Some(python) = installation.python.as_deref() {
                if crate::doctor::perception_card::selected_runtime_ready(python, selection) {
                    let target = runtime_repair::target_for(Some(python), &default_venv_dir).ok();
                    let is_default = target.as_deref() == Some(default_venv_dir.as_path());
                    // All setups share the app-data lock. A healthy external
                    // runtime stays read-only unless a prior swap needs recovery.
                    let _global_lock = if is_default {
                        None
                    } else {
                        Some(runtime_repair::RuntimeRepair::lock_only(&default_venv_dir)?)
                    };
                    let _recovery = target
                        .as_deref()
                        .filter(|path| {
                            is_default || runtime_repair::RuntimeRepair::needs_recovery(path)
                        })
                        .map(runtime_repair::RuntimeRepair::begin)
                        .transpose()?;
                    if let Some(outcome) = try_existing_venv_model_only(
                        &sidecar_dir,
                        python,
                        &script,
                        requirements_full.is_some(),
                        progress,
                        selection,
                    )? {
                        return Ok(outcome);
                    }
                }
            }
        }
    }
    // A Runner-provided runtime is an immutable, externally managed receipt.
    // It is never replaced by the ordinary installer.
    if cut_perception::native_runtime_context()?.is_some() {
        return Err(CutError::new(
            error_codes::SIDECAR,
            "The prepared captions tools cannot run. Cut did not change them.",
            "The prepared native runtime cannot be replaced by ordinary setup.",
        )
        .with_suggested_action(
            "Reinstall ShellX Cut, or ask the provider of the prepared tools for a working copy, then try again.",
        ));
    }
    let installation = cut_perception::captions_installation::inspect_captions_installation();
    let live_venv_dir =
        runtime_repair::target_for(installation.python.as_deref(), &default_venv_dir)?;
    let global_lock = if live_venv_dir == default_venv_dir {
        None
    } else {
        Some(runtime_repair::RuntimeRepair::lock_only(&default_venv_dir)?)
    };
    let mut repair = runtime_repair::RuntimeRepair::begin(&live_venv_dir)?;
    repair.hold_global_lock(global_lock);
    let old_python = venv_python_path(&live_venv_dir);
    let old_capabilities = if old_python.is_file() {
        runtime_capabilities::probe(&old_python)?
    } else {
        std::collections::BTreeSet::new()
    };

    // The runtime may have broken after the preflight's model-only probe.
    // Recheck full-install floors before building a replacement in that case.
    crate::doctor::setup_disk::require_destination_free_space(
        "Captions and transcription",
        Some(&live_venv_dir),
        crate::doctor::setup_disk::PERCEPTION_MIN_FREE_BYTES,
        None,
    )?;
    crate::doctor::setup_disk::require_destination_free_space(
        "Captions and transcription",
        cut_media::toolpath::appdata_tools_dir().as_deref(),
        crate::doctor::setup_disk::UV_MIN_FREE_BYTES,
        None,
    )?;
    let venv_dir = repair.stage();
    let venv_python = venv_python_path(&venv_dir);

    // ---- 1. uv: env override, else consented download (fetch.rs) ------------
    progress(0.02, "locating uv");
    let uv = resolve_uv(progress)?;
    check_cancelled()?;
    let uv_version = run_capture(&uv, &["--version"])
        .ok()
        .map(|s| s.trim().to_string());
    check_cancelled()?;

    // ---- 2. standalone CPython (uv-managed; no system python dependency) -----
    progress(0.22, "installing Python runtime");
    let managed_python = select_managed_python(&uv, progress, 0.22, 0.40)?;

    // ---- 3. create the venv on that interpreter ------------------------------
    progress(0.42, "creating venv");
    // Build in a private sibling, leaving the existing runtime untouched.
    let mut partial_venv = PartialVenv {
        dir: &venv_dir,
        armed: true,
    };
    run_streaming(
        &uv,
        &[
            "venv",
            venv_dir.to_str().unwrap_or_default(),
            "--python",
            managed_python_arg(&managed_python)?,
        ],
        "uv venv",
        progress,
        0.42,
        0.48,
    )?;
    runtime_repair::mark_created(&venv_dir)?;

    let python_version = confirmed_python_version(&venv_python)?;

    // ---- 4. install the BASE STT engine INTO that venv (MUST succeed) --------
    //
    // CRITICAL PATH: only onnx-asr (onnxruntime-based, ships prebuilt wheels for
    // win/mac/linux on cp312). `--only-binary :all:` forbids ANY source build, so a
    // fresh user box with no MSVC/LLVM can never hit pip's "build failures …"
    // dead-end — uv either installs the wheel or fails FAST with "no usable wheels"
    // (which we translate to a non-developer message). This is what makes
    // transcription "just work" on a clean machine.
    let vpy = venv_python.to_str().unwrap_or_default();
    progress(0.50, "installing the transcription engine");
    let base_args = base_perception_install_args(vpy, &requirements)?;
    run_streaming(
        &uv,
        &base_args,
        "uv pip install transcription engine",
        progress,
        0.50,
        0.60,
    )?;
    verify_perception_dependencies(&uv, vpy, "base transcription engine", progress, 0.60, 0.605)?;
    progress(0.61, "verifying base transcription engine");
    windows_runtime::check_environment(&venv_dir, &managed_python.path, "base")?;
    verify_base_onnx_asr_import(&venv_python)?;

    // ---- 5. install the perception extras (BEST-EFFORT, current wheels) -------
    //
    // This intentionally resolves the bundled policy at consent time rather than
    // shipping a platform-specific generated lock. Wheel-only installation and
    // uv's explicit CPU torch backend keep a fresh machine off source builds and
    // CUDA/NVIDIA payloads. An installer failure remains best-effort only when the
    // final shared-venv dependency and STT checks still pass.
    let full_install = requirements_full.as_ref().map(|requirements_full| {
        progress(
            0.62,
            "installing perception tools (captions, scenes, silence, auto-reframe, OCR)",
        );
        full_perception_install_args(vpy, requirements_full).and_then(|args| {
            run_streaming(
                &uv,
                &args,
                "uv pip install perception tools",
                progress,
                0.62,
                0.86,
            )
        })
    });

    // The extras share this venv. Even an optional-install failure can have
    // changed its resolved graph, so every successful outcome needs a final
    // dependency check and STT import before the actual final package receipt.
    // A cancel during the optional install must end the whole setup, not be
    // swallowed as a best-effort extras failure.
    check_cancelled()?;
    progress(0.865, "checking final perception dependencies");
    verify_perception_dependencies(
        &uv,
        vpy,
        "final perception environment",
        progress,
        0.865,
        0.88,
    )?;
    progress(0.885, "verifying final transcription engine");
    let final_runtime =
        windows_runtime::check_environment(&venv_dir, &managed_python.path, "perception tools");
    verify_final_onnx_asr_import(&venv_python)?;
    let onnx_asr_ready = true;

    let (full_perception_ready, extras_note) = match full_install {
        Some(Ok(())) => {
            match final_runtime.and_then(|()| verify_full_perception_imports(&venv_python)) {
                Ok(()) => (true, None),
                Err(e) => {
                    let note = format!(
                    "the current compatible perception tools installed but did not pass their module-import check ({}); \
                     the base transcription dependencies are installed",
                    e.message
                );
                    progress(0.90, &note);
                    (false, Some(note))
                }
            }
        }
        Some(Err(e)) => {
            let note = format!(
                "the current compatible perception tools could not be installed ({}); \
                 the base transcription dependencies are installed",
                e.message
            );
            progress(0.90, &note);
            (false, Some(note))
        }
        None => (
            false,
            Some(
                "perception extras file not shipped in this build; \
                 transcription engine installed"
                    .to_string(),
            ),
        ),
    };
    let package_versions = installed_package_versions(&uv, vpy)?;
    check_cancelled()?;
    let selected = cut_perception::ordinary_stt::ordinary_model_for_selection(
        selection.model.as_deref(),
        selection.language.as_deref(),
    );
    let whisper_selected = matches!(
        cut_perception::ordinary_stt::classify_stt_model(Some(selected)),
        cut_perception::ordinary_stt::OrdinarySttFamily::Whisper { .. }
    );
    if whisper_selected {
        verify_new_whisperx_vad(&venv_python)?;
    }
    if !crate::doctor::perception_card::selected_runtime_ready(&venv_python, selection) {
        return Err(CutError::new(
            error_codes::SIDECAR,
            "The replacement captions tools could not run the selected model.",
            "The staged runtime did not pass its selected-model import check.",
        )
        .with_suggested_action("Check the setup details and try Install captions again."));
    }
    if !old_capabilities.is_empty() {
        let new_capabilities = runtime_capabilities::probe(&venv_python)?;
        runtime_capabilities::require_superset(&old_capabilities, &new_capabilities)?;
    }
    // Rename only after the new environment imports. Validate again at its live
    // path: virtual environments may contain absolute paths to the staging dir.
    repair.swap()?;
    partial_venv.armed = false;
    #[cfg(test)]
    if std::env::var_os("SHELLX_CUT_TEST_PANIC_AFTER_SWAP").is_some() {
        panic!("injected panic after captions swap");
    }
    let venv_python = venv_python_path(&live_venv_dir);
    let final_setup = (|| -> Result<_, CutError> {
        if !crate::doctor::perception_card::selected_runtime_ready(&venv_python, selection) {
            return Err(CutError::new(
                error_codes::SIDECAR,
                "The replacement captions tools could not run after installation.",
                "The selected-model import check failed after moving the staged runtime.",
            )
            .with_suggested_action("Try Install captions again or check the runtime details."));
        }
        if !old_capabilities.is_empty() {
            let new_capabilities = runtime_capabilities::probe(&venv_python)?;
            runtime_capabilities::require_superset(&old_capabilities, &new_capabilities)?;
        }
        if whisper_selected && !verify_packaged_whisperx_vad(&venv_python, &script, &sidecar_dir)? {
            check_cancelled()?;
            return Err(CutError::new(
                error_codes::SIDECAR,
                "The WhisperX voice detector failed verification.",
                "The installed detector could not be verified at the final runtime path.",
            )
            .with_suggested_action("Try Install captions again."));
        }
        let result = if warm_model {
            let (warmed, error, model) = prepare_selected_speech_model(
                &venv_python,
                &script,
                &sidecar_dir,
                progress,
                0.91,
                0.99,
                selection,
            )?;
            (warmed, error, Some(model))
        } else {
            (false, None, None)
        };
        check_cancelled()?;
        Ok(result)
    })();
    let (model_warmed, model_warm_error, prepared_model) = match final_setup {
        Ok(result) => result,
        Err(error) => {
            return match repair.rollback() {
                Ok(verified) => Err(runtime_repair::describe_rollback(error, verified)),
                Err(restore) => Err(restore),
            }
        }
    };
    // Keep the rollback guard until the async job has actually completed; a
    // cancellation between the worker and the final doctor scan must restore
    // the previous runtime too.
    let installation_record_error = None;

    progress(
        1.0,
        if model_warm_error.is_some() {
            "caption tools installed; speech model preparation failed"
        } else {
            "caption tools installed"
        },
    );
    Ok(SetupOutcome {
        venv_python: venv_python.display().to_string(),
        managed_python: managed_python.path.display().to_string(),
        python_version,
        uv_version,
        model_warmed,
        prepared_model,
        model_warm_error,
        installation_record_error,
        onnx_asr_ready,
        full_perception_ready,
        extras_note,
        package_versions,
        record_dir: sidecar_dir,
        pending_repair: Some(repair),
    })
}

// The voice detector is packaged by WhisperX rather than downloaded by the
// model preparer. New installations are checked before runtime publication;
// retries use the same verification-record rule as other pinned model files.
fn whisperx_vad_probe(size: u64, sha256: Option<&str>) -> String {
    let hash = sha256.map_or("None".to_string(), |value| format!("{value:?}"));
    format!("import hashlib, pathlib, sys, whisperx.vads.pyannote as v\np = pathlib.Path(v.__file__).resolve().parent.parent / 'assets' / 'pytorch_model.bin'\nexpected = {hash}\nok = p.is_file() and p.stat().st_size == {size}\nif ok and expected is not None:\n    ok = hashlib.sha256(p.read_bytes()).hexdigest() == expected\nif not ok:\n    if expected is not None and p.is_file() and p.resolve().is_relative_to(pathlib.Path(sys.prefix).resolve()):\n        p.unlink()\n    raise ValueError('WhisperX voice detector does not match the pinned model')\nprint('shellx-cut-whisperx-vad-ok')")
}

fn check_whisperx_vad(python: &Path, verify_hash: bool) -> bool {
    let asset = &cut_perception::caption_model_manifest::manifest()
        .whisperx_vad
        .files[0];
    let probe = whisperx_vad_probe(asset.size, verify_hash.then_some(asset.sha256.as_str()));
    run_capture(python, &["-c", &probe]).is_ok_and(|output| {
        output
            .lines()
            .any(|line| line.trim() == "shellx-cut-whisperx-vad-ok")
    })
}

fn verify_new_whisperx_vad(python: &Path) -> Result<(), CutError> {
    if check_whisperx_vad(python, true) {
        Ok(())
    } else {
        Err(CutError::new(
            error_codes::SIDECAR,
            "WhisperX voice detection failed verification",
            "The newly installed voice detector did not match the pinned model.",
        )
        .with_suggested_action("Check the captions setup details and try Install captions again."))
    }
}

fn verify_packaged_whisperx_vad(
    python: &Path,
    script: &Path,
    sidecar_dir: &Path,
) -> Result<bool, CutError> {
    let model_script = script.with_file_name("ordinary_speech_models.py");
    let model_root = sidecar_dir.join("models");
    let output = run_capture(
        python,
        &[
            model_script.to_str().unwrap_or_default(),
            "--verify-whisperx-vad",
            "--root",
            model_root.to_str().unwrap_or_default(),
        ],
    )?;
    output
        .lines()
        .find_map(|line| {
            serde_json::from_str::<serde_json::Value>(line)
                .ok()
                .and_then(|value| {
                    value
                        .get("voice_detector_verified")
                        .and_then(serde_json::Value::as_bool)
                })
        })
        .ok_or_else(|| {
            CutError::new(
                error_codes::SIDECAR,
                "The voice detector could not be checked.",
                "The verification process did not return a valid result.",
            )
            .with_suggested_action("Check the captions setup details and try again.")
        })
}

fn try_existing_venv_model_only(
    sidecar_dir: &Path,
    venv_python: &Path,
    script: &Path,
    has_full_requirements: bool,
    progress: &ProgressFn,
    selection: &cut_perception::EffectiveSttSelection,
) -> Result<Option<SetupOutcome>, CutError> {
    if !venv_python.is_file()
        || !crate::doctor::perception_card::selected_runtime_ready(venv_python, selection)
    {
        return Ok(None);
    }
    let python_version = run_capture(venv_python, &["--version"])?
        .trim()
        .trim_start_matches("Python ")
        .to_string();
    let onnx_asr_ready = onnx_asr_import_ready(venv_python).is_ok();
    let full_imports_ready =
        has_full_requirements && verify_full_perception_imports(venv_python).is_ok();
    let full_perception_ready = !has_full_requirements || full_imports_ready;
    let selected = cut_perception::ordinary_stt::ordinary_model_for_selection(
        selection.model.as_deref(),
        selection.language.as_deref(),
    );
    let whisper_selected = matches!(
        cut_perception::ordinary_stt::classify_stt_model(Some(selected)),
        cut_perception::ordinary_stt::OrdinarySttFamily::Whisper { .. }
    );
    if whisper_selected && !verify_packaged_whisperx_vad(venv_python, script, sidecar_dir)? {
        check_cancelled()?;
        return Ok(None);
    }
    check_cancelled()?;
    progress(0.15, "caption tools ready; preparing speech model");
    let (model_warmed, model_warm_error, prepared_model) = prepare_selected_speech_model(
        venv_python,
        script,
        sidecar_dir,
        progress,
        0.15,
        0.98,
        selection,
    )?;
    progress(
        1.0,
        if model_warm_error.is_some() {
            "caption tools installed; speech model preparation failed"
        } else {
            "speech model ready"
        },
    );
    let installation_record_error = None;
    Ok(Some(SetupOutcome {
        venv_python: venv_python.display().to_string(),
        managed_python: venv_python.display().to_string(),
        python_version,
        uv_version: None,
        model_warmed,
        prepared_model: Some(prepared_model),
        model_warm_error,
        installation_record_error,
        onnx_asr_ready,
        full_perception_ready,
        extras_note: (!full_perception_ready).then(|| {
            "The optional perception tools are not installed; base transcription remains available."
                .to_string()
        }),
        package_versions: Vec::new(),
        record_dir: sidecar_dir.to_path_buf(),
        pending_repair: None,
    }))
}

fn prepare_selected_speech_model(
    venv_python: &Path,
    script: &Path,
    sidecar_dir: &Path,
    progress: &ProgressFn,
    band_lo: f32,
    band_hi: f32,
    selection: &cut_perception::EffectiveSttSelection,
) -> Result<(bool, Option<CutError>, String), CutError> {
    use cut_perception::ordinary_stt::{
        classify_stt_model, ordinary_model_for_selection, OrdinarySttFamily,
    };
    let model_script = script.with_file_name("ordinary_speech_models.py");
    let model_root = sidecar_dir.join("models");
    let script_arg = model_script.to_str().unwrap_or_default();
    let root_arg = model_root.to_str().unwrap_or_default();
    let selected =
        ordinary_model_for_selection(selection.model.as_deref(), selection.language.as_deref());
    let family = classify_stt_model(Some(selected));
    progress(band_lo, "preparing speech model");
    let outcome = match family {
        OrdinarySttFamily::Parakeet { model_id } | OrdinarySttFamily::CustomOnnx { model_id } => {
            run_streaming(
                venv_python,
                &[
                    script_arg,
                    "--prepare",
                    "--model",
                    &model_id,
                    "--root",
                    root_arg,
                ],
                "model download",
                progress,
                band_lo,
                band_hi,
            )
        }
        OrdinarySttFamily::Canary { model_id } => {
            let mid = band_lo + (band_hi - band_lo) * 0.5;
            let first = run_streaming(
                venv_python,
                &[
                    script_arg,
                    "--prepare",
                    "--model",
                    &model_id,
                    "--root",
                    root_arg,
                ],
                "model download",
                progress,
                band_lo,
                mid,
            );
            check_cancelled()?;
            match first {
                Ok(()) => {
                    progress(mid, "preparing word aligner (about 1.2 GB)");
                    run_streaming(
                        venv_python,
                        &[script_arg, "--prepare-aligner", "--root", root_arg],
                        "word aligner download",
                        progress,
                        mid,
                        band_hi,
                    )
                }
                Err(error) => Err(error),
            }
        }
        OrdinarySttFamily::Whisper { model_name } => {
            let language = cut_perception::whisper_aligner::selected_language(
                &model_name,
                selection.language.as_deref(),
            );
            let mid = band_lo + (band_hi - band_lo) * 0.5;
            let model_id = format!("whisper-{model_name}");
            let first = if cut_perception::ordinary_stt::inspect_ordinary_stt(Some(&model_id)).ready
            {
                Ok(())
            } else {
                run_streaming(
                    venv_python,
                    &[
                        script_arg,
                        "--prepare-whisper",
                        "--model",
                        &model_name,
                        "--root",
                        root_arg,
                    ],
                    "model download",
                    progress,
                    band_lo,
                    mid,
                )
            };
            check_cancelled()?;
            match first {
                Ok(()) => match language {
                    Some(language) => run_streaming(
                        venv_python,
                        &[script_arg, "--prepare-whisper-aligner", "--language", &language, "--root", root_arg],
                        "word aligner download",
                        progress,
                        mid,
                        band_hi,
                    ),
                    None => Err(CutError::new(
                        error_codes::SIDECAR,
                        "The speech model is ready, but the word aligner depends on the detected language.",
                        "Automatic language detection cannot choose a word aligner before transcription.",
                    ).with_suggested_action("Transcribe while online to fetch the detected language's word aligner.")),
                },
                Err(error) => Err(error),
            }
        }
    };
    check_cancelled()?;
    Ok(match outcome {
        Ok(()) => (true, None, selected.to_string()),
        Err(error) => (false, Some(error), selected.to_string()),
    })
}

// Match the ordinary transcription selector's explicit model families.
#[cfg(test)]
fn onnx_warm_model_id(selected: Option<&str>) -> Option<&str> {
    let selected = selected.map(str::trim).filter(|value| !value.is_empty());
    let model = selected.unwrap_or("nemo-parakeet-tdt-0.6b-v3");
    let lowered = model.to_ascii_lowercase();
    if lowered.starts_with("whisper-") || lowered.starts_with("whisperx-") {
        None
    } else if lowered == "canary"
        || lowered.starts_with("canary-")
        || lowered.starts_with("nemo-canary")
        || lowered.starts_with("canary@")
    {
        let canary = model.split('@').next().unwrap_or(model).trim();
        if matches!(
            canary.to_ascii_lowercase().as_str(),
            "canary" | "canary-1b-v2"
        ) {
            Some("nemo-canary-1b-v2")
        } else {
            Some(canary)
        }
    } else {
        Some(model)
    }
}

// ===========================================================================
// The MATANYONE2 premium runtime provisioner (`system.setup_matte{model:matanyone}`)
// ===========================================================================
//
// Same uv-provisioned pattern as setup_perception, but builds a SEPARATE, isolated
// torch venv (kept apart from the perception venv so the premium tier can never
// perturb transcription/captions/reframe). Installs cu132 torch + the curated
// INFERENCE-ONLY deps (no thinplate[train]/PySide6/gradio/tensorboard) + the
// matanyone2 package (git, --no-deps), then fetches the 141 MB checkpoint. The
// Separate non-commercial licence (S-Lab License 1.0); no acceptance flag required.

/// Stable torch 2.15.0 default CUDA family (PyPI's CUDA 13.2 runtime).
/// Upstream retains sm_75/80/86/90/100/120 but dropped sm_70 (Volta).
const TORCH_CU132_INDEX: &str = "https://download.pytorch.org/whl/cu132";

// PyTorch's cu132 index replaces PyPI during the torch install and serves only
// filelock <= 4.2.4 (30 advisories published 2026-12-04). Upgrade to the clean
// PyPI release right after the torch step on non-macOS hosts.
const PREMIUM_FILELOCK_PIN: &str = "filelock==4.3.3";

/// Admission uses the pinned wheel's measured flags, not names/marketing years.
/// The installed-wheel proof must match these facts when the pins are reviewed.
const PREMIUM_CUDA_ARCHS: &str = "sm_75 sm_80 sm_86 sm_90 sm_100 sm_120";

pub(crate) fn require_premium_gpu_generation(cap: Option<(u32, u32)>) -> Result<(), CutError> {
    if cap == Some((7, 0)) {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "This graphics card is too old for the premium background removal. The standard background removal works on it.",
            "the pinned premium wheel no longer contains sm_70 (Volta) kernels",
        ).with_suggested_action("use system.setup_matte{model:\"rvm\"} for standard background removal, or install Premium on a supported NVIDIA card"));
    }
    Ok(())
}

/// MatAnyone2's INFERENCE-ONLY dependencies (curated set; the upstream
/// core deps drag thinplate[training]/PySide6/gradio/tensorboard/cchardet we don't
/// need and that break a clean install).
const MATANYONE_DEPS: &[&str] = &[
    // This venv is independent of captions: protect its own companion graph.
    "setuptools>=84.1.0",
    "opencv-python-headless",
    "tqdm",
    "imageio",
    "imageio-ffmpeg",
    "numpy",
    "Pillow",
    "hydra-core",
    "omegaconf",
    "einops",
    "kornia",
    "safetensors",
    "huggingface_hub",
    "requests",
    "av",
    "scipy",
    "gdown",
    "gitpython",
    "easydict",
];

use source_archive::{
    fetch_verified_source_archive, install_sam2_from_spec, MATANYONE_SRC, SAM2_SRC,
};

#[cfg(all(test, target_os = "linux"))]
#[path = "matte_source_archive_tests.rs"]
mod matte_source_archive_tests;

/// The SAM2 weights (HF, 323 MB .pt + 323 MB safetensors, Apache-2.0), pre-fetched into `<matanyone>/hf` at
/// a pinned revision so `sam2_runner.py` loads them offline deterministically.
const SAM2_HF_ID: &str = "facebook/sam2-hiera-base-plus";
const SAM2_HF_REVISION: &str = "98efa66555fceff5f74ad281fb8003536dcfb6ff";

/// Pre-fetch the SAM2 weights into a controlled HF cache (argv: hf_home, repo_id, revision).
const PREFETCH_SAM2_PY: &str = r#"
import os, sys
os.environ['HF_HOME'] = sys.argv[1]
from huggingface_hub import snapshot_download
snapshot_download(sys.argv[2], revision=sys.argv[3])
print('sam2 weights fetched to', sys.argv[1])
"#;

/// Result of a successful premium provisioning.
#[derive(Debug, Clone, serde::Serialize)]
pub struct MatanyoneSetupOutcome {
    pub venv_python: String,
    pub checkpoint: String,
    pub uv_version: Option<String>,
    /// Whether `import matanyone2, torch` succeeds in the new venv.
    pub matanyone_ready: bool,
    /// Whether torch reports a usable CUDA device (false = CPU-only, slow).
    pub cuda_available: bool,
}

/// Provision the premium MatAnyone2 venv + checkpoint. BLOCKING — call from a
/// spawn_blocking task. Nothing
/// half-installed is trusted (the doctor re-scan reports the real state).
///
/// `cancellation` is the job's, with the same rules as [`setup_perception_for`]: a cancel
/// stops the running helper's process tree at once, ends the setup as
/// `job_cancelled` and removes the unfinished premium venv.
pub fn setup_matanyone(
    progress: &ProgressFn,
    cancellation: &JobCancellation,
) -> Result<MatanyoneSetupOutcome, CutError> {
    let _scope = CancellationScope::enter(cancellation);
    let venv_dir = crate::matte::matanyone_venv_dir().ok_or_else(|| {
        CutError::new(
            error_codes::IO,
            "no app-data matanyone directory (HOME/LOCALAPPDATA unset)",
            "the account app-data folder could not be determined",
        )
        .with_suggested_action(
            "Restore the account home or app-data folder, then install Background Removal again.",
        )
    })?;
    if let Some(parent) = venv_dir.parent() {
        std::fs::create_dir_all(parent).map_err(io_err("create matanyone dir"))?;
    }
    let venv_python = venv_python_path(&venv_dir);

    // ---- 1. uv (env override or consented download) --------------------------
    progress(
        0.02,
        "preparing background removal (models: 141 MB + 323 MB + 323 MB; tools: several GB)",
    );
    let uv = resolve_uv(progress)?;
    check_cancelled()?;
    let uv_version = run_capture(&uv, &["--version"])
        .ok()
        .map(|s| s.trim().to_string());
    check_cancelled()?;

    // ---- 2. standalone CPython 3.12 (MatAnyone2 runtime) ---------------------
    progress(0.10, "installing Python runtime");
    let managed_python = select_managed_python(&uv, progress, 0.10, 0.16)?;

    // ---- 3. the isolated venv (clean rebuild) --------------------------------
    progress(0.17, "creating premium venv");
    let _ = std::fs::remove_dir_all(&venv_dir);
    let mut partial_venv = PartialVenv {
        dir: &venv_dir,
        armed: true,
    };
    run_streaming(
        &uv,
        &[
            "venv",
            venv_dir.to_str().unwrap_or_default(),
            "--python",
            managed_python_arg(&managed_python)?,
        ],
        "uv venv",
        progress,
        0.17,
        0.20,
    )?;

    let vpy = venv_python.to_str().unwrap_or_default();

    let matanyone_dir = crate::matte::matanyone_dir().ok_or_else(|| {
        CutError::new(
            error_codes::IO,
            "no matanyone dir",
            "this account has no known home or app-data folder",
        )
        .with_suggested_action(
            "restore this account's home or app-data folder, then run system.setup_matte again",
        )
    })?;
    let src_dir = matanyone_dir.join("src");
    let src_str = src_dir.to_str().unwrap_or_default();
    progress(0.21, "verifying MatAnyone2 source");
    fetch_verified_source_archive(&venv_python, &MATANYONE_SRC, &src_dir, progress, 0.21, 0.22)?;

    // ---- 4. platform-selected torch (the big one, ~3 GB on CUDA) ------------
    // macOS must use its platform build from uv's default index. The cu132
    // index is NVIDIA-only, so keeping it for macOS makes the ordinary installer
    // select an inapplicable package source. Windows and Linux retain the pinned
    // CUDA route; this is source selection, not a compatibility claim.
    let macos = cfg!(target_os = "macos");
    progress(
        0.22,
        if macos {
            "installing PyTorch for macOS — this can take a few minutes"
        } else {
            "installing PyTorch (CUDA, ~3 GB — this can take a few minutes)"
        },
    );
    for (index, step_args) in premium_torch_install_steps(vpy, macos).iter().enumerate() {
        let (label, band_lo, band_hi) = if index == 0 {
            ("uv pip install torch", 0.22, 0.55)
        } else {
            ("uv pip install filelock", 0.55, 0.56)
        };
        run_streaming(&uv, step_args, label, progress, band_lo, band_hi)?;
    }

    // ---- 5. curated inference deps -------------------------------------------
    progress(0.56, "installing MatAnyone2 dependencies");
    let mut deps_args: Vec<&str> = vec!["pip", "install", "--python", vpy];
    deps_args.extend_from_slice(MATANYONE_DEPS);
    run_streaming(&uv, &deps_args, "uv pip install deps", progress, 0.56, 0.70)?;

    // ---- 6. the matanyone2 package (pinned source → EDITABLE, no wheel build) -
    progress(0.77, "installing MatAnyone2");
    run_streaming(
        &uv,
        &[
            "pip",
            "install",
            "--python",
            vpy,
            "--no-deps",
            "-e",
            src_str,
        ],
        "uv pip install matanyone2",
        progress,
        0.77,
        0.80,
    )?;

    // ---- 7. the checkpoint (141 MB, sha-pinned) ------------------------------
    check_cancelled()?;
    progress(0.80, "downloading the MatAnyone2 checkpoint (141 MB)");
    let checkpoint = crate::matte::install_matanyone_model(&|f, m| {
        // The download cannot be interrupted: say so while a cancel waits for it.
        if m.starts_with("downloading") {
            progress(
                0.80 + f * 0.08,
                &format!("{m}; a cancel stops right after it"),
            )
        } else {
            progress(0.80 + f * 0.08, m)
        }
    })?;
    check_cancelled()?;

    // ---- 7b. SAM2 (Apache-2.0) — the click-to-pick-subject seed ---------------
    install_sam2_from_spec(&venv_python, &uv, vpy, &matanyone_dir, &SAM2_SRC, progress)?;
    let hf_dir = crate::matte::matanyone_dir().map(|d| d.join("hf"));
    if let Some(hf) = hf_dir.as_ref().and_then(|p| p.to_str()) {
        progress(0.93, "downloading the SAM2 weights (323 MB + 323 MB)");
        run_streaming(
            &venv_python,
            &["-c", PREFETCH_SAM2_PY, hf, SAM2_HF_ID, SAM2_HF_REVISION],
            "fetch sam2 weights",
            progress,
            0.93,
            0.95,
        )?;
    }

    // ---- 8. verify the runtime imports + report CUDA -------------------------
    progress(0.96, "verifying the premium runtime");
    let probe = run_capture(
        &venv_python,
        &[
            "-c",
            "import matanyone2, sam2, torch, sys; actual = getattr(torch._C, '_cuda_getArchFlags', lambda: None)(); assert actual is None or set(actual.split()) == set(sys.argv[1].split()), 'premium wheel architecture list changed: ' + str(actual); print('ok', torch.cuda.is_available())",
            PREMIUM_CUDA_ARCHS,
        ],
    ).map_err(|error| {
        CutError::new(
            error_codes::SIDECAR,
            "Premium background removal could not verify its tools.",
            format!("{}: {}", error.message, error.cause),
        ).with_outside_cause().with_suggested_action("Use Standard background removal and report this failed premium installation; do not override the wheel source")
    })?;
    let cuda_available = parse_matanyone_probe(&probe)?;
    check_cancelled()?;
    partial_venv.armed = false;

    progress(1.0, "premium background removal ready");
    Ok(MatanyoneSetupOutcome {
        venv_python: venv_python.display().to_string(),
        checkpoint: checkpoint.display().to_string(),
        uv_version,
        // An unsuccessful or malformed import probe now returns Err above, so a
        // successful setup result is an actual import-ready result.
        matanyone_ready: true,
        cuda_available,
    })
}

/// Select the reviewed PyTorch source by product target. The platform boolean
/// is injected so the policy stays unit-testable on every development host.
fn premium_torch_install_args(venv_python: &str, macos: bool) -> Vec<&str> {
    let mut args = vec![
        "pip",
        "install",
        "--python",
        venv_python,
        "torch==2.15.0",
        "torchvision==0.29.2",
    ];
    if !macos {
        args.extend(["--index-url", TORCH_CU132_INDEX]);
    }
    args
}

/// Ordered `uv` steps for installing PyTorch and, on non-macOS, replacing the
/// cu132 index's `filelock` from the default PyPI index.
fn premium_torch_install_steps(venv_python: &str, macos: bool) -> Vec<Vec<&str>> {
    let mut steps = vec![premium_torch_install_args(venv_python, macos)];
    if !macos {
        steps.push(vec![
            "pip",
            "install",
            "--python",
            venv_python,
            PREMIUM_FILELOCK_PIN,
        ]);
    }
    steps
}

/// Interpret the exact stdout emitted by the final premium-runtime probe.
/// A setup job must not be marked successful when its required imports fail or
/// when the probe does not identify its device state.
fn parse_matanyone_probe(probe: &str) -> Result<bool, CutError> {
    match probe.split_whitespace().collect::<Vec<_>>().as_slice() {
        ["ok", "True"] => Ok(true),
        ["ok", "False"] => Ok(false),
        _ => Err(
            CutError::new(
                error_codes::SIDECAR,
                "premium background-removal runtime failed verification",
                format!("expected `ok True` or `ok False` from the runtime probe; got {probe:?}"),
            ).with_outside_cause()
            .with_suggested_action(
                "retry the premium installation; if it persists, use the standard Background Removal tool",
            ),
        ),
    }
}

/// Platform venv python path (POSIX `.venv/bin/python`, Windows
/// `.venv\Scripts\python.exe`) — mirrors cut_perception::sidecar::venv_python.
fn venv_python_path(venv: &Path) -> PathBuf {
    if cfg!(windows) {
        venv.join("Scripts").join("python.exe")
    } else {
        venv.join("bin").join("python")
    }
}

/// Resolve a uv binary: the SHELLX_CUT_UV override (test/dev), else a consented
/// download via the fetch allow-list (installs to `<tools>/uv/bin/uv[.exe]`).
fn resolve_uv(progress: &ProgressFn) -> Result<PathBuf, CutError> {
    // An override counts only when absolute: a relative value would be read
    // against the current folder, which may be a received project.
    if let Some(p) = std::env::var_os(ENV_UV) {
        let p = PathBuf::from(p);
        if p.is_absolute() {
            return Ok(p);
        }
    }
    // Already installed by a prior setup? Reuse it (no re-download).
    if let Some(tools) = cut_media::toolpath::appdata_tools_dir() {
        let existing = tools.join("uv").join("bin").join(uv_exe());
        if existing.is_file() {
            return Ok(existing);
        }
    }
    // Consented download (sha256-verified, staged-then-atomic). Map its 0..1 into
    // our 0.02..0.20 band.
    // The download cannot be interrupted, so the step says so: a job_cancel_pending
    // answer quotes this text while the cancel waits for it.
    progress(0.02, UV_DOWNLOAD_STEP);
    fetch::install_tool("uv", &|f, _| progress(0.02 + f * 0.18, UV_DOWNLOAD_STEP))?;
    let tools = cut_media::toolpath::appdata_tools_dir().ok_or_else(|| {
        CutError::new(
            error_codes::IO,
            "no app-data tools dir after uv install",
            "the account home or app-data location is unavailable",
        )
        .with_suggested_action(
            "Restore the account home or app-data folder, then retry installation.",
        )
    })?;
    Ok(tools.join("uv").join("bin").join(uv_exe()))
}

fn uv_exe() -> &'static str {
    if cfg!(windows) {
        "uv.exe"
    } else {
        "uv"
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ManagedPython {
    path: PathBuf,
    version: String,
}

/// Select a concrete uv-managed CPython 3.12 executable, installing the latest
/// compatible patch only when no usable managed interpreter exists.
///
/// The pre-install lookup retains the Windows recovery path from older uv
/// releases: a floating `cpython-3.12-windows-*` alias could be a plain
/// directory when the account could not create a junction. If its versioned
/// interpreter is already usable, we resolve it and never ask uv to replace the
/// broken alias. `--resolve-links` is mandatory: the subsequent venv receives
/// the real executable, never the floating alias.
fn select_managed_python(
    uv: &Path,
    progress: &ProgressFn,
    band_lo: f32,
    band_hi: f32,
) -> Result<ManagedPython, CutError> {
    if let Some(installed) = find_managed_python(uv)? {
        progress(
            band_hi,
            &format!("Python {} runtime already installed", installed.version),
        );
        return Ok(installed);
    }

    run_streaming(
        uv,
        &["python", "install", PYTHON_REQUEST],
        "uv python install",
        progress,
        band_lo,
        band_hi,
    )?;
    find_managed_python(uv)?.ok_or_else(|| {
        CutError::new(
            error_codes::SIDECAR,
            "uv installed Python but did not expose a usable CPython 3.12 executable",
            "the post-install managed Python lookup returned no resolved executable",
        )
        .with_suggested_action(
            "Choose Install captions again; if it persists, reinstall the captions runtime",
        )
    })
}

/// Return a concrete managed CPython selected by uv, or None when uv has no
/// installed compatible runtime. A malformed successful lookup is an error: it
/// must never fall through to venv creation with an alias or an arbitrary path.
fn find_managed_python(uv: &Path) -> Result<Option<ManagedPython>, CutError> {
    let mut probe = Command::new(uv);
    windows_runtime::apply_uv_environment(&mut probe, uv);
    probe.args([
        "python",
        "find",
        "--managed-python",
        "--no-python-downloads",
        "--no-project",
        "--resolve-links",
        PYTHON_REQUEST,
    ]);
    let output = run_setup_command(&mut probe, "managed Python lookup").map_err(|e| {
        if setup_cancelled() {
            return cancelled_error();
        }
        CutError::new(
            error_codes::JOB_FAILED,
            "could not locate the managed Python runtime",
            format!("{}: {e}", uv.display()),
        )
        .with_outside_cause()
        .with_suggested_action(
            "Choose Install captions again; if it persists, reinstall the captions runtime",
        )
    })?;
    if !output.status.success() {
        return Ok(None);
    }
    let path = managed_python_path(&String::from_utf8_lossy(&output.stdout)).ok_or_else(|| {
        CutError::new(
            error_codes::SIDECAR,
            "managed Python lookup returned no executable path",
            "uv reported success without a concrete Python executable",
        )
        .with_suggested_action(
            "Choose Install captions again; if it persists, reinstall the captions runtime",
        )
    })?;
    if !path.is_file() {
        return Err(CutError::new(
            error_codes::SIDECAR,
            "managed Python lookup returned an unusable executable",
            format!("{} is not a file", path.display()),
        )
        .with_outside_cause()
        .with_suggested_action(
            "Choose Install captions again; if it persists, reinstall the captions runtime",
        ));
    }
    let output = run_capture(&path, &["--version"])?;
    managed_python_identity(path, &output)
        .map(Some)
        .map_err(|cause| {
            CutError::new(
                error_codes::SIDECAR,
                "managed Python is not a compatible CPython 3.12 runtime",
                cause,
            )
            .with_outside_cause()
            .with_suggested_action(
                "Choose Install captions again; if it persists, reinstall the captions runtime",
            )
        })
}

fn managed_python_path(stdout: &str) -> Option<PathBuf> {
    let path = PathBuf::from(stdout.trim());
    (!path.as_os_str().is_empty()).then_some(path)
}

fn managed_python_identity(path: PathBuf, version_output: &str) -> Result<ManagedPython, String> {
    if !path.is_absolute() {
        return Err(format!(
            "resolved managed Python path is not absolute: {}",
            path.display()
        ));
    }
    let version = parse_compatible_python_version(version_output)
        .ok_or_else(|| format!("expected CPython {PYTHON_REQUEST}.*; got {version_output:?}"))?;
    Ok(ManagedPython { path, version })
}

fn managed_python_arg(managed: &ManagedPython) -> Result<&str, CutError> {
    managed.path.to_str().ok_or_else(|| {
        CutError::new(
            error_codes::IO,
            "managed Python path is not valid text",
            managed.path.display().to_string(),
        )
        .with_outside_cause()
        .with_suggested_action(
            "Choose Install captions again; if it persists, reinstall the captions runtime",
        )
    })
}

fn confirmed_python_version(python: &Path) -> Result<String, CutError> {
    let output = run_capture(python, &["--version"])?;
    parse_compatible_python_version(&output).ok_or_else(|| {
        CutError::new(
            error_codes::SIDECAR,
            "the new perception environment did not use CPython 3.12",
            format!("{} reported {output:?}", python.display()),
        )
        .with_outside_cause()
        .with_suggested_action(
            "Choose Install captions again; if it persists, reinstall the captions runtime",
        )
    })
}

fn parse_compatible_python_version(output: &str) -> Option<String> {
    let reported = output.trim().strip_prefix("Python ")?;
    let version = reported.split_whitespace().next()?;
    let mut parts = version.split('.');
    let major = parts.next()?.parse::<u16>().ok()?;
    let minor = parts.next()?.parse::<u16>().ok()?;
    let patch = parts.next()?.parse::<u16>().ok()?;
    if parts.next().is_some() || (major, minor) != (3, 12) {
        return None;
    }
    Some(format!("{major}.{minor}.{patch}"))
}

/// Arguments shared by the required base setup. Wheel-only is a product policy:
/// the installer never compiles an arbitrary source package on a user device.
fn base_perception_install_args<'a>(
    venv_python: &'a str,
    requirements: &'a Path,
) -> Result<Vec<&'a str>, CutError> {
    Ok(vec![
        "pip",
        "install",
        "--python",
        venv_python,
        "--only-binary",
        ":all:",
        "--strict",
        "-r",
        requirements_arg(requirements)?,
    ])
}

/// Arguments for the optional tools. `--torch-backend cpu` is uv's explicit
/// PyTorch-family source selection: it leaves ordinary dependencies on the
/// normal index while choosing CPU wheels for torch/vision/audio.
fn full_perception_install_args<'a>(
    venv_python: &'a str,
    requirements: &'a Path,
) -> Result<Vec<&'a str>, CutError> {
    Ok(vec![
        "pip",
        "install",
        "--python",
        venv_python,
        "--only-binary",
        ":all:",
        "--torch-backend",
        "cpu",
        "--strict",
        "-r",
        requirements_arg(requirements)?,
    ])
}

fn requirements_arg(requirements: &Path) -> Result<&str, CutError> {
    requirements.to_str().ok_or_else(|| {
        CutError::new(
            error_codes::IO,
            "Could not read the captions installation path",
            format!("the path {} is not valid text", requirements.display()),
        )
        .with_outside_cause()
        .with_suggested_action(
            "Reinstall Cut in a folder with a valid text path, then retry installation.",
        )
    })
}

/// Dependency checks are explicit evidence. Base failures stop setup; optional
/// failures produce a best-effort note and never become a false readiness claim.
fn verify_perception_dependencies(
    uv: &Path,
    venv_python: &str,
    label: &str,
    progress: &ProgressFn,
    band_lo: f32,
    band_hi: f32,
) -> Result<(), CutError> {
    run_streaming(
        uv,
        &["pip", "check", "--python", venv_python],
        &format!("uv pip check {label}"),
        progress,
        band_lo,
        band_hi,
    )
}

/// Ok when the base modules import; Err carries the interpreter's last error
/// line (for example "ImportError: DLL load failed ...") for the refusal.
fn onnx_asr_import_ready(python: &Path) -> Result<(), String> {
    match run_capture(python, &["-c", BASE_STT_IMPORT_PROBE]) {
        Ok(output) if has_final_stdout_sentinel(&output, ONNX_ASR_IMPORT_SENTINEL) => Ok(()),
        Ok(output) => Err(last_line(&output)),
        Err(error) => Err(last_line(&error.cause)),
    }
}

fn last_line(text: &str) -> String {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("the import check printed nothing")
        .to_string()
}

fn has_final_stdout_sentinel(output: &str, sentinel: &str) -> bool {
    output
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        == Some(sentinel)
}

/// The required base import follows the base dependency check, before optional
/// tools can change the shared venv graph.
fn verify_base_onnx_asr_import(python: &Path) -> Result<(), CutError> {
    verify_onnx_asr_import(python, "base", "the base transcription environment")
}

/// The required base import is repeated after the best-effort full install because
/// both policies share a venv. A changed graph must never produce a success result
/// that relies on a stale pre-extras probe.
fn verify_final_onnx_asr_import(python: &Path) -> Result<(), CutError> {
    verify_onnx_asr_import(python, "final", "the perception environment")
}

fn verify_onnx_asr_import(python: &Path, stage: &str, repair_target: &str) -> Result<(), CutError> {
    onnx_asr_import_ready(python)
        .map_err(|reason| transcription_import_failure(python, stage, repair_target, &reason))
}

pub(crate) fn transcription_import_failure(
    python: &Path,
    stage: &str,
    repair_target: &str,
    reason: &str,
) -> CutError {
    CutError::new(
        error_codes::SIDECAR,
        format!("the {stage} perception environment cannot import the transcription engine"),
        format!("{}: {reason}", python.display()),
    )
    .with_outside_cause()
    .with_suggested_action(format!(
        "Choose Install captions again to rebuild {repair_target}"
    ))
}

/// Full extras are admitted only when their actual modules load together. This
/// deliberately precedes native product qualification; a successful import does
/// not claim that a model, media fixture, or native UI flow has run on this host.
fn verify_full_perception_imports(python: &Path) -> Result<(), CutError> {
    let output = run_capture(python, &["-c", FULL_PERCEPTION_IMPORT_PROBE])?;
    if has_final_stdout_sentinel(&output, FULL_PERCEPTION_IMPORT_SENTINEL) {
        return Ok(());
    }
    Err(CutError::new(
        error_codes::SIDECAR,
        "the installed perception tools did not pass their module-import check",
        format!("{} returned {output:?}", python.display()),
    ).with_outside_cause()
    .with_suggested_action(
        "Transcription remains available. Choose Install captions again to retry the optional tools",
    ))
}

/// Return the package manager's actual resolved versions after dependency
/// validation. This is receipt data, not a generated lock or future install input.
fn installed_package_versions(uv: &Path, venv_python: &str) -> Result<Vec<String>, CutError> {
    let output = run_capture(uv, &["pip", "freeze", "--python", venv_python, "--strict"])?;
    Ok(parse_package_versions(&output))
}

fn parse_package_versions(freeze: &str) -> Vec<String> {
    freeze
        .lines()
        .map(str::trim)
        .filter(|line| {
            line.split_once("==")
                .is_some_and(|(name, version)| !name.is_empty() && !version.is_empty())
        })
        .map(ToOwned::to_owned)
        .collect()
}

/// Run a command, streaming its stderr lines to `progress` (frac pinned at
/// `band_lo`, message = the live line) so the user sees real activity during a
/// multi-minute pip install. Returns an actionable error with the stderr tail on
/// a non-zero exit. `band_hi` is reported on success.
fn run_streaming(
    prog: &Path,
    args: &[&str],
    label: &str,
    progress: &ProgressFn,
    band_lo: f32,
    band_hi: f32,
) -> Result<(), CutError> {
    let mut command = Command::new(prog);
    windows_runtime::apply_uv_environment(&mut command, prog);
    command.args(args);
    let output = run_setup_command(&mut command, label).map_err(|e| {
        if setup_cancelled() {
            return cancelled_error();
        }
        CutError::new(
            error_codes::JOB_FAILED,
            format!("could not run {label}"),
            format!("{}: {e}", prog.display()),
        )
        .with_outside_cause()
        .with_suggested_action("retry; if it persists, check disk space and network")
    })?;

    // The common owner has already drained capped stderr and reaped the whole
    // tree. Replay its retained status lines through the established progress
    // surface so setup errors remain actionable without an unbounded child.
    let mut tail: Vec<String> = Vec::new();
    for line in String::from_utf8_lossy(&output.stderr).lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            progress(band_lo, &format!("{label}: {trimmed}"));
            tail.push(trimmed.to_string());
            if tail.len() > 60 {
                tail.remove(0);
            }
        }
    }
    if !output.status.success() {
        let tail_txt = tail
            .iter()
            .rev()
            .take(12)
            .rev()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        let (message, action) = classify_install_failure(&tail_txt, output.status.code());
        // Keep the raw stderr tail as the technical `cause` (audit/log), but lead
        // with a message + next step a non-developer can actually act on.
        return Err(CutError::new(error_codes::JOB_FAILED, message, tail_txt)
            .with_outside_cause()
            .with_suggested_action(action));
    }
    progress(band_hi, label);
    Ok(())
}

/// Translate a uv/pip failure tail into a message + next-step that a NON-DEVELOPER
/// can act on. Raw package-manager build failures are not meaningful to a normal
/// user, so classify the common cases (no wheel for this platform, a doomed source
/// build, a network drop, low disk) and return plain-language guidance. Pure (no
/// I/O) so it is unit-testable. Returns (`message`, `suggested_action`).
fn classify_install_failure(tail: &str, exit_code: Option<i32>) -> (String, &'static str) {
    let lower = tail.to_lowercase();
    // 1. No prebuilt package for this exact machine (uv with --only-binary fails
    //    FAST here instead of trying a source build — the intended safe outcome).
    if lower.contains("no usable wheel")
        || lower.contains("no solution found")
        || lower.contains("no matching distribution")
        || lower.contains("only-binary")
        || lower.contains("are required for")
    {
        return (
            "A required component isn't available as a ready-to-install package for \
             your computer yet."
                .to_string(),
            "No action needed — ShellX Cut keeps its built-in transcription engine. \
             If transcription still shows as unavailable, choose \"Install captions\" \
             again.",
        );
    }
    // 2. A source build was attempted and failed (developer toolchain missing). With
    //    --only-binary this should no longer happen for our deps, but a stray sdist
    //    dependency could still trip it — give a real next step, not pip's jargon.
    if lower.contains("failed to build")
        || lower.contains("build failures")
        || lower.contains("metadata-generation-failed")
        || lower.contains("microsoft visual")
        || lower.contains("could not build wheels")
        || lower.contains("error: command")
    {
        return (
            "A component couldn't be prepared on this computer.".to_string(),
            "This is usually temporary. Check your internet connection and choose \
             \"Install captions\" again — you do NOT need to install any developer \
             tools.",
        );
    }
    // 3. Network interruption (the most common real-world cause of a half download).
    if lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("connection")
        || lower.contains("temporary failure in name resolution")
        || lower.contains("failed to resolve")
        || lower.contains("network")
        || lower.contains("ssl")
        || lower.contains("certificate")
    {
        return (
            "The download didn't finish.".to_string(),
            "This looks like a network interruption. Reconnect to the internet and \
             choose \"Install captions\" again.",
        );
    }
    // 4. Cut's own folder could not be written: another program holds a file
    //    (antivirus, a second setup), access is denied, or something already
    //    stands where a folder must be created. Name that, not the network.
    if lower.contains("failed to create directory")
        || lower.contains("access is denied")
        || lower.contains("permission denied")
        || lower.contains("being used by another process")
        || lower.contains("os error 5)")
        || lower.contains("os error 32)")
        || lower.contains("os error 183)")
    {
        return (
            "Captions could not write their files into ShellX Cut's folder.".to_string(),
            "Make sure no other program (for example an antivirus scan) is using ShellX Cut's \
             folder, then choose \"Install captions\" again. If it keeps failing, reinstall \
             ShellX Cut.",
        );
    }
    // 5. Out of disk space.
    if lower.contains("no space left") || lower.contains("not enough space") {
        return (
            "There isn't enough free disk space to finish setting up perception.".to_string(),
            "Free up a few gigabytes of disk space and choose \"Install captions\" \
             again.",
        );
    }
    // 6. Anything else — still avoid raw jargon; nothing partial is trusted.
    (
        format!(
            "Setting up perception didn't finish (the installer stopped with code {}).",
            exit_code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "unknown".into())
        ),
        "Setup did not complete. Choose \"Install captions\" again; if it keeps failing, \
         check your internet connection and that you have a few gigabytes of free disk space.",
    )
}

/// Run a command and return stdout only when the probe command succeeded. Import
/// readiness and package receipts must never accept output from a nonzero process.
fn run_capture(prog: &Path, args: &[&str]) -> Result<String, CutError> {
    let mut command = Command::new(prog);
    windows_runtime::apply_uv_environment(&mut command, prog);
    command.args(args);
    let out = run_setup_command(&mut command, "perception setup probe").map_err(|e| {
        if setup_cancelled() {
            return cancelled_error();
        }
        CutError::new(
            error_codes::JOB_FAILED,
            "command failed to run",
            e.to_string(),
        ).with_outside_cause().with_suggested_action("check that the selected setup tool still exists, then run system.setup_perception or system.setup_matte again")
    })?;
    if !out.status.success() {
        return Err(CutError::new(
            error_codes::JOB_FAILED,
            "Captions setup check failed",
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        )
        .with_outside_cause()
        .with_suggested_action("Check the setup details and run the installation again."));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn io_err(op: &'static str) -> impl Fn(std::io::Error) -> CutError {
    move |e| {
        CutError::new(error_codes::IO, format!("{op} failed"), e.to_string()).with_outside_cause().with_suggested_action("Check disk space and write access to the account app-data folder, then retry installation.")
    }
}

#[cfg(test)]
mod tests {
    /// Setup failures put the operating system's and the installer's words in
    /// their cause; the failed-job boundary replaces that cause.
    #[cfg(unix)]
    #[test]
    fn setup_failures_with_outside_words_are_marked_as_outside_cause() {
        use cut_core::ErrorMarker;
        let io = super::io_err("write the setup file")(std::io::Error::from_raw_os_error(13));
        assert_eq!(io.marker, Some(ErrorMarker::OutsideCause));
        assert_eq!(io.message, "write the setup file failed");
        let failed = super::run_capture(
            std::path::Path::new("/bin/sh"),
            &["-c", "echo FX204_SETUP_STDERR >&2; exit 3"],
        )
        .unwrap_err();
        assert!(failed.cause.contains("FX204_SETUP_STDERR"), "{failed:?}");
        assert_eq!(failed.marker, Some(ErrorMarker::OutsideCause));
        assert_eq!(failed.message, "Captions setup check failed");
    }

    #[cfg(unix)]
    #[test]
    fn whisper_voice_detector_hash_verification_only_removes_bad_venv_assets() {
        use std::{fs, process::Command};
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("whisperx");
        let vads = base.join("vads");
        let assets = base.join("assets");
        fs::create_dir_all(&vads).unwrap();
        fs::create_dir_all(&assets).unwrap();
        fs::write(base.join("__init__.py"), b"").unwrap();
        fs::write(vads.join("__init__.py"), b"").unwrap();
        fs::write(vads.join("pyannote.py"), b"").unwrap();
        let model = assets.join("pytorch_model.bin");
        let sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let run = |code: &str| {
            Command::new("python3")
                .arg("-c")
                .arg(code)
                .env("PYTHONPATH", tmp.path())
                .status()
                .unwrap()
                .success()
        };
        fs::write(&model, b"abc").unwrap();
        assert!(run(&super::whisperx_vad_probe(3, Some(sha))));
        assert!(model.is_file());
        fs::write(&model, b"abd").unwrap();
        assert!(run(&super::whisperx_vad_probe(3, None)));
        assert!(!run(&super::whisperx_vad_probe(3, Some(sha))));
        assert!(
            model.is_file(),
            "never delete a file outside the Python prefix"
        );
        let local_probe = format!(
            "import sys; sys.prefix = {:?}\n{}",
            tmp.path().to_str().unwrap(),
            super::whisperx_vad_probe(3, Some(sha))
        );
        assert!(!run(&local_probe));
        assert!(!model.exists(), "discard a newly installed bad venv asset");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn source_archive_pin_and_caps() {
        use sha2::{Digest, Sha256};
        let dir = tempfile::tempdir().unwrap();
        let mut outcomes = Vec::new();
        for (body, valid_pin, compressed_cap, source_cap, archive_root) in [
            ("changed", false, "1048576", "1048576", MATANYONE_SRC_ROOT),
            ("pinned", true, "1", "1048576", MATANYONE_SRC_ROOT),
            ("pinned", true, "1048576", "1", MATANYONE_SRC_ROOT),
            ("pinned", true, "1048576", "1048576", "unexpected-root"),
            ("pinned", true, "1048576", "1048576", MATANYONE_SRC_ROOT),
        ] {
            let archive = dir.path().join(format!("source-{}.tar.gz", outcomes.len()));
            let dest = dir.path().join(format!("src-{}", outcomes.len()));
            let built = Command::new("python3").arg("-c")
                .arg("import io,sys,tarfile; p,root,body=sys.argv[1:]; data=body.encode(); t=tarfile.open(p,'w:gz'); m=tarfile.TarInfo(root+'/hello.txt'); m.size=len(data); t.addfile(m,io.BytesIO(data)); t.close()")
                .arg(&archive).arg(archive_root).arg(body).output().unwrap();
            assert!(built.status.success(), "{built:?}");
            let mut tree = Sha256::new();
            tree.update(b"hello.txt\0");
            tree.update(Sha256::digest(body.as_bytes()));
            let digest = if valid_pin {
                format!("{:x}", tree.finalize())
            } else {
                "0".repeat(64)
            };
            let result = Command::new("python3")
                .arg("-c")
                .arg(FETCH_SRC_PY)
                .arg(format!("file://{}", archive.display()))
                .arg(&dest)
                .arg(digest)
                .arg(compressed_cap)
                .arg(source_cap)
                .arg(MATANYONE_SRC_ROOT)
                .output()
                .unwrap();
            outcomes.push((result.status.success(), dest.exists()));
            if result.status.success() {
                assert_eq!(
                    std::fs::read(dest.join("hello.txt")).unwrap(),
                    body.as_bytes()
                );
            } else {
                assert!(String::from_utf8_lossy(&result.stderr).contains("source rejected"));
            }
        }
        assert_eq!(
            outcomes,
            [
                (false, false),
                (false, false),
                (false, false),
                (false, false),
                (true, true)
            ]
        );
    }

    #[test]
    fn model_warm_selection_preserves_ordinary_runtime_choice() {
        use super::onnx_warm_model_id;
        assert_eq!(onnx_warm_model_id(None), Some("nemo-parakeet-tdt-0.6b-v3"));
        for model in [
            "nemo-parakeet-tdt-0.6b-v2",
            "nemo-canary-1b-v2",
            "owner/custom-onnx",
        ] {
            assert_eq!(onnx_warm_model_id(Some(model)), Some(model));
        }
        for alias in ["canary", "Canary-1b-v2", "canary@cpu"] {
            assert_eq!(onnx_warm_model_id(Some(alias)), Some("nemo-canary-1b-v2"));
        }
        for whisper in ["whisperx-large-v3", "Whisper-large-v3@cpu"] {
            assert_eq!(onnx_warm_model_id(Some(whisper)), None);
        }
    }

    use super::*;

    /// The dev-jargon line the fresh-Windows user actually saw must NEVER reach the
    /// user verbatim; it has to map to a plain-language message + a real next step.
    #[test]
    fn reported_build_failure_line_is_humanized() {
        let raw = "uv pip install: hint: Build failures usually indicate a problem \
                   with the package or the build environment";
        let (msg, action) = classify_install_failure(raw, Some(1));
        assert!(
            !msg.to_lowercase().contains("build environment"),
            "must not echo pip's jargon as the headline: {msg}"
        );
        assert!(
            msg.to_lowercase().contains("component"),
            "headline should be plain-language: {msg}"
        );
        assert!(
            action.to_lowercase().contains("install captions"),
            "must tell the user the concrete next step: {action}"
        );
        assert!(
            !action.to_lowercase().contains("developer tool")
                || action.to_lowercase().contains("do not"),
            "must reassure no dev tools are needed: {action}"
        );
    }

    /// `--only-binary` fails FAST with "no usable wheels" when a platform wheel is
    /// missing — that must read as a graceful fallback, not an error to act on.
    #[test]
    fn no_wheel_maps_to_graceful_fallback() {
        for raw in [
            "Because numba==0.53.1 has no usable wheels and you require numba==0.53.1",
            "error: No solution found when resolving dependencies",
            "Wheels are required for `llvmlite` because building from source is disabled",
        ] {
            let (msg, action) = classify_install_failure(raw, Some(1));
            assert!(
                msg.to_lowercase().contains("ready-to-install")
                    || msg.to_lowercase().contains("isn't available"),
                "no-wheel should read as 'not available yet': {msg}"
            );
            assert!(
                action.to_lowercase().contains("no action")
                    || action.to_lowercase().contains("built-in"),
                "no-wheel should reassure the base engine still works: {action}"
            );
        }
    }

    #[test]
    fn perception_install_policy_uses_ready_wheels_and_cpu_torch() {
        let base = base_perception_install_args("/venv/python", Path::new("requirements.txt"))
            .expect("base args");
        assert_eq!(
            base,
            vec![
                "pip",
                "install",
                "--python",
                "/venv/python",
                "--only-binary",
                ":all:",
                "--strict",
                "-r",
                "requirements.txt",
            ]
        );
        let full = full_perception_install_args("/venv/python", Path::new("requirements-full.txt"))
            .expect("full args");
        assert!(full
            .windows(2)
            .any(|pair| pair == ["--only-binary", ":all:"]));
        assert!(full
            .windows(2)
            .any(|pair| pair == ["--torch-backend", "cpu"]));
        assert!(full.contains(&"--strict"));
        assert!(!full.contains(&"--index-strategy"));
    }

    #[test]
    fn full_perception_readiness_requires_real_cross_package_imports() {
        assert!(FULL_PERCEPTION_IMPORT_PROBE.contains("import torch, torchaudio, torchvision"));
        assert!(FULL_PERCEPTION_IMPORT_PROBE.contains("import whisperx"));
        assert!(FULL_PERCEPTION_IMPORT_PROBE.contains("from rapidocr_onnxruntime import RapidOCR"));
        assert!(FULL_PERCEPTION_IMPORT_PROBE.contains("cv2"));
        assert!(FULL_PERCEPTION_IMPORT_PROBE
            .contains("from scenedetect.detectors import ContentDetector"));
        assert!(FULL_PERCEPTION_IMPORT_PROBE.contains(FULL_PERCEPTION_IMPORT_SENTINEL));
        assert!(has_final_stdout_sentinel(
            "normal import output\nshellx-cut-full-perception-import-ok\n",
            FULL_PERCEPTION_IMPORT_SENTINEL,
        ));
        assert!(!has_final_stdout_sentinel(
            "shellx-cut-full-perception-import-ok\nmore output\n",
            FULL_PERCEPTION_IMPORT_SENTINEL,
        ));
    }

    #[test]
    fn base_transcription_probe_covers_direct_runtime_modules() {
        assert!(BASE_STT_IMPORT_PROBE.contains("import onnx_asr, onnxruntime, numpy, soundfile"));
        assert!(BASE_STT_IMPORT_PROBE.contains(ONNX_ASR_IMPORT_SENTINEL));
    }

    #[test]
    fn transcription_import_failure_identifies_the_install_phase() {
        let reason = "ImportError: DLL load failed while importing onnxruntime_pybind11_state";
        let base = transcription_import_failure(
            Path::new("/venv/python"),
            "base",
            "the base transcription environment",
            reason,
        );
        assert_eq!(
            base.message,
            "the base perception environment cannot import the transcription engine"
        );
        assert_eq!(base.marker, Some(cut_core::ErrorMarker::OutsideCause));
        assert_eq!(base.cause, format!("/venv/python: {reason}"));
        assert_eq!(
            base.suggested_action.as_deref(),
            Some("Choose Install captions again to rebuild the base transcription environment")
        );

        let final_environment = transcription_import_failure(
            Path::new("/venv/python"),
            "final",
            "the perception environment",
            "ModuleNotFoundError: No module named 'onnx_asr'",
        );
        assert_eq!(
            final_environment.message,
            "the final perception environment cannot import the transcription engine"
        );
    }

    #[test]
    fn import_probe_failure_keeps_the_interpreter_error_line() {
        assert_eq!(
            last_line(
                "Traceback (most recent call last):\n  File x\nImportError: DLL load failed\n\n"
            ),
            "ImportError: DLL load failed"
        );
        assert_eq!(last_line(""), "the import check printed nothing");
    }

    #[test]
    fn resolved_package_receipt_keeps_only_name_version_rows() {
        assert_eq!(
            parse_package_versions(
                "# comment\nonnx-asr==0.11.0\ntorch @ https://example.invalid/wheel\nnumpy==2.4.6\n",
            ),
            vec!["onnx-asr==0.11.0", "numpy==2.4.6"]
        );
    }

    #[test]
    fn managed_python_request_keeps_the_reviewed_cp312_compatibility_line() {
        assert_eq!(PYTHON_REQUEST, "3.12");
    }

    #[test]
    fn managed_python_identity_requires_a_concrete_cp312_executable() {
        let root = tempfile::tempdir().unwrap();
        let managed = root.path().join("managed");
        let python = managed.join("cpython-3.12.14").join("python");
        assert_eq!(
            managed_python_identity(python.clone(), "Python 3.12.14\n"),
            Ok(ManagedPython {
                path: python.clone(),
                version: "3.12.14".to_string(),
            })
        );
        for invalid in [
            "Python 3.13.0\n",
            "Python 3.11.9\n",
            "Python 3.12\n",
            "not Python\n",
        ] {
            assert!(
                managed_python_identity(managed.join("python"), invalid).is_err(),
                "wrong or absent Python patch must be rejected: {invalid:?}"
            );
        }
        assert!(managed_python_identity(PathBuf::from("python"), "Python 3.12.14\n").is_err());
        assert_eq!(managed_python_path(" \r\n\t"), None);
    }

    #[test]
    fn premium_torch_source_is_platform_specific() {
        let macos = premium_torch_install_args("/venv/bin/python", true);
        assert_eq!(TORCH_CU132_INDEX, "https://download.pytorch.org/whl/cu132");
        assert!(macos.contains(&"torch==2.15.0"));
        assert!(macos.contains(&"torchvision==0.29.2"));
        assert_eq!(PREMIUM_CUDA_ARCHS, "sm_75 sm_80 sm_86 sm_90 sm_100 sm_120");
        assert!(MATANYONE_DEPS.contains(&"setuptools>=84.1.0"));
        assert!(
            !macos.contains(&TORCH_CU132_INDEX),
            "macOS must not select NVIDIA's cu132 wheel index"
        );

        for target in ["windows", "linux"] {
            let args = premium_torch_install_args("C:/venv/python", false);
            assert!(
                args.windows(2)
                    .any(|pair| pair == ["--index-url", TORCH_CU132_INDEX]),
                "{target} must retain the reviewed CUDA wheel source"
            );
        }
    }

    #[test]
    fn premium_install_sequence_upgrades_filelock_only_off_macos() {
        let macos_steps = premium_torch_install_steps("/venv/bin/python", true);
        assert_eq!(macos_steps.len(), 1);
        assert_eq!(
            macos_steps[0],
            premium_torch_install_args("/venv/bin/python", true)
        );
        assert!(!macos_steps[0].contains(&PREMIUM_FILELOCK_PIN));

        for target in ["windows", "linux"] {
            let steps = premium_torch_install_steps("/venv/bin/python", false);
            assert_eq!(steps.len(), 2, "{target} must run filelock after torch");
            assert_eq!(
                steps[0],
                premium_torch_install_args("/venv/bin/python", false),
                "{target} torch step must come first"
            );
            assert_eq!(
                steps[1],
                vec![
                    "pip",
                    "install",
                    "--python",
                    "/venv/bin/python",
                    "filelock==4.3.3",
                ],
                "{target} must install pinned filelock==4.3.3 after torch"
            );
            assert!(
                !steps[1].contains(&"--index-url") && !steps[1].contains(&TORCH_CU132_INDEX),
                "{target} filelock step must use the default PyPI index"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn setup_matanyone_upgrades_filelock_from_default_index_after_torch_on_non_macos() {
        use std::os::unix::fs::PermissionsExt;

        const CHILD: &str = "CUT_SETUP_MATANYONE_FILELOCK_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let out = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "perception_setup::tests::setup_matanyone_upgrades_filelock_from_default_index_after_torch_on_non_macos",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "child test failed:\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }

        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let bin = root.path().join("bin");
        let pip_log = root.path().join("pip.log");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&bin).unwrap();

        let python = bin.join("fake-python");
        std::fs::write(
            &python,
            "#!/bin/sh\n\
             if [ \"$1\" = \"--version\" ]; then\n\
               echo 'Python 3.12.7'\n\
               exit 0\n\
             fi\n\
             if [ \"$1\" = \"-c\" ] && [ \"$#\" -ge 4 ]; then\n\
               mkdir -p \"$4\"\n\
             fi\n\
             exit 0\n",
        )
        .unwrap();

        let uv = bin.join("uv");
        std::fs::write(
            &uv,
            format!(
                "#!/bin/sh\n\
                 case \"$1\" in\n\
                   --version) echo 'uv 0.0.0-fake' ;;\n\
                   python) echo '{python}' ;;\n\
                   venv) mkdir -p \"$2/bin\"; cp '{python}' \"$2/bin/python\" ;;\n\
                   pip)\n\
                     printf '%s\\n' \"$*\" >> '{pip_log}'\n\
                     case \" $* \" in\n\
                       *\" -e \"*) exit 1 ;;\n\
                     esac\n\
                     ;;\n\
                 esac\n",
                python = python.display(),
                pip_log = pip_log.display(),
            ),
        )
        .unwrap();

        for file in [&python, &uv] {
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        std::env::set_var("HOME", &home);
        std::env::set_var("XDG_DATA_HOME", &home);
        std::env::set_var(ENV_UV, &uv);

        let progress = |_: f32, _: &str| {};
        let cancellation = JobCancellation::test_active();
        let _ = setup_matanyone(&progress, &cancellation);

        let logged = std::fs::read_to_string(&pip_log).unwrap();
        let lines: Vec<&str> = logged.lines().collect();
        assert!(
            lines.len() >= 2,
            "expected at least torch + deps pip steps, got:\n{logged}"
        );
        assert!(
            lines[0].contains("torch==2.15.0") && lines[0].contains("torchvision==0.29.2"),
            "first pip step must install torch/torchvision: {:?}",
            lines[0]
        );
        if cfg!(target_os = "macos") {
            assert!(
                !lines[0].contains("--index-url"),
                "macOS torch step must use default PyPI index: {:?}",
                lines[0]
            );
            assert!(
                !lines[1].contains("filelock=="),
                "macOS must not add an extra filelock step: {:?}",
                lines[1]
            );
        } else {
            assert!(
                lines[0].contains(&format!("--index-url {TORCH_CU132_INDEX}")),
                "non-macOS torch step must use cu132 index: {:?}",
                lines[0]
            );
            assert!(
                lines[1].contains("filelock==4.3.3"),
                "non-macOS must install pinned filelock==4.3.3 right after torch: {:?}",
                lines[1]
            );
            assert!(
                !lines[1].contains("--index-url"),
                "filelock upgrade must use default PyPI index (no --index-url): {:?}",
                lines[1]
            );
        }
    }

    #[test]
    fn premium_install_refuses_only_the_dropped_reported_generation() {
        let error = require_premium_gpu_generation(Some((7, 0))).unwrap_err();
        assert!(error.message.contains("This graphics card is too old"));
        assert!(!error.cause.is_empty());
        assert!(error.suggested_action.is_some());
        // Unknown, CPU-only, all retained generations and generations not
        // previously shipped are not silently classified as Volta.
        for cap in [
            None,
            Some((7, 5)),
            Some((8, 0)),
            Some((8, 6)),
            Some((9, 0)),
            Some((10, 0)),
            Some((12, 0)),
            Some((6, 0)),
            Some((13, 0)),
        ] {
            assert!(require_premium_gpu_generation(cap).is_ok(), "{cap:?}");
        }
    }

    #[test]
    fn premium_probe_requires_import_ready_output() {
        assert!(parse_matanyone_probe("ok True\n").unwrap());
        assert!(!parse_matanyone_probe("ok False\n").unwrap());
        for invalid in ["", "ok", "not ok", "ok maybe"] {
            assert!(
                parse_matanyone_probe(invalid).is_err(),
                "malformed or failed probe must fail setup: {invalid:?}"
            );
        }
    }

    /// Network drops are the most common real cause of a half-finished download.
    #[test]
    fn network_failures_tell_user_to_reconnect() {
        for raw in [
            "error: failed to resolve host download.pytorch.org",
            "Connection timed out after 30000 ms",
            "SSL: CERTIFICATE_VERIFY_FAILED",
        ] {
            let (_msg, action) = classify_install_failure(raw, Some(1));
            assert!(
                action.to_lowercase().contains("internet")
                    || action.to_lowercase().contains("reconnect"),
                "network failure should point at connectivity: {action}"
            );
        }
    }

    /// Out-of-disk gets its own actionable message.
    #[test]
    fn disk_full_maps_to_free_space() {
        let (msg, action) =
            classify_install_failure("OSError: [Errno 28] No space left on device", Some(1));
        assert!(msg.to_lowercase().contains("disk space"), "{msg}");
        assert!(action.to_lowercase().contains("free up"), "{action}");
    }

    /// Unknown failures still avoid raw jargon and keep a safe next step.
    #[test]
    fn a_folder_that_cannot_be_written_is_named_not_the_network() {
        let raw = "error: failed to create directory `C:\\Users\\p\\AppData\\Local\\ShellX Cut\\perception\\python`: Cannot create a file when that file already exists. (os error 183)";
        let (msg, action) = classify_install_failure(raw, Some(2));
        assert!(msg.contains("could not write their files"), "{msg}");
        assert!(action.contains("Install captions"), "{action}");
        assert!(!action.to_lowercase().contains("internet"), "{action}");
        let (msg, _) = classify_install_failure(
            "error: failed to remove file: Access is denied. (os error 5)",
            Some(2),
        );
        assert!(msg.contains("could not write their files"), "{msg}");
    }

    #[test]
    fn unknown_failure_is_still_actionable_without_jargon() {
        let (msg, action) = classify_install_failure("some totally novel error text", Some(7));
        assert!(
            msg.contains("code 7"),
            "should surface the exit code: {msg}"
        );
        assert!(
            action.to_lowercase().contains("install captions"),
            "should still give a retry path: {action}"
        );
    }
}
