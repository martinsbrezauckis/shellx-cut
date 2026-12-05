//! Admit embedded renderer media against the initiating project snapshot.
use cut_core::{error_codes, CutError, Project};
use std::path::{Path, PathBuf};

pub(crate) fn load(
    dir: &Path,
    project: &Project,
    path: &Path,
) -> Result<record_core::EditPlan, CutError> {
    let mut plan = super::polish::load_plan(path)?;
    admit(dir, project, &mut plan)?;
    Ok(plan)
}

fn canonical_plain_file(
    dir: &Path,
    raw: &str,
) -> Result<Option<PathBuf>, record_recovery::ManifestError> {
    let path = Path::new(raw);
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        dir.join(path)
    };
    if record_recovery::is_plain_regular_file(&path)? {
        return path
            .canonicalize()
            .map(Some)
            .map_err(|source| record_recovery::ManifestError::Io { path, source });
    }
    Ok(None)
}

pub(crate) fn admit(
    dir: &Path,
    project: &Project,
    plan: &mut record_core::EditPlan,
) -> Result<(), CutError> {
    let root = dir
        .canonicalize()
        .map_err(|_| denied_webcam("The project folder could not be accessed."))?;
    if let Some(camera) = plan.webcam.as_mut() {
        let canonical = canonical_plain_file(dir, &camera.source)
            .map_err(webcam_io)?
            .ok_or_else(|| denied_webcam("The webcam source is not a plain local file."))?;
        let registered = project.assets.values().any(|asset| {
            let asset = Path::new(&asset.path);
            let asset = if asset.is_absolute() {
                asset.to_owned()
            } else {
                dir.join(asset)
            };
            asset.canonicalize().is_ok_and(|asset| asset == canonical)
        });
        if !canonical.starts_with(&root) && !registered {
            return Err(denied_webcam(
                "webcam source must belong to this project or an explicitly registered asset",
            ));
        }
        camera.source = canonical.to_string_lossy().into_owned();
    }
    if let Some(captions) = plan.captions.as_mut() {
        let canonical = canonical_plain_file(dir, &captions.words_path)
            .map_err(caption_io)?
            .ok_or_else(|| denied_caption("The caption transcript is not a plain local file."))?;
        if !canonical.starts_with(&root) {
            return Err(denied_caption(
                "caption transcript must stay inside this project",
            ));
        }
        captions.words_path = canonical.to_string_lossy().into_owned();
    }
    Ok(())
}

pub(super) fn webcam_path(plan: &record_core::EditPlan) -> Option<PathBuf> {
    plan.webcam
        .as_ref()
        .map(|camera| PathBuf::from(&camera.source))
}

fn webcam_io(_: record_recovery::ManifestError) -> CutError {
    denied_webcam("The webcam source could not be accessed.")
}

fn caption_io(_: record_recovery::ManifestError) -> CutError {
    denied_caption("The caption transcript could not be accessed.")
}

fn denied_webcam(cause: &str) -> CutError {
    CutError::new(
        error_codes::INVALID_ARGS,
        "unsafe EditPlan webcam source",
        cause,
    )
    .with_suggested_action("Keep the EditPlan webcam source inside this project.")
}

fn denied_caption(cause: &str) -> CutError {
    CutError::new(
        error_codes::INVALID_ARGS,
        "unsafe EditPlan caption transcript",
        cause,
    )
    .with_suggested_action("Keep the EditPlan caption transcript inside this project.")
}
#[cfg(test)]
#[path = "plan_inputs_tests.rs"]
pub(super) mod tests;
