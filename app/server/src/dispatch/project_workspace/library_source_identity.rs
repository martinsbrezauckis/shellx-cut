//! Compare project and Library source identities before a copy.

use super::*;

/// A missing recorded path cannot identify an unrelated selected file. Other
/// identity failures must be reported rather than treated as no match.
pub(super) fn same_source(a: &Path, b: &Path, asset_id: &str) -> Result<bool, CutError> {
    match a.canonicalize() {
        Ok(canonical) if canonical == b => return Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(source_identity_error(asset_id, error)),
        Ok(_) => {}
    }
    same_file::is_same_file(a, b).map_err(|error| source_identity_error(asset_id, error))
}

fn source_identity_error(asset_id: &str, error: std::io::Error) -> CutError {
    tracing::warn!(
        %asset_id,
        io_kind = ?error.kind(),
        native_code = ?error.raw_os_error(),
        "Library source identity check failed"
    );
    CutError::new(
        error_codes::CONFLICT,
        "Cannot identify this Library source",
        "Cut could not confirm whether the source matches project media.",
    )
    .with_suggested_action("Check access to both files, then try adding the source again.")
}
