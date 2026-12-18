//! Pre-install destination free-space checks for tool setup verbs.
//!
//! Each setup verb installs to its own destination (`appdata_tools_dir`,
//! `appdata_sidecar_dir`, `appdata_matte_dir`, or `matanyone_dir`), which need
//! not share a filesystem with the general `disk` card (`appdata_tools_dir`).
//! Probing the actual setup destination via `nearest_existing` catches an
//! already-insufficient drive before any job is created or download starts.

use cut_core::{error_codes, CutError};
use std::path::{Path, PathBuf};

pub(crate) const FFMPEG_MIN_FREE_BYTES: u64 = 500 * 1024 * 1024;
pub(crate) const VC_RUNTIME_MIN_FREE_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const UV_MIN_FREE_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const PERCEPTION_MIN_FREE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub(crate) const RVM_MIN_FREE_BYTES: u64 = 32 * 1024 * 1024;
pub(crate) const MATANYONE_MIN_FREE_BYTES: u64 = if cfg!(target_os = "macos") {
    2 * 1024 * 1024 * 1024
} else {
    4 * 1024 * 1024 * 1024
};

#[cfg(test)]
pub(crate) type TestFreeProbe = std::sync::Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>;

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_FREE_PROBE: std::cell::RefCell<Option<TestFreeProbe>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn test_free_probe_override() -> Option<TestFreeProbe> {
    TEST_FREE_PROBE.with(|cell| cell.borrow().clone())
}

#[cfg(not(test))]
pub(crate) fn test_free_probe_override() -> Option<()> {
    None
}

/// Keep the install floors for a cold setup or repair. Both cold and model-only
/// setup can download weights to a separately mounted model or staging folder.
pub(crate) async fn check_captions_space(
    warm: bool,
    selection: cut_perception::EffectiveSttSelection,
) -> Result<(), CutError> {
    use cut_perception::captions_installation::{inspect_captions_installation, InstallationState};
    let mut targets = Vec::new();
    let mut model_only = false;
    if warm {
        let (ready, plan) = tokio::task::spawn_blocking(move || {
            let installation = inspect_captions_installation();
            let ready = installation.state == InstallationState::Ready
                && installation.python.as_deref().is_some_and(|python| {
                    super::perception_card::selected_runtime_ready(python, &selection)
                });
            let plan = cut_perception::ordinary_stt::caption_download_plan(
                selection.model.as_deref(),
                selection.language.as_deref(),
            );
            (ready, plan)
        })
        .await
        .map_err(|error| {
            CutError::new(
                error_codes::IO,
                "Could not check the space needed for captions.",
                error.to_string(),
            )
            .with_suggested_action("Try installing captions again.")
        })?;
        if let Some(plan) = plan {
            model_only = ready;
            targets.extend(
                plan.targets
                    .into_iter()
                    .map(|(path, bytes)| (Some(path), bytes.saturating_add(256 * 1024 * 1024))),
            );
        }
    }
    if !model_only {
        targets.push((
            cut_perception::appdata_sidecar_dir(),
            PERCEPTION_MIN_FREE_BYTES,
        ));
        targets.push((cut_media::toolpath::appdata_tools_dir(), UV_MIN_FREE_BYTES));
    }
    check_destination_space("Captions and transcription", targets).await
}

/// Check free space for each `(destination, min_free_bytes)` pair off the async
/// executor before creating a setup job.
pub(crate) async fn check_destination_space(
    tool_name: &'static str,
    targets: Vec<(Option<PathBuf>, u64)>,
) -> Result<(), CutError> {
    let free_override = test_free_probe_override();
    tokio::task::spawn_blocking(move || {
        for (dest, min_free_bytes) in targets {
            require_destination_free_space(
                tool_name,
                dest.as_deref(),
                min_free_bytes,
                free_override.as_ref(),
            )?;
        }
        Ok(())
    })
    .await
    .map_err(|error| {
        CutError::new(
            error_codes::IO,
            format!("Could not check free disk space before installing {tool_name}."),
            format!("the destination free-space check task stopped: {error}"),
        )
        .with_suggested_action(format!(
            "Check available disk space and try installing {tool_name} again."
        ))
    })?
}

/// Check free space on the filesystem holding `dest` (using its nearest existing
/// ancestor when `dest` does not exist yet). Best-effort when the platform
/// cannot read free space (`None` does not raise a false alarm).
pub(crate) fn require_destination_free_space(
    tool_name: &str,
    dest: Option<&Path>,
    min_free_bytes: u64,
    #[cfg(test)] free_override: Option<&TestFreeProbe>,
    #[cfg(not(test))] _free_override: Option<&()>,
) -> Result<(), CutError> {
    let Some(dir) = dest else {
        return Ok(());
    };
    let probe = super::nearest_existing(dir);
    #[cfg(test)]
    let free = match free_override {
        Some(probe_fn) => probe_fn(&probe),
        None => super::free_total_bytes(&probe).0,
    };
    #[cfg(not(test))]
    let free = super::free_total_bytes(&probe).0;
    require_free_bytes(tool_name, dir, &probe, free, min_free_bytes)
}

pub(crate) fn require_free_bytes(
    tool_name: &str,
    dest: &Path,
    probe: &Path,
    free: Option<u64>,
    min_free_bytes: u64,
) -> Result<(), CutError> {
    let Some(free_bytes) = free else {
        return Ok(());
    };
    if free_bytes >= min_free_bytes {
        return Ok(());
    }
    let shortfall = min_free_bytes - free_bytes;
    Err(CutError::new(
        error_codes::NOT_ENOUGH_SPACE,
        format!(
            "Not enough free disk space on {} to install {tool_name}: {} free, needs at least {}.",
            probe.display(),
            super::human_bytes(free_bytes),
            super::human_bytes(min_free_bytes),
        ),
        format!(
            "the setup destination folder '{}' (checked on '{}') has {} free, below the {} needed",
            dest.display(),
            probe.display(),
            super::human_bytes(free_bytes),
            super::human_bytes(min_free_bytes),
        ),
    )
    .with_suggested_action(format!(
        "Free at least {} on {} and try installing {tool_name} again.",
        super::human_bytes(shortfall),
        probe.display(),
    ))
    .with_requirement("disk_space"))
}
