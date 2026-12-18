// ─────────────────────────────────────────────────────────────────────────────
// tools.rs — desktop-side external-tool detection + first-run bootstrap surface
// for installed-app tool discovery.
//
// ROLE
//   The desktop shell is the FIRST thing that runs on a cold Windows notebook.
//   Before/while it spawns cutd, it must (a) tell the engine WHERE the bundled
//   or app-data ffmpeg / python sidecar live (via env vars the engine's
//   toolpath resolver reads), and (b) give the user an HONEST, actionable
//   bootstrap state when a heavy tool is missing — never a silent failure.
//
//   This module is intentionally SELF-CONTAINED (std only, no cut-media dep):
//   pulling the engine workspace into the Tauri shell crate would blow up the
//   shell build time and couple two deliberately-separate cargo trees. It is a
//   small, well-commented mirror of the resolution RUNGS in
//   app/media/src/toolpath.rs + app/perception/src/sidecar.rs — the contract
//   (env var names, dir layout) is the shared truth; keep them in sync.
//
//   See docs/public/BUILDING.md for the licensing and packaging design
//   this implements (ffmpeg: download-on-first-run, user-consented; python:
//   resolution fixed now + guided env fetch later).
// ─────────────────────────────────────────────────────────────────────────────

mod pinned_executable_bundle;
#[cfg(unix)]
#[path = "../../../server/src/private_state_home.rs"]
mod private_state_home;

use cut_native_runtime_context::{
    context_schema_from_env, RuntimeContext, RuntimeContextSet, CONTEXT_CONTRACT, CONTEXT_ENV,
    PINNED_EXECUTABLE_BUNDLE_CONTEXT_CONTRACT, SET_CONTEXT_CONTRACT,
};
use pinned_executable_bundle::{
    resolve as pinned_executable_bundle_resolution, PinnedExecutableBundleResolution,
};
use std::path::{Path, PathBuf};

/// Env var the engine's ffmpeg/ffprobe resolver reads (cut-media toolpath).
pub const ENV_FFMPEG_DIR: &str = "SHELLX_CUT_FFMPEG_DIR";

/// Env var: explicit full path to the ffmpeg executable — the engine's
/// highest-precedence rung (cut-media toolpath ENV_FFMPEG). The shell only
/// VALIDATES it for honest reporting; the spawned engine reads it itself.
pub const ENV_FFMPEG_EXE: &str = "SHELLX_CUT_FFMPEG";
/// Env var: explicit full path to the ffprobe executable. A pinned
/// bundle always supplies this independently of ffmpeg.
pub const ENV_FFPROBE_EXE: &str = "SHELLX_CUT_FFPROBE";
/// Env var the perception sidecar reads to locate instruments.py + the venv.
pub const ENV_SIDECAR_DIR: &str = "SHELLX_CUT_SIDECAR_DIR";

// The focused resolver tests update the shared runtime locator. Keep every
// module's environment mutation serial so parallel tests cannot cross-read it.
#[cfg(test)]
static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(super) fn lock_test_env() -> std::sync::MutexGuard<'static, ()> {
    TEST_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The desktop's independent observation of the prepared runtime.
/// The shell retains it with its normal tool resolution so it can refuse a
/// present but malformed locator before spawning cutd.
#[derive(Debug, Clone, Default)]
pub enum NativeRuntimeResolution {
    #[default]
    Absent,
    Accepted {
        locator: PathBuf,
        interpreter: PathBuf,
    },
    Rejected {
        reason: String,
    },
}

impl NativeRuntimeResolution {
    pub fn locator(&self) -> Option<&Path> {
        match self {
            Self::Accepted { locator, .. } => Some(locator),
            Self::Absent | Self::Rejected { .. } => None,
        }
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Rejected { reason } => Some(reason),
            Self::Absent | Self::Accepted { .. } => None,
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Self::Absent => serde_json::json!({"status":"absent"}),
            Self::Accepted {
                locator,
                interpreter,
            } => serde_json::json!({
                "status":"accepted",
                "locator": locator.display().to_string(),
                "interpreter": interpreter.display().to_string(),
            }),
            Self::Rejected { reason } => serde_json::json!({"status":"rejected", "reason":reason}),
        }
    }
}

const PYTHON_RUNTIME_MEMBER_ID: &str = "python";

fn runtime_context_set_from_env(
    context_schema: &Result<Option<String>, String>,
) -> Option<Result<Option<RuntimeContextSet>, String>> {
    matches!(context_schema, Ok(Some(schema)) if schema == SET_CONTEXT_CONTRACT)
        .then(RuntimeContextSet::from_env)
}

fn native_runtime_resolution(
    context_schema: &Result<Option<String>, String>,
    context_set: Option<&Result<Option<RuntimeContextSet>, String>>,
) -> NativeRuntimeResolution {
    match context_schema {
        Ok(None) => return NativeRuntimeResolution::Absent,
        Ok(Some(schema)) if schema == PINNED_EXECUTABLE_BUNDLE_CONTEXT_CONTRACT => {
            return NativeRuntimeResolution::Absent
        }
        Ok(Some(schema)) if schema == SET_CONTEXT_CONTRACT => {
            return match context_set {
                Some(Ok(Some(set))) => match set.python_context(PYTHON_RUNTIME_MEMBER_ID) {
                    Ok(context) => match context
                        .verify_interpreter()
                        .and_then(|()| context.verify_imports())
                    {
                        Ok(()) => match set.locator() {
                            Some(locator) => NativeRuntimeResolution::Accepted {
                                locator: locator.to_path_buf(),
                                interpreter: context.interpreter.path.clone(),
                            },
                            None => NativeRuntimeResolution::Rejected {
                                reason: "native runtime context locator disappeared during set resolution"
                                    .into(),
                            },
                        },
                        Err(reason) => NativeRuntimeResolution::Rejected { reason },
                    },
                    Err(reason) => NativeRuntimeResolution::Rejected { reason },
                },
                Some(Ok(None)) => NativeRuntimeResolution::Absent,
                Some(Err(reason)) => NativeRuntimeResolution::Rejected {
                    reason: reason.clone(),
                },
                None => NativeRuntimeResolution::Rejected {
                    reason: "native runtime context set was not loaded".into(),
                },
            };
        }
        Ok(Some(schema)) if schema != CONTEXT_CONTRACT => {
            return NativeRuntimeResolution::Rejected {
                reason: "Native runtime context schema is not supported by ShellX Cut".into(),
            };
        }
        Err(reason) => {
            return NativeRuntimeResolution::Rejected {
                reason: reason.clone(),
            }
        }
        Ok(Some(_)) => {}
    }
    let locator = std::env::var_os(CONTEXT_ENV).map(PathBuf::from);
    match RuntimeContext::from_env() {
        Ok(None) => NativeRuntimeResolution::Absent,
        Ok(Some(context)) => match context
            .verify_interpreter()
            .and_then(|()| context.verify_imports())
        {
            Ok(()) => match locator {
                Some(locator) => NativeRuntimeResolution::Accepted {
                    locator,
                    interpreter: context.interpreter.path,
                },
                None => NativeRuntimeResolution::Rejected {
                    reason: "native runtime context locator disappeared during resolution".into(),
                },
            },
            Err(reason) => NativeRuntimeResolution::Rejected { reason },
        },
        Err(reason) => NativeRuntimeResolution::Rejected { reason },
    }
}

fn selected_sidecar_dir(
    native_runtime: &NativeRuntimeResolution,
    bundled: Option<PathBuf>,
    legacy: Option<PathBuf>,
) -> Option<PathBuf> {
    match native_runtime {
        NativeRuntimeResolution::Accepted { .. } => bundled,
        NativeRuntimeResolution::Absent | NativeRuntimeResolution::Rejected { .. } => legacy,
    }
}

/// Platform exe name for a tool stem.
fn exe_name(stem: &str) -> String {
    if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem.to_string()
    }
}

/// %LOCALAPPDATA%\ShellX Cut\tools (and platform equivalents) — where the
/// first-run bootstrap downloads ffmpeg. Mirrors cut-media::toolpath.
pub(crate) fn appdata_tools_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("ShellX Cut").join("tools"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("Library/Application Support/ShellX Cut/tools"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .map(|b| b.join("shellx-cut/tools"))
    }
}

/// %LOCALAPPDATA%\ShellX Cut\perception — where the bootstrap installs the
/// sidecar venv. Mirrors cut-perception::sidecar::appdata_sidecar_dir.
fn appdata_sidecar_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .map(|p| PathBuf::from(p).join("ShellX Cut").join("perception"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("Library/Application Support/ShellX Cut/perception"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .map(|b| b.join("shellx-cut/perception"))
    }
}

fn tools_doctor_root(
    cut_home: Option<&std::ffi::OsStr>,
    appdata_root: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(home) = cut_home.filter(|home| !home.is_empty()) {
        let root = PathBuf::from(home);
        return (root.is_absolute() && root.is_dir()).then_some(root);
    }
    appdata_root
}

/// The engine's persisted manual ffmpeg choice (the UI "Change ffmpeg"
/// control, system.set_ffmpeg), when it points at an existing file. Mirrors
/// cut-media::toolpath::override_file_with EXACTLY: an isolated
/// `SHELLX_CUT_HOME` keeps its override under `<home>/preferences/`, otherwise
/// the file lives beside the app-data tools dir. The engine reads this file
/// itself at startup — the shell only consults it so `ffmpeg_ok` reports the
/// truth about what the engine will resolve.
fn manual_override_ffmpeg_in(
    cut_home: Option<&std::ffi::OsStr>,
    appdata_tools: Option<&Path>,
) -> Option<PathBuf> {
    let file = cut_home
        .filter(|v| !v.is_empty())
        .map(|home| {
            PathBuf::from(home)
                .join("preferences")
                .join("ffmpeg-override")
        })
        .or_else(|| {
            appdata_tools.and_then(|tools| tools.parent().map(|root| root.join("ffmpeg-override")))
        })?;
    let s = std::fs::read_to_string(file).ok()?;
    let p = PathBuf::from(s.trim());
    p.is_file().then_some(p)
}

/// macOS standard install locations the engine also checks (cut-media
/// toolpath rung 3b): a GUI .app — and equally an SSH non-login shell on a QA
/// host — gets a STRIPPED PATH without Homebrew's bin dirs, so a
/// `brew install ffmpeg` would be reported missing while the engine finds it.
/// Homebrew's `ffmpeg-full` is keg-only (never linked into `bin`), so its own
/// `opt/ffmpeg-full/bin` comes first, as in the engine.
#[cfg(target_os = "macos")]
fn macos_system_tool_dirs() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/opt/homebrew/opt/ffmpeg-full/bin"),
        PathBuf::from("/usr/local/opt/ffmpeg-full/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]
}

/// Find a directory (among `dirs`, and each one's `bin/` subdir) that contains
/// the platform exe for `stem`. Returns the DIRECTORY (not the file) so callers
/// can hand it to the engine as SHELLX_CUT_FFMPEG_DIR.
fn find_tool_dir(stem: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let want = exe_name(stem);
    for d in dirs {
        for cand in [d.clone(), d.join("bin")] {
            if cand.join(&want).is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn sidecar_venv_python(base: &Path) -> PathBuf {
    if cfg!(windows) {
        base.join(".venv").join("Scripts").join("python.exe")
    } else {
        base.join(".venv").join("bin").join("python")
    }
}

fn sidecar_venv_python_usable_for_platform(python: &Path, macos: bool) -> bool {
    if !python.exists() {
        return false;
    }
    if !macos {
        return true;
    }
    !is_macos_apple_python_stub_venv(python)
}

fn is_macos_apple_python_stub_venv(python: &Path) -> bool {
    let Some(bin_dir) = python.parent() else {
        return false;
    };
    let Some(venv_dir) = bin_dir.parent() else {
        return false;
    };
    let cfg = std::fs::read_to_string(venv_dir.join("pyvenv.cfg")).unwrap_or_default();
    cfg.lines().any(|line| {
        let trimmed = line.trim();
        trimmed == "home = /usr/bin" || trimmed.starts_with("executable = /usr/bin/python")
    }) || resolves_to_usr_bin_python(python)
}

fn resolves_to_usr_bin_python(python: &Path) -> bool {
    let resolved = std::fs::canonicalize(python).unwrap_or_else(|_| python.to_path_buf());
    resolved == Path::new("/usr/bin/python")
        || resolved == Path::new("/usr/bin/python3")
        || resolved.parent() == Some(Path::new("/usr/bin"))
            && resolved
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("python3."))
}

/// True when `stem` is runnable from an absolute PATH entry —
/// `<stem> -version` exits successfully. Best-effort; never panics.
fn runnable_on_path(stem: &str, version_flag: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    let Some(program) = std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(exe_name(stem)))
        .find(|program| program.is_file())
    else {
        return false;
    };
    crate::spawn_gate::status(
        std::process::Command::new(program)
            .arg(version_flag)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()),
    )
    .map(|s| s.success())
    .unwrap_or(false)
}

/// The per-OS "ffmpeg is missing, here's the one-command fix" message.
/// Split out from `bootstrap_hint` so each platform gets an HONEST, actionable
/// instruction: a Mac user must never be told to download a
/// `win64` zip into `%LOCALAPPDATA%`. The target dir each branch names matches
/// `appdata_tools_dir()` for that OS exactly.
fn ffmpeg_missing_hint() -> String {
    // Each branch ends by saying what was searched. An unexplained
    // ffmpeg_ok=false on a box that has ffmpeg sends
    // the reader hunting; naming the searched rungs makes the report
    // falsifiable at a glance). The lists mirror detect_with_resources.
    if cfg!(target_os = "macos") {
        "ffmpeg is not installed. Core editing + render needs it.\n\
         Settings > Video processing shows the ways:\n\
         - Apple silicon: choose Download (FFmpeg 9.1 from its publisher,\n\
         \x20  GPL; cannot stabilize video)\n\
         - Install Homebrew (https://brew.sh; needs your Mac password), then\n\
         \x20  run in Terminal:  brew install ffmpeg-full\n\
         - Or put ffmpeg + ffprobe from one build in:\n\
         \x20   ~/Library/Application Support/ShellX Cut/tools/ffmpeg/bin\n\
         Then click Check again (no restart needed).\n\
         (Searched: SHELLX_CUT_FFMPEG / SHELLX_CUT_FFMPEG_DIR, the in-app\n\
         \x20ffmpeg choice, beside the app, the app-data tools dir above,\n\
         \x20/opt/homebrew/opt/ffmpeg-full/bin, /opt/homebrew/bin,\n\
         \x20/usr/local/bin, and PATH.)"
            .to_string()
    } else if cfg!(windows) {
        "ffmpeg is not installed. Core editing + render needs it.\n\
         Settings > Video processing: choose Download (FFmpeg 9.1 from its\n\
         publisher FFmpeg-Builds, GPL; no admin; 64-bit x86 Windows). Or by hand:\n\
         1. Download a win64-gpl zip (winarm64-gpl on ARM) from\n\
         \x20  https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases\n\
         \x20  This is a separate GPL-licensed runtime, not part of Cut.\n\
         2. Extract it to:  %LOCALAPPDATA%\\ShellX Cut\\tools\\ffmpeg\n\
         \x20  (so ffmpeg.exe is at ...\\tools\\ffmpeg\\bin\\ffmpeg.exe)\n\
         3. Click Check again in Settings > Video processing.\n\
         (Searched: SHELLX_CUT_FFMPEG / SHELLX_CUT_FFMPEG_DIR, the in-app\n\
         \x20ffmpeg choice, beside the app, the app-data tools dir above, and PATH.)"
            .to_string()
    } else {
        "ffmpeg is not installed. Core editing + render needs it.\n\
         On x86_64: Settings > Video processing: choose Download (FFmpeg 9.1\n\
         from its publisher FFmpeg-Builds, GPL). Or install your distribution's\n\
         package so ffmpeg + ffprobe are on PATH (Debian/Ubuntu: `sudo apt install\n\
         ffmpeg`; Fedora: `sudo dnf install ffmpeg-free`), or put them in:\n\
         \x20 ~/.local/share/shellx-cut/tools/ffmpeg/bin\n\
         Then click Check again in Settings > Video processing.\n\
         (Searched: SHELLX_CUT_FFMPEG / SHELLX_CUT_FFMPEG_DIR, the in-app\n\
         \x20ffmpeg choice, beside the app, the app-data tools dir above, and PATH.)"
            .to_string()
    }
}

/// Resolution outcome for the two heavy deps, computed once at startup.
/// `ffmpeg_dir` / `sidecar_dir`, when Some, are exported to the spawned engine.
#[derive(Debug, Clone, Default)]
pub struct ToolResolution {
    /// Directory holding ffmpeg[.exe]+ffprobe[.exe] (bundled or app-data), or
    /// None when we rely on PATH.
    pub ffmpeg_dir: Option<PathBuf>,
    /// True when ffmpeg is usable through ANY rung of the engine's resolution
    /// ladder (env override, manual choice, bundled/app-data dir, macOS system
    /// dir, or PATH) — the shell mirrors cut-media::toolpath so this boolean
    /// states the truth about what the engine will actually resolve.
    pub ffmpeg_ok: bool,
    /// Which ladder rung satisfied ffmpeg detection:
    /// "runner-pinned-bundle" | "env" | "manual-override" |
    /// "bundled-or-appdata" | "system-dir" | "path" | "missing". Reported
    /// in logs and tools-doctor. The prepared bundle retains its deprecated
    /// source label through 0.6.207 for existing receipt readers.
    pub ffmpeg_source: &'static str,
    /// Directory holding the perception sidecar payload (instruments.py + venv).
    pub sidecar_dir: Option<PathBuf>,
    /// True when a python venv for the sidecar exists (bundled or app-data).
    pub sidecar_ok: bool,
    /// Typed native runtime state independently resolved by the desktop.
    pub native_runtime: NativeRuntimeResolution,
    /// Typed pinned ffmpeg+ffprobe observation. When a context is
    /// present it is a hard launch gate; ordinary discovery is not a fallback.
    pub pinned_executable_bundle: PinnedExecutableBundleResolution,
}

#[derive(Debug, Clone)]
enum RuntimeContextLookup {
    SystemEnv,
    #[cfg(test)]
    Fixed {
        native_runtime: NativeRuntimeResolution,
        pinned_executable_bundle: PinnedExecutableBundleResolution,
    },
}

/// Injectable environment and filesystem lookup for `ToolResolution`.
/// Production uses [`ToolLookup::system`]; unit tests inject a clean
/// [`ToolLookup::isolated`] so detection never depends on host FFmpeg installs,
/// Homebrew directories, user AppData, or ambient environment variables.
#[derive(Debug, Clone)]
pub(crate) struct ToolLookup {
    runtime_context: RuntimeContextLookup,
    pub(crate) ffmpeg_exe: Option<std::ffi::OsString>,
    pub(crate) ffmpeg_dir: Option<std::ffi::OsString>,
    pub(crate) cut_home: Option<std::ffi::OsString>,
    pub(crate) appdata_tools_dir: Option<PathBuf>,
    pub(crate) appdata_sidecar_dir: Option<PathBuf>,
    pub(crate) system_tool_dirs: Vec<PathBuf>,
    pub(crate) path_ffmpeg_ok: Option<bool>,
    pub(crate) macos_sidecar_rules: bool,
}

impl ToolLookup {
    /// Capture the live machine lookup from environment variables, app-data
    /// folders, platform system directories, and `PATH`.
    pub(crate) fn system() -> Self {
        #[cfg(target_os = "macos")]
        let system_tool_dirs = macos_system_tool_dirs();
        #[cfg(not(target_os = "macos"))]
        let system_tool_dirs = Vec::new();
        Self {
            runtime_context: RuntimeContextLookup::SystemEnv,
            ffmpeg_exe: std::env::var_os(ENV_FFMPEG_EXE),
            ffmpeg_dir: std::env::var_os(ENV_FFMPEG_DIR),
            cut_home: std::env::var_os("SHELLX_CUT_HOME"),
            appdata_tools_dir: appdata_tools_dir(),
            appdata_sidecar_dir: appdata_sidecar_dir(),
            system_tool_dirs,
            path_ffmpeg_ok: None,
            macos_sidecar_rules: cfg!(target_os = "macos"),
        }
    }

    #[cfg(test)]
    pub(crate) fn isolated(appdata_root: &Path) -> Self {
        Self {
            runtime_context: RuntimeContextLookup::Fixed {
                native_runtime: NativeRuntimeResolution::Absent,
                pinned_executable_bundle: PinnedExecutableBundleResolution::Absent,
            },
            ffmpeg_exe: None,
            ffmpeg_dir: None,
            cut_home: None,
            appdata_tools_dir: Some(appdata_root.join("tools")),
            appdata_sidecar_dir: Some(appdata_root.join("perception")),
            system_tool_dirs: Vec::new(),
            path_ffmpeg_ok: Some(false),
            macos_sidecar_rules: cfg!(target_os = "macos"),
        }
    }
}

impl ToolResolution {
    /// Resolve both deps against the installed layout. `exe_dir` is the
    /// directory of the running shell exe (cutd.exe sits beside it).
    #[cfg(test)]
    pub fn detect(exe_dir: &Path) -> Self {
        Self::detect_with_resources(exe_dir, exe_dir)
    }

    /// Resolve both deps against the installed layout plus Tauri's resource dir.
    /// On macOS, bundle resources live under `Contents/Resources`, while the
    /// executables live under `Contents/MacOS`; checking only `exe_dir` makes the
    /// packaged `perception/` payload invisible on fresh installs.
    pub fn detect_with_resources(exe_dir: &Path, resource_dir: &Path) -> Self {
        Self::detect_with_lookup(exe_dir, resource_dir, &ToolLookup::system())
    }

    pub(crate) fn detect_with_lookup(
        exe_dir: &Path,
        resource_dir: &Path,
        lookup: &ToolLookup,
    ) -> Self {
        let (native_runtime, pinned_executable_bundle) = match &lookup.runtime_context {
            RuntimeContextLookup::SystemEnv => {
                // One runtime locator can carry either the historical Python v1
                // context or the selected generic executable bundle. Discriminate the
                // bounded envelope before invoking a typed parser so either supported
                // schema does not make the other consumer reject it.
                let context_schema = context_schema_from_env();
                // Set members are selected from one typed read so the Python and media
                // consumers observe the same sealed envelope for this desktop launch.
                let context_set = runtime_context_set_from_env(&context_schema);
                (
                    native_runtime_resolution(&context_schema, context_set.as_ref()),
                    pinned_executable_bundle_resolution(&context_schema, context_set.as_ref()),
                )
            }
            #[cfg(test)]
            RuntimeContextLookup::Fixed {
                native_runtime,
                pinned_executable_bundle,
            } => (native_runtime.clone(), pinned_executable_bundle.clone()),
        };
        // ── ffmpeg — MIRRORS the engine ladder (cut-media::toolpath), same
        // precedence, so ffmpeg_ok never contradicts what the engine resolves:
        //   1a. SHELLX_CUT_FFMPEG (full path)  1b. SHELLX_CUT_FFMPEG_DIR
        //   1c. persisted manual choice (system.set_ffmpeg override file)
        //   2/3. beside-exe / resources / app-data tools dir
        //   3b. macOS system dirs (/opt/homebrew/bin, /usr/local/bin)
        //   4. PATH
        // The env/manual rungs are validated but NOT re-exported as
        // ffmpeg_dir: the engine reads those sources itself.
        let (ffmpeg_ok, ffmpeg_dir, ffmpeg_source): (bool, Option<PathBuf>, &'static str) =
            match &pinned_executable_bundle {
                PinnedExecutableBundleResolution::Accepted { .. } => {
                    (true, None, "runner-pinned-bundle")
                }
                // A supplied bundle is an explicit product runtime input. Do
                // not inspect env/app-data/PATH if it fails validation.
                PinnedExecutableBundleResolution::Rejected { .. } => (false, None, "missing"),
                PinnedExecutableBundleResolution::Absent => {
                    let env_exe_ok = lookup
                        .ffmpeg_exe
                        .as_deref()
                        .filter(|v| !v.is_empty())
                        .map(PathBuf::from)
                        .is_some_and(|p| p.is_file());
                    let env_dir_hit = lookup
                        .ffmpeg_dir
                        .as_deref()
                        .filter(|v| !v.is_empty())
                        .map(PathBuf::from)
                        .and_then(|d| find_tool_dir("ffmpeg", std::slice::from_ref(&d)));

                    let mut ff_dirs = vec![exe_dir.join("ffmpeg")];
                    if resource_dir != exe_dir {
                        ff_dirs.push(resource_dir.join("ffmpeg"));
                    }
                    if let Some(t) = &lookup.appdata_tools_dir {
                        ff_dirs.push(t.join("ffmpeg"));
                    }
                    let bundled_hit = find_tool_dir("ffmpeg", &ff_dirs);
                    let system_hit = find_tool_dir("ffmpeg", &lookup.system_tool_dirs);

                    if env_exe_ok {
                        (true, None, "env")
                    } else if let Some(d) = env_dir_hit {
                        (true, Some(d), "env")
                    } else if manual_override_ffmpeg_in(
                        lookup.cut_home.as_deref(),
                        lookup.appdata_tools_dir.as_deref(),
                    )
                    .is_some()
                    {
                        (true, None, "manual-override")
                    } else if let Some(d) = bundled_hit {
                        (true, Some(d), "bundled-or-appdata")
                    } else if let Some(d) = system_hit {
                        (true, Some(d), "system-dir")
                    } else if lookup
                        .path_ffmpeg_ok
                        .unwrap_or_else(|| runnable_on_path("ffmpeg", "-version"))
                    {
                        (true, None, "path")
                    } else {
                        (false, None, "missing")
                    }
                }
            };

        // ── sidecar: beside-exe `perception/` → app-data perception/ ─────────
        // "ok" requires a venv python, since instruments.py alone can't run the
        // whisper/torch stack. The script itself ships beside the exe.
        let mut bundled_sc_dirs = vec![exe_dir.join("perception")];
        if resource_dir != exe_dir {
            bundled_sc_dirs.push(resource_dir.join("perception"));
        }
        let bundled_sidecar_dir = bundled_sc_dirs
            .iter()
            .find(|dir| dir.join("instruments.py").is_file())
            .cloned();
        let mut sc_dirs = bundled_sc_dirs;
        if let Some(s) = &lookup.appdata_sidecar_dir {
            sc_dirs.push(s.clone());
        }
        let legacy_sidecar_dir = sc_dirs
            .iter()
            .find(|d| d.join("instruments.py").is_file())
            .cloned();
        let sidecar_python_dir = sc_dirs
            .iter()
            .find(|d| {
                sidecar_venv_python_usable_for_platform(
                    &sidecar_venv_python(d),
                    lookup.macos_sidecar_rules,
                )
            })
            .cloned();
        let sidecar_dir =
            selected_sidecar_dir(&native_runtime, bundled_sidecar_dir, legacy_sidecar_dir);
        let sidecar_ok = match &native_runtime {
            NativeRuntimeResolution::Accepted { .. } => sidecar_dir.is_some(),
            NativeRuntimeResolution::Absent | NativeRuntimeResolution::Rejected { .. } => {
                sidecar_dir.is_some() && sidecar_python_dir.is_some()
            }
        };

        Self {
            ffmpeg_dir,
            ffmpeg_ok,
            ffmpeg_source,
            sidecar_dir,
            sidecar_ok,
            native_runtime,
            pinned_executable_bundle,
        }
    }

    /// Machine-readable resolution outcome as JSON. Written to a file at startup
    /// (see `write_doctor_file`) so the cold-install verification can prove WHICH
    /// ffmpeg/python the installed app resolved WITHOUT needing Tauri IPC — the
    /// engine-served UI is a remote origin and Tauri 2 does not grant remote
    /// origins access to custom app commands, so a file is the honest,
    /// ACL-independent proof surface.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "ffmpeg": {
                "ok": self.ffmpeg_ok,
                "dir": self.ffmpeg_dir.as_ref().map(|p| p.display().to_string()),
                "source": self.ffmpeg_source,
            },
            "sidecar": {
                "ok": self.sidecar_ok,
                "dir": self.sidecar_dir.as_ref().map(|p| p.display().to_string()),
                "source": if self.sidecar_ok { "bundled-or-appdata" } else { "missing" },
            },
            "nativeRuntime": self.native_runtime.to_json(),
            "pinnedExecutableBundle": self.pinned_executable_bundle.to_json(),
            "hint": self.bootstrap_hint(),
        })
    }

    /// Write `to_json()` under `SHELLX_CUT_HOME` for isolated runs, otherwise
    /// beside the app-data tools dir. Best-effort; returns the path written.
    pub fn write_doctor_file(&self) -> Option<PathBuf> {
        let root = tools_doctor_root(
            std::env::var_os("SHELLX_CUT_HOME").as_deref(),
            appdata_tools_dir().and_then(|t| t.parent().map(Path::to_path_buf)),
        )?;
        #[cfg(unix)]
        if std::env::var_os("SHELLX_CUT_HOME").is_some_and(|home| !home.is_empty()) {
            private_state_home::create_private_state_home_at(&root).ok()?;
        }
        let _ = std::fs::create_dir_all(&root);
        let path = root.join("tools-doctor.json");
        let body = serde_json::to_string_pretty(&self.to_json()).ok()?;
        std::fs::write(&path, body).ok()?;
        Some(path)
    }

    /// A user-facing bootstrap summary: which heavy deps are missing and the
    /// exact one-command fix for each. Empty string ⇒ everything is present.
    /// Surfaced verbatim in engine_status so the cold notebook is never left
    /// guessing (NO silent failures).
    pub fn bootstrap_hint(&self) -> String {
        let mut lines = Vec::new();
        if !self.ffmpeg_ok
            && matches!(
                &self.pinned_executable_bundle,
                PinnedExecutableBundleResolution::Absent
            )
        {
            // Platform-specific fix: the resolver looks beside the exe, then in
            // the app-data tools/ffmpeg dir, then PATH (tools.rs::detect). The
            // in-app download (fetch.rs) is a different pinned build per OS, so
            // each OS gets its OWN honest fix — never a win64 zip path on a Mac.
            lines.push(ffmpeg_missing_hint());
        }
        if !self.sidecar_ok {
            // ASCII-only: this string round-trips through PowerShell consoles +
            // log files on cold boxes; non-ASCII dashes/arrows mojibake there.
            lines.push(
                "Transcription + perception (AI cuts, captions, receipts) need\n\
                 the Python sidecar - optional; core editing works without it.\n\
                 Choose Install captions in the app later, or skip."
                    .to_string(),
            );
        }
        if let Some(reason) = self.native_runtime.error() {
            lines.push(format!("Prepared native runtime rejected: {reason}"));
        }
        if let Some(reason) = self.pinned_executable_bundle.error() {
            lines.push(format!("Pinned executable bundle rejected: {reason}"));
        }
        lines.join("\n\n")
    }

    /// Apply only pre-verified bundle paths to a spawned engine. In the
    /// normal no-bundle case this preserves the existing directory hand-off and
    /// all ordinary end-user resolution/download behavior.
    pub fn apply_engine_tool_overrides(&self, command: &mut std::process::Command) {
        match &self.pinned_executable_bundle {
            PinnedExecutableBundleResolution::Accepted {
                ffmpeg, ffprobe, ..
            } => {
                command.env(ENV_FFMPEG_EXE, ffmpeg);
                command.env(ENV_FFPROBE_EXE, ffprobe);
                command.env_remove(ENV_FFMPEG_DIR);
            }
            PinnedExecutableBundleResolution::Absent
            | PinnedExecutableBundleResolution::Rejected { .. } => {
                if let Some(ffmpeg_dir) = &self.ffmpeg_dir {
                    command.env(ENV_FFMPEG_DIR, ffmpeg_dir);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[cfg(target_os = "linux")]
    #[test]
    fn ffmpeg_path_probe_ignores_relative_entry() {
        const CHILD: &str = "SHELLX_CUT_DESKTOP_PATH_PROBE_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let marker = PathBuf::from(std::env::var_os("SHELLX_CUT_TEST_MARKER").unwrap());
            let safe = PathBuf::from(std::env::var_os("SHELLX_CUT_TEST_SAFE_FFMPEG").unwrap());
            let exe_dir = PathBuf::from(std::env::var_os("SHELLX_CUT_TEST_EXE_DIR").unwrap());
            let found = ToolResolution::detect(&exe_dir);
            assert!(found.ffmpeg_ok);
            assert_eq!(found.ffmpeg_source, "path");
            assert!(!marker.exists(), "planted ffmpeg ran during discovery");
            std::fs::remove_file(safe).unwrap();
            let missing = ToolResolution::detect(&exe_dir);
            assert!(!missing.ffmpeg_ok);
            assert_eq!(missing.ffmpeg_source, "missing");
            return;
        }

        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("scut-desktop-path-{}", std::process::id()));
        let received = root.join("received");
        let safe_dir = root.join("safe-bin");
        let exe_dir = root.join("desktop");
        std::fs::create_dir_all(&received).unwrap();
        std::fs::create_dir_all(&safe_dir).unwrap();
        std::fs::create_dir_all(&exe_dir).unwrap();
        let marker = root.join("planted-ffmpeg-ran");
        let planted = received.join("ffmpeg");
        let safe = safe_dir.join("ffmpeg");
        std::fs::write(
            &planted,
            b"#!/bin/sh\nprintf ran > \"$SHELLX_CUT_TEST_MARKER\"\n",
        )
        .unwrap();
        std::fs::write(&safe, b"#!/bin/sh\nexit 0\n").unwrap();
        for executable in [&planted, &safe] {
            std::fs::set_permissions(executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = std::env::join_paths([PathBuf::from("."), safe_dir]).unwrap();
        let output = crate::spawn_gate::output(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tools::tests::ffmpeg_path_probe_ignores_relative_entry",
                    "--nocapture",
                ])
                .current_dir(&received)
                .env("PATH", path)
                .env(CHILD, "1")
                .env("SHELLX_CUT_TEST_MARKER", &marker)
                .env("SHELLX_CUT_TEST_SAFE_FFMPEG", &safe)
                .env("SHELLX_CUT_TEST_EXE_DIR", &exe_dir)
                .env("SHELLX_CUT_HOME", root.join("home"))
                .env("XDG_DATA_HOME", root.join("data"))
                .env("HOME", root.join("home"))
                .env_remove(CONTEXT_ENV)
                .env_remove(ENV_FFMPEG_EXE)
                .env_remove(ENV_FFMPEG_DIR),
        )
        .unwrap();
        let report = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let planted_ran = marker.exists();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(!planted_ran, "planted ffmpeg ran:\n{report}");
        assert!(
            output.status.success() && report.contains("1 passed"),
            "isolated discovery failed:\n{report}"
        );
    }

    fn sha256(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    #[test]
    fn native_runtime_resolution_accepts_pins_and_rejects_a_present_bad_locator() {
        let _guard = lock_test_env();
        assert_eq!(CONTEXT_ENV, "RELEASE_RUNNER_NATIVE_RUNTIME_CONTEXT");
        let _restore = EnvRestore::capture(&[CONTEXT_ENV]);
        let temp = std::env::temp_dir().join(format!(
            "scut-native-runtime-resolution-{}",
            std::process::id()
        ));
        let root = temp.join("runtime");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("python"), b"python").unwrap();
        std::fs::write(root.join("onnx_asr.py"), b"import").unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        let interpreter = root.join("python");
        let import = root.join("onnx_asr.py");
        let context = serde_json::json!({
            "schema": cut_native_runtime_context::CONTEXT_CONTRACT,
            "root": root,
            "manifestSha256": "a".repeat(64),
            "receiptSha256": "b".repeat(64),
            "interpreter": {
                "path": interpreter,
                "sha256": sha256(b"python"),
                "version": "3.12.13",
            },
            "imports": [{
                "module": "onnx_asr",
                "path": import,
                "sha256": sha256(b"import"),
            }],
            "models": [],
            "files": 2,
            "totalBytes": 12,
        });
        let locator = temp.join("native-runtime-context.json");

        std::env::remove_var(CONTEXT_ENV);
        let context_schema = context_schema_from_env();
        assert!(matches!(
            native_runtime_resolution(&context_schema, None),
            NativeRuntimeResolution::Absent
        ));

        std::fs::write(&locator, serde_json::to_vec(&context).unwrap()).unwrap();
        std::env::set_var(CONTEXT_ENV, &locator);
        let context_schema = context_schema_from_env();
        assert!(matches!(
            native_runtime_resolution(&context_schema, None),
            NativeRuntimeResolution::Accepted { .. }
        ));
        assert!(matches!(
            pinned_executable_bundle_resolution(&context_schema, None),
            PinnedExecutableBundleResolution::Absent
        ));

        std::fs::write(&locator, b"not json").unwrap();
        let context_schema = context_schema_from_env();
        assert!(matches!(
            native_runtime_resolution(&context_schema, None),
            NativeRuntimeResolution::Rejected { .. }
        ));
        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn accepted_native_runtime_does_not_select_the_legacy_appdata_sidecar() {
        let native = NativeRuntimeResolution::Accepted {
            locator: PathBuf::from("/runtime/context.json"),
            interpreter: PathBuf::from("/runtime/python"),
        };
        let bundled = Some(PathBuf::from("/app/resources/perception"));
        let appdata = Some(PathBuf::from("/user/perception"));
        assert_eq!(
            selected_sidecar_dir(&native, bundled.clone(), appdata),
            bundled
        );
        assert!(
            selected_sidecar_dir(&native, None, Some(PathBuf::from("/user/perception"))).is_none()
        );
    }

    #[test]
    fn exe_name_platform() {
        if cfg!(windows) {
            assert_eq!(exe_name("ffprobe"), "ffprobe.exe");
        } else {
            assert_eq!(exe_name("ffprobe"), "ffprobe");
        }
    }

    #[test]
    fn detect_in_empty_dir_reports_no_bundled_ffmpeg() {
        // Isolated lookup with empty app-data/system dirs and no PATH ffmpeg:
        // result must be missing on every OS regardless of host FFmpeg or env.
        let tmp = std::env::temp_dir().join(format!("scut-tools-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::create_dir_all(&tmp);
        let lookup = ToolLookup::isolated(&tmp.join("data"));
        let r = ToolResolution::detect_with_lookup(&tmp, &tmp, &lookup);
        assert!(
            r.ffmpeg_dir.is_none(),
            "no ffmpeg should be found beside an empty dir"
        );
        assert!(!r.ffmpeg_ok, "empty isolated lookup must report no ffmpeg");
        assert_eq!(r.ffmpeg_source, "missing");
        // sidecar venv absent in a clean temp dir.
        assert!(!r.sidecar_ok, "no venv beside an empty dir");
        assert!(r.sidecar_dir.is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Save-and-restore guard for the env vars the ffmpeg-ladder tests touch,
    /// so a failing assert can't leak state into sibling tests.
    struct EnvRestore(Vec<(&'static str, Option<std::ffi::OsString>)>);
    impl EnvRestore {
        fn capture(keys: &[&'static str]) -> Self {
            Self(keys.iter().map(|k| (*k, std::env::var_os(k))).collect())
        }
    }
    impl Drop for EnvRestore {
        fn drop(&mut self) {
            for (k, v) in &self.0 {
                match v {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
            }
        }
    }

    const LADDER_ENV_KEYS: &[&str] = &[
        ENV_FFMPEG_EXE,
        ENV_FFPROBE_EXE,
        ENV_FFMPEG_DIR,
        CONTEXT_ENV,
        "SHELLX_CUT_HOME",
        "XDG_DATA_HOME",
        "HOME",
        "LOCALAPPDATA",
    ];

    #[test]
    fn tools_doctor_writes_to_attempt_home_and_preserves_normal_appdata_destination() {
        let _guard = lock_test_env();
        let _restore =
            EnvRestore::capture(&["SHELLX_CUT_HOME", "LOCALAPPDATA", "XDG_DATA_HOME", "HOME"]);
        let tmp =
            std::env::temp_dir().join(format!("scut-doctor-path-test-{}", std::process::id()));
        let home = tmp.join("attempt-home");
        let appdata = tmp.join("user-appdata");
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("SHELLX_CUT_HOME", &home);
        std::env::set_var("LOCALAPPDATA", &appdata);
        std::env::set_var("XDG_DATA_HOME", &appdata);
        std::env::set_var("HOME", &tmp);
        let doctor = ToolResolution::default();

        let isolated = doctor.write_doctor_file().unwrap();
        assert_eq!(isolated, home.join("tools-doctor.json"));
        assert!(isolated.is_file());
        assert!(
            !appdata.exists(),
            "isolated launch must not create user AppData"
        );

        std::env::remove_var("SHELLX_CUT_HOME");
        let expected_fallback = appdata_tools_dir()
            .unwrap()
            .parent()
            .unwrap()
            .join("tools-doctor.json");
        let ordinary = doctor.write_doctor_file().unwrap();
        assert_eq!(ordinary, expected_fallback);
        assert!(ordinary.is_file());

        std::env::set_var("SHELLX_CUT_HOME", tmp.join("missing-home"));
        assert!(doctor.write_doctor_file().is_none());
        assert!(!tmp.join("missing-home").exists());
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn tools_doctor_protects_existing_attempt_home_before_writing() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let _guard = lock_test_env();
        let _restore = EnvRestore::capture(&["SHELLX_CUT_HOME"]);
        let tmp =
            std::env::temp_dir().join(format!("scut-doctor-private-test-{}", std::process::id()));
        let home = tmp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o775)).unwrap();
        std::env::set_var("SHELLX_CUT_HOME", &home);
        assert!(ToolResolution::default().write_doctor_file().is_some());
        assert_eq!(
            std::fs::metadata(&home).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let link = tmp.join("link");
        symlink(&home, &link).unwrap();
        std::env::set_var("SHELLX_CUT_HOME", &link);
        std::fs::remove_file(home.join("tools-doctor.json")).unwrap();
        assert!(ToolResolution::default().write_doctor_file().is_none());
        assert!(!home.join("tools-doctor.json").exists());
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    /// The shell must report ffmpeg through the same ladder the engine resolves
    /// with — here the SHELLX_CUT_FFMPEG_DIR
    /// env rung, which detection previously ignored entirely.
    #[test]
    fn detect_env_dir_override_reports_env_source() {
        let _guard = lock_test_env();
        let _restore = EnvRestore::capture(LADDER_ENV_KEYS);
        let tmp = std::env::temp_dir().join(format!("scut-envdir-test-{}", std::process::id()));
        let ffdir = tmp.join("ff");
        std::fs::create_dir_all(&ffdir).unwrap();
        std::fs::write(ffdir.join(exe_name("ffmpeg")), "").unwrap();
        std::env::remove_var(CONTEXT_ENV);
        std::env::remove_var(ENV_FFMPEG_EXE);
        std::env::remove_var(ENV_FFPROBE_EXE);
        std::env::set_var(ENV_FFMPEG_DIR, &ffdir);
        std::env::set_var("SHELLX_CUT_HOME", tmp.join("home"));
        std::env::set_var("XDG_DATA_HOME", tmp.join("data"));
        std::env::set_var("HOME", tmp.join("home"));
        std::env::set_var("LOCALAPPDATA", tmp.join("data"));

        let r = ToolResolution::detect(&tmp.join("empty"));
        assert!(r.ffmpeg_ok, "env dir rung must satisfy detection");
        assert_eq!(r.ffmpeg_source, "env");
        assert_eq!(r.ffmpeg_dir.as_deref(), Some(ffdir.as_path()));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The persisted in-app ffmpeg choice (system.set_ffmpeg) must count as
    /// present — the engine reads that file itself, so reporting it missing
    /// contradicts actual product behavior.
    #[test]
    fn detect_manual_override_file_reports_manual_source() {
        let _guard = lock_test_env();
        let _restore = EnvRestore::capture(LADDER_ENV_KEYS);
        let tmp = std::env::temp_dir().join(format!("scut-override-test-{}", std::process::id()));
        let home = tmp.join("cut-home");
        let chosen = tmp.join("bin").join(exe_name("ffmpeg"));
        std::fs::create_dir_all(chosen.parent().unwrap()).unwrap();
        std::fs::write(&chosen, "").unwrap();
        std::fs::create_dir_all(home.join("preferences")).unwrap();
        std::fs::write(
            home.join("preferences").join("ffmpeg-override"),
            format!("{}\n", chosen.display()),
        )
        .unwrap();
        std::env::remove_var(CONTEXT_ENV);
        std::env::remove_var(ENV_FFMPEG_EXE);
        std::env::remove_var(ENV_FFPROBE_EXE);
        std::env::remove_var(ENV_FFMPEG_DIR);
        std::env::set_var("SHELLX_CUT_HOME", &home);
        std::env::set_var("XDG_DATA_HOME", tmp.join("data"));
        std::env::set_var("HOME", tmp.join("unix-home"));
        std::env::set_var("LOCALAPPDATA", tmp.join("data"));

        let r = ToolResolution::detect(&tmp.join("empty"));
        assert!(
            r.ffmpeg_ok,
            "persisted manual choice must satisfy detection"
        );
        assert_eq!(r.ffmpeg_source, "manual-override");
        assert!(
            r.ffmpeg_dir.is_none(),
            "the engine reads its own override file — do not re-export a dir"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(unix)]
    #[test]
    fn rejected_pinned_bundle_blocks_ambient_ffmpeg_discovery() {
        let _guard = lock_test_env();
        let _restore = EnvRestore::capture(LADDER_ENV_KEYS);
        let temp = std::env::temp_dir().join(format!(
            "scut-rejected-pinned-tool-bundle-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&temp).unwrap();
        let root = std::fs::canonicalize(&temp).unwrap();
        let locator = temp.join("native-runtime-context.json");
        let context = serde_json::json!({
            "schema": PINNED_EXECUTABLE_BUNDLE_CONTEXT_CONTRACT,
            "root": root,
            "manifestSha256": "a".repeat(64),
            "receiptSha256": "b".repeat(64),
            "platform": std::env::consts::OS,
            "architecture": std::env::consts::ARCH,
            "executables": [],
            "files": 0,
            "totalBytes": 0,
        });
        std::fs::write(&locator, serde_json::to_vec(&context).unwrap()).unwrap();
        let ambient = temp.join("ambient-ffmpeg");
        std::fs::write(&ambient, b"ambient").unwrap();
        std::env::set_var(CONTEXT_ENV, &locator);
        std::env::set_var(ENV_FFMPEG_EXE, ambient);

        let resolution = ToolResolution::detect(&temp.join("empty"));
        assert!(
            !resolution.ffmpeg_ok,
            "a rejected pinned bundle must not use ambient ffmpeg"
        );
        assert_eq!(resolution.ffmpeg_source, "missing");
        assert!(matches!(
            resolution.pinned_executable_bundle,
            PinnedExecutableBundleResolution::Rejected { .. }
        ));

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn pinned_bundle_exports_exact_pair_and_removes_directory_override() {
        let resolution = ToolResolution {
            ffmpeg_dir: Some(PathBuf::from("/ordinary/ffmpeg")),
            ffmpeg_ok: true,
            ffmpeg_source: "runner-pinned-bundle",
            sidecar_dir: None,
            sidecar_ok: false,
            native_runtime: NativeRuntimeResolution::Absent,
            pinned_executable_bundle: PinnedExecutableBundleResolution::Accepted {
                locator: PathBuf::from("/runner/context.json"),
                ffmpeg: PathBuf::from("/runner/tree/bin/ffmpeg"),
                ffprobe: PathBuf::from("/runner/tree/bin/ffprobe"),
            },
        };
        let mut command = std::process::Command::new("cutd");
        command.env(ENV_FFMPEG_DIR, "/ambient/ffmpeg");
        resolution.apply_engine_tool_overrides(&mut command);
        let envs: std::collections::BTreeMap<_, _> = command
            .get_envs()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().into_owned(),
                    value.map(|value| value.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert_eq!(
            envs.get(ENV_FFMPEG_EXE),
            Some(&Some("/runner/tree/bin/ffmpeg".into()))
        );
        assert_eq!(
            envs.get(ENV_FFPROBE_EXE),
            Some(&Some("/runner/tree/bin/ffprobe".into()))
        );
        assert_eq!(envs.get(ENV_FFMPEG_DIR), Some(&None));
    }

    /// The missing-ffmpeg hint must SAY what was searched (falsifiable report).
    #[test]
    fn missing_hint_names_searched_locations() {
        let hint = ffmpeg_missing_hint();
        assert!(hint.contains("Searched:"), "hint must list searched rungs");
        assert!(
            hint.contains("SHELLX_CUT_FFMPEG"),
            "hint must name the env overrides"
        );
        assert!(hint.contains("PATH"), "hint must name the PATH rung");
    }

    /// Drift guard: the shell's detection MIRRORS cut-media::toolpath (a
    /// separate workspace, so no shared code). If the engine's ladder changes,
    /// this test points at the contract that must be re-mirrored.
    #[test]
    fn shell_ladder_mirrors_engine_toolpath() {
        let engine = include_str!("../../../media/src/toolpath.rs");
        assert!(engine.contains(&format!(
            "pub const ENV_FFMPEG: &str = \"{}\";",
            ENV_FFMPEG_EXE
        )));
        assert!(engine.contains(&format!(
            "pub const ENV_FFMPEG_DIR: &str = \"{ENV_FFMPEG_DIR}\";"
        )));
        // rung 3b system dirs (macOS) — mirrored by macos_system_tool_dirs().
        assert!(engine.contains("/opt/homebrew/opt/ffmpeg-full/bin"));
        assert!(engine.contains("/usr/local/opt/ffmpeg-full/bin"));
        assert!(engine.contains("/opt/homebrew/bin"));
        assert!(engine.contains("/usr/local/bin"));
        // manual override file location — mirrored by manual_override_ffmpeg().
        assert!(engine.contains(".join(\"preferences\").join(\"ffmpeg-override\")"));
        assert!(engine.contains("root.join(\"ffmpeg-override\")"));
    }

    #[test]
    fn detect_finds_packaged_resource_sidecar_payload() {
        let tmp = std::env::temp_dir().join(format!("scut-resource-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let exe_dir = tmp.join("Contents").join("MacOS");
        let resource_dir = tmp.join("Contents").join("Resources");
        let perception = resource_dir.join("perception");
        let _ = std::fs::create_dir_all(&perception);
        std::fs::write(perception.join("instruments.py"), "# test payload").unwrap();

        let lookup = ToolLookup::isolated(&tmp.join("data"));
        let r = ToolResolution::detect_with_lookup(&exe_dir, &resource_dir, &lookup);
        assert_eq!(r.sidecar_dir.as_deref(), Some(perception.as_path()));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn detect_does_not_report_venv_only_sidecar_ready() {
        let tmp = std::env::temp_dir().join(format!("scut-venv-only-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let exe_dir = tmp.join("app");
        let appdata = tmp.join("data");
        let perception = appdata.join("perception");
        let py = sidecar_venv_python(&perception);
        std::fs::create_dir_all(py.parent().unwrap()).unwrap();
        std::fs::write(&py, "").unwrap();

        let lookup = ToolLookup::isolated(&appdata);
        let r = ToolResolution::detect_with_lookup(&exe_dir, &exe_dir, &lookup);
        assert!(
            !r.sidecar_ok,
            "a venv without instruments.py is not a runnable sidecar"
        );
        assert!(
            r.sidecar_dir.is_none(),
            "do not export a venv-only dir as a payload dir"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn detect_with_isolated_lookup_ignores_host_env_and_appdata_installs() {
        let _guard = lock_test_env();
        let _restore = EnvRestore::capture(LADDER_ENV_KEYS);
        let tmp = std::env::temp_dir().join(format!("scut-isolated-lookup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);

        let host_exe = tmp.join("host-env").join(exe_name("ffmpeg"));
        let host_dir = tmp.join("host-dir");
        let host_home = tmp.join("host-home");
        let host_appdata = tmp.join("host-appdata");
        for path in [
            host_exe.clone(),
            host_dir.join(exe_name("ffmpeg")),
            host_appdata
                .join("ShellX Cut")
                .join("tools")
                .join("ffmpeg")
                .join("bin")
                .join(exe_name("ffmpeg")),
            host_appdata
                .join("shellx-cut")
                .join("tools")
                .join("ffmpeg")
                .join("bin")
                .join(exe_name("ffmpeg")),
            host_home
                .join("Library/Application Support/ShellX Cut/tools/ffmpeg/bin")
                .join(exe_name("ffmpeg")),
        ] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
        }
        std::env::set_var(ENV_FFMPEG_EXE, &host_exe);
        std::env::set_var(ENV_FFMPEG_DIR, &host_dir);
        std::env::set_var("LOCALAPPDATA", &host_appdata);
        std::env::set_var("XDG_DATA_HOME", &host_appdata);
        std::env::set_var("HOME", &host_home);
        std::env::set_var("SHELLX_CUT_HOME", &host_home);

        let isolated_root = tmp.join("clean-appdata");
        let r = ToolResolution::detect_with_lookup(
            &tmp.join("empty-exe"),
            &tmp.join("empty-res"),
            &ToolLookup::isolated(&isolated_root),
        );
        assert!(!r.ffmpeg_ok);
        assert!(r.ffmpeg_dir.is_none());
        assert_eq!(r.ffmpeg_source, "missing");
        assert!(!r.sidecar_ok);
        assert!(r.sidecar_dir.is_none());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn detect_with_lookup_exercises_system_dir_appdata_and_path_rungs() {
        let tmp = std::env::temp_dir().join(format!("scut-rungs-lookup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let exe_dir = tmp.join("exe");
        let res_dir = tmp.join("res");
        let appdata = tmp.join("appdata");
        let sys_dir = tmp.join("homebrew").join("bin");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&res_dir).unwrap();
        std::fs::create_dir_all(&sys_dir).unwrap();

        // Empty / non-existent inputs and None appdata dirs report missing.
        let mut empty_lookup = ToolLookup::isolated(&appdata);
        empty_lookup.appdata_tools_dir = None;
        empty_lookup.appdata_sidecar_dir = None;
        empty_lookup.ffmpeg_exe = Some(std::ffi::OsString::new());
        empty_lookup.ffmpeg_dir = Some(std::ffi::OsString::new());
        empty_lookup.cut_home = Some(std::ffi::OsString::new());
        let r_empty = ToolResolution::detect_with_lookup(&exe_dir, &res_dir, &empty_lookup);
        assert!(!r_empty.ffmpeg_ok);
        assert_eq!(r_empty.ffmpeg_source, "missing");
        assert!(!r_empty.sidecar_ok);

        // PATH-only fallback via injected lookup.
        let mut lookup = ToolLookup::isolated(&appdata);
        lookup.path_ffmpeg_ok = Some(true);
        let r_path = ToolResolution::detect_with_lookup(&exe_dir, &res_dir, &lookup);
        assert!(r_path.ffmpeg_ok);
        assert_eq!(r_path.ffmpeg_source, "path");
        assert!(r_path.ffmpeg_dir.is_none());

        // Injected system dir (mirrors macOS Homebrew dirs) beats PATH.
        std::fs::write(sys_dir.join(exe_name("ffmpeg")), "").unwrap();
        lookup.system_tool_dirs = vec![sys_dir.clone()];
        let r_sys = ToolResolution::detect_with_lookup(&exe_dir, &res_dir, &lookup);
        assert!(r_sys.ffmpeg_ok);
        assert_eq!(r_sys.ffmpeg_source, "system-dir");
        assert_eq!(r_sys.ffmpeg_dir.as_deref(), Some(sys_dir.as_path()));

        // Injected appdata tools dir beats system dir.
        let app_ff_bin = appdata.join("tools").join("ffmpeg").join("bin");
        std::fs::create_dir_all(&app_ff_bin).unwrap();
        std::fs::write(app_ff_bin.join(exe_name("ffmpeg")), "").unwrap();
        let r_app = ToolResolution::detect_with_lookup(&exe_dir, &res_dir, &lookup);
        assert!(r_app.ffmpeg_ok);
        assert_eq!(r_app.ffmpeg_source, "bundled-or-appdata");
        assert_eq!(r_app.ffmpeg_dir.as_deref(), Some(app_ff_bin.as_path()));

        // Stale manual override file falls back to appdata; valid manual wins.
        let home = tmp.join("home");
        std::fs::create_dir_all(home.join("preferences")).unwrap();
        let override_file = home.join("preferences").join("ffmpeg-override");
        std::fs::write(
            &override_file,
            format!("{}\n", tmp.join("missing-ffmpeg").display()),
        )
        .unwrap();
        lookup.cut_home = Some(home.clone().into_os_string());
        let r_stale_man = ToolResolution::detect_with_lookup(&exe_dir, &res_dir, &lookup);
        assert_eq!(r_stale_man.ffmpeg_source, "bundled-or-appdata");
        let chosen = tmp.join("chosen-ffmpeg");
        std::fs::write(&chosen, "").unwrap();
        std::fs::write(&override_file, format!("{}\n", chosen.display())).unwrap();
        let r_man = ToolResolution::detect_with_lookup(&exe_dir, &res_dir, &lookup);
        assert_eq!(r_man.ffmpeg_source, "manual-override");
        assert!(r_man.ffmpeg_dir.is_none());

        // Injected ENV_FFMPEG_EXE beats manual override.
        let env_exe = tmp.join("env-ffmpeg");
        std::fs::write(&env_exe, "").unwrap();
        lookup.ffmpeg_exe = Some(env_exe.into_os_string());
        let r_exe = ToolResolution::detect_with_lookup(&exe_dir, &res_dir, &lookup);
        assert_eq!(r_exe.ffmpeg_source, "env");
        assert!(r_exe.ffmpeg_dir.is_none());

        // macOS sidecar rule via injected lookup: Apple-stub venv rejected when enabled.
        let stub_sc = tmp.join("stub-sc");
        let stub_py = sidecar_venv_python(&stub_sc);
        std::fs::create_dir_all(stub_py.parent().unwrap()).unwrap();
        std::fs::write(stub_sc.join("instruments.py"), "# payload").unwrap();
        std::fs::write(&stub_py, "").unwrap();
        std::fs::write(
            stub_sc.join(".venv").join("pyvenv.cfg"),
            "home = /usr/bin\nexecutable = /usr/bin/python3.12\n",
        )
        .unwrap();
        let mut sc_lookup = ToolLookup::isolated(&appdata);
        sc_lookup.appdata_sidecar_dir = Some(stub_sc);
        sc_lookup.macos_sidecar_rules = false;
        assert!(ToolResolution::detect_with_lookup(&exe_dir, &res_dir, &sc_lookup).sidecar_ok);
        sc_lookup.macos_sidecar_rules = true;
        assert!(!ToolResolution::detect_with_lookup(&exe_dir, &res_dir, &sc_lookup).sidecar_ok);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn macos_stub_python_venv_is_not_sidecar_ready() {
        let tmp =
            std::env::temp_dir().join(format!("scut-stub-python-test-{}", std::process::id()));
        let stale = tmp.join("stale");
        let fresh = tmp.join("fresh");
        let stale_py = sidecar_venv_python(&stale);
        let fresh_py = sidecar_venv_python(&fresh);
        std::fs::create_dir_all(stale_py.parent().unwrap()).unwrap();
        std::fs::create_dir_all(fresh_py.parent().unwrap()).unwrap();
        std::fs::write(&stale_py, "").unwrap();
        std::fs::write(&fresh_py, "").unwrap();
        std::fs::write(
            stale.join(".venv").join("pyvenv.cfg"),
            "home = /usr/bin\nexecutable = /usr/bin/python3.12\n",
        )
        .unwrap();
        std::fs::write(
            fresh.join(".venv").join("pyvenv.cfg"),
            "home = /Users/example/.local/share/uv/python/cpython-3.12\n",
        )
        .unwrap();

        assert!(
            !sidecar_venv_python_usable_for_platform(&stale_py, true),
            "macOS Apple-stub venvs must not be reported ready"
        );
        assert!(
            sidecar_venv_python_usable_for_platform(&fresh_py, true),
            "non-stub managed venvs remain valid"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
