//! Shared, pinned publication facts for ordinary caption models.
//! Doctor compares lengths only; downloads are hash-verified by the sidecar.

use serde::Deserialize;
use std::{
    collections::HashMap,
    path::{Component, Path},
    sync::OnceLock,
};

#[derive(Debug, Deserialize)]
pub struct CaptionFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Deserialize)]
pub struct CaptionModel {
    pub repo: String,
    pub revision: String,
    pub files: Vec<CaptionFile>,
}

#[derive(Debug, Deserialize)]
pub struct FixedModel {
    pub url: String,
    pub files: Vec<CaptionFile>,
}

#[derive(Debug, Deserialize)]
pub struct CaptionModelManifest {
    pub version: u32,
    pub onnx: HashMap<String, CaptionModel>,
    pub whisper: HashMap<String, CaptionModel>,
    pub whisper_aligner: HashMap<String, CaptionModel>,
    pub torch_aligner: HashMap<String, FixedModel>,
    pub mms_fa: FixedModel,
    pub whisperx_vad: FixedModel,
}

pub fn manifest() -> &'static CaptionModelManifest {
    static DATA: OnceLock<CaptionModelManifest> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!("../py/caption_model_manifest.json"))
            .expect("bundled caption model manifest must be valid")
    })
}

pub fn whisper_model(name: &str) -> Option<&'static CaptionModel> {
    let key = match name {
        "large" => "large-v3",
        "turbo" => "large-v3-turbo",
        _ => name,
    };
    manifest().whisper.get(key)
}

pub fn files_ready(dir: &Path, files: &[CaptionFile]) -> bool {
    !files.is_empty()
        && files.iter().all(|file| {
            let relative = Path::new(&file.path);
            file.size > 0
                && !relative.as_os_str().is_empty()
                && relative
                    .components()
                    .all(|c| matches!(c, Component::Normal(_)))
                && std::fs::metadata(dir.join(relative))
                    .is_ok_and(|m| m.is_file() && m.len() == file.size)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_manifest_has_pins_and_complete_sha256_metadata() {
        use sha2::{Digest, Sha256};
        let digest = format!(
            "{:x}",
            Sha256::digest(include_bytes!("../py/caption_model_manifest.json"))
        );
        assert_eq!(
            digest,
            "e925eeb37bf2d9eb34fd53861424cdbe61685a91838d1990334c8e1d05078cee"
        );
        let m = manifest();
        assert_eq!(m.version, 1);
        assert_eq!(m.onnx.len(), 3);
        assert!(m.whisper.contains_key("large-v3"));
        for model in m
            .onnx
            .values()
            .chain(m.whisper.values())
            .chain(m.whisper_aligner.values())
        {
            assert!(model.repo.contains('/'));
            assert_eq!(model.revision.len(), 40);
            assert!(model.revision.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(!model.files.is_empty());
            for file in &model.files {
                assert!(file.size > 0);
                assert_eq!(file.sha256.len(), 64);
                assert!(file.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
                assert!(Path::new(&file.path)
                    .components()
                    .all(|c| matches!(c, Component::Normal(_))));
            }
        }
        assert_eq!(m.mms_fa.files[0].size, 1_262_047_414);
        assert_eq!(m.whisperx_vad.files[0].size, 17_719_103);
        assert_eq!(m.whisperx_vad.files[0].sha256.len(), 64);
        assert_eq!(m.torch_aligner.len(), 5);
        for model in m.torch_aligner.values() {
            assert!(model
                .url
                .starts_with("https://download.pytorch.org/torchaudio/models/"));
            assert_eq!(model.files.len(), 1);
            assert_eq!(model.files[0].sha256.len(), 64);
        }
    }
}
