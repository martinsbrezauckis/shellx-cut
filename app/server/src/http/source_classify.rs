//! The second media-type and private-state check for source streaming.

use super::{is_playable_media_kind, preview_color};

pub(super) fn classify_source_media(
    path: &std::path::Path,
    project_dir: &std::path::Path,
    recorded_path: &str,
    recorded_hash: &str,
    trusted_title: bool,
    verified_kind: Option<(String, Option<u8>)>,
    probe_binding: Option<String>,
) -> Result<crate::state::SourceMediaVerdict, String> {
    // The stream has already passed verified_asset_record. Keep the same
    // private-state boundary when rechecking the file before probing it.
    match crate::userdata::state_home_contains(path) {
        Ok(false) => {}
        Ok(true)
            if trusted_title
                || crate::library::project_blob_digest(path, recorded_hash).is_some()
                || (crate::screen_record::generated_source::is_project_take(
                    project_dir,
                    std::path::Path::new(recorded_path),
                    path,
                ) && crate::screen_record::generated_source::producer_origin_matches(path)) => {}
        _ => return Ok(crate::state::SourceMediaVerdict::Refused),
    }
    if let (Some((kind, limited_matrix)), Some(binding)) = (verified_kind, probe_binding) {
        if is_playable_media_kind(&kind)
            && cut_media::cache_trust::source_unchanged_for(path, &binding)
        {
            return Ok(crate::state::SourceMediaVerdict::Media {
                kind,
                limited_matrix,
            });
        }
    }
    match cut_media::probe_source(path) {
        Ok(probe) if is_playable_media_kind(&probe.kind) => {
            Ok(crate::state::SourceMediaVerdict::Media {
                kind: probe.kind,
                limited_matrix: preview_color::limited_matrix(&probe.raw),
            })
        }
        Ok(_) => Ok(crate::state::SourceMediaVerdict::Refused),
        Err(error) if error.code == cut_core::error_codes::TOOL_MISSING => Err(error.message),
        Err(_) => Ok(crate::state::SourceMediaVerdict::Refused),
    }
}
