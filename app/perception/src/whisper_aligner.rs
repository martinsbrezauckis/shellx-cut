//! Offline manifest inspection of the selected WhisperX language aligner.

use crate::{caption_model_manifest, ordinary_stt::model_key_sha256};
use serde::Deserialize;
use std::path::{Component, Path};

#[derive(Deserialize)]
struct Inventory {
    language: String,
    files: Vec<InventoryFile>,
}

#[derive(Deserialize)]
struct InventoryFile {
    path: String,
    size: u64,
}

/// The language must be known before the language-specific aligner can be checked.
pub fn selected_language(model_name: &str, language: Option<&str>) -> Option<String> {
    let language = language
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_lowercase)
        .or_else(|| model_name.ends_with(".en").then(|| "en".to_string()))?;
    (language.len() <= 8 && language.bytes().all(|c| c.is_ascii_lowercase())).then_some(language)
}

/// Inspect only an app-owned directory selected by a hash of the language.
pub fn is_ready(model_root: Option<&Path>, language: &str) -> bool {
    let Some(language) = selected_language("", Some(language)) else {
        return false;
    };
    let Some(root) = model_root else {
        return false;
    };
    let dir = root
        .join("whisper-aligners")
        .join(model_key_sha256(&language));
    let manifest = caption_model_manifest::manifest();
    if let Some(entry) = manifest.torch_aligner.get(&language) {
        return caption_model_manifest::files_ready(&dir, &entry.files);
    }
    if let Some(entry) = manifest.whisper_aligner.get(&language) {
        let cached = dir
            .join(format!("models--{}", entry.repo.replace('/', "--")))
            .join("snapshots")
            .join(&entry.revision);
        return caption_model_manifest::files_ready(&dir, &entry.files)
            || caption_model_manifest::files_ready(&cached, &entry.files);
    }
    false
}

/// Inspect a bounded inventory recorded after a successful local model load.
pub(crate) fn inventory_dir_ready(dir: &Path, name: &str, expected: &str) -> bool {
    let manifest = dir.join(name);
    let Ok(meta) = std::fs::metadata(&manifest) else {
        return false;
    };
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return false;
    }
    let Ok(bytes) = std::fs::read(manifest) else {
        return false;
    };
    let Ok(inventory) = serde_json::from_slice::<Inventory>(&bytes) else {
        return false;
    };
    if inventory.language != expected || inventory.files.is_empty() || inventory.files.len() > 4096
    {
        return false;
    }
    let Ok(canonical_dir) = dir.canonicalize() else {
        return false;
    };
    inventory.files.iter().all(|file| {
        let path = Path::new(&file.path);
        if file.size == 0
            || path.as_os_str().is_empty()
            || !path
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        {
            return false;
        }
        let path = dir.join(path);
        path.canonicalize()
            .is_ok_and(|actual| actual.starts_with(&canonical_dir))
            && path
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.len() == file.size)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_aligner_rejects_a_short_inventory_record() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp
            .path()
            .join("whisper-aligners")
            .join(model_key_sha256("en"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("weights.bin"), b"weights").unwrap();
        std::fs::write(
            dir.join("inventory.json"),
            r#"{"language":"en","files":[{"path":"weights.bin","size":7}]}"#,
        )
        .unwrap();
        assert!(
            !is_ready(Some(tmp.path()), "en"),
            "published aligner requires its exact manifest, not an arbitrary receipt"
        );
    }

    #[test]
    fn published_aligner_requires_exact_length() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp
            .path()
            .join("whisper-aligners")
            .join(model_key_sha256("en"));
        std::fs::create_dir_all(&dir).unwrap();
        let file = &caption_model_manifest::manifest().torch_aligner["en"].files[0];
        let weights = std::fs::File::create(dir.join(&file.path)).unwrap();
        weights.set_len(file.size).unwrap();
        assert!(is_ready(Some(tmp.path()), "en"));
        weights.set_len(file.size - 1).unwrap();
        assert!(!is_ready(Some(tmp.path()), "en"));
    }

    #[test]
    fn inventory_rejects_missing_and_escaping_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp
            .path()
            .join("whisper-aligners")
            .join(model_key_sha256("en"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("weights.bin"), b"weights").unwrap();
        std::fs::write(
            dir.join("inventory.json"),
            r#"{"language":"en","files":[{"path":"weights.bin","size":7}]}"#,
        )
        .unwrap();
        assert!(inventory_dir_ready(&dir, "inventory.json", "en"));
        std::fs::remove_file(dir.join("weights.bin")).unwrap();
        assert!(!inventory_dir_ready(&dir, "inventory.json", "en"));
        std::fs::write(
            dir.join("inventory.json"),
            r#"{"language":"en","files":[{"path":"../outside","size":7}]}"#,
        )
        .unwrap();
        assert!(!inventory_dir_ready(&dir, "inventory.json", "en"));
        assert!(!is_ready(None, "en"));
        assert_eq!(selected_language("large-v3", None), None);
        assert_eq!(selected_language("small.en", None).as_deref(), Some("en"));
    }
}
