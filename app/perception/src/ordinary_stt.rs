//! Offline disk-readiness inspection for ordinary installed-app STT models.
//!
//! Mirrors `py/ordinary_speech_models.py` and `py/instruments.py` so `system.doctor`
//! can verify cheaply and without touching the network whether the selected model
//! (and any companion aligner) is completely present on disk.

use crate::{caption_model_manifest, sidecar::appdata_sidecar_dir};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const DEFAULT_STT_MODEL: &str = "nemo-parakeet-tdt-0.6b-v3";
pub const CANARY_DEFAULT_MODEL: &str = "nemo-canary-1b-v2";
/// Known download size of `torchaudio.pipelines.MMS_FA` (`model.pt`, 1.18 GB).
pub const MMS_FA_SIZE_HINT: &str = "about 1.2 GB";
pub const CANARY_AND_ALIGNER_SIZE_HINT: &str = "at least 1.2 GB";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrdinarySttFamily {
    /// Parakeet-TDT v2/v3 via onnx-asr (`NemoConformerTdt`).
    Parakeet { model_id: String },
    /// Canary-1B-v2 via onnx-asr (`NemoConformerAED`) + torchaudio `MMS_FA` aligner.
    Canary { model_id: String },
    /// Whisper via whisperX / faster-whisper CTranslate2 model files.
    Whisper { model_name: String },
    /// Any other explicit onnx-asr model id.
    CustomOnnx { model_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrdinarySttDiskStatus {
    pub family: OrdinarySttFamily,
    pub ready: bool,
    pub onnx_ready: bool,
    pub aligner_ready: bool,
    pub missing_parts: Vec<&'static str>,
    pub size_hint: Option<&'static str>,
}

/// Mirror the implicit weak-language route in `instruments.py::instrument_words`.
pub fn ordinary_model_for_selection<'a>(model: Option<&'a str>, language: Option<&str>) -> &'a str {
    if let Some(model) = model.map(str::trim).filter(|model| !model.is_empty()) {
        return model;
    }
    if language
        .map(str::trim)
        .filter(|language| !language.is_empty())
        .is_some_and(|language| {
            crate::prepared_stt::PARAKEET_WEAK_LANGS
                .contains(&language.to_ascii_lowercase().as_str())
        })
    {
        CANARY_DEFAULT_MODEL
    } else {
        DEFAULT_STT_MODEL
    }
}

/// Classify a selected STT model string into its runtime family and canonical ID.
pub fn classify_stt_model(selected: Option<&str>) -> OrdinarySttFamily {
    let trimmed = selected
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_STT_MODEL);
    let lowered = trimmed.to_ascii_lowercase();
    if lowered.starts_with("whisperx-") || lowered.starts_with("whisper-") {
        let without_device = trimmed.split('@').next().unwrap_or(trimmed).trim();
        let name = without_device
            .get("whisperx-".len()..)
            .filter(|_| lowered.starts_with("whisperx-"))
            .or_else(|| {
                without_device
                    .get("whisper-".len()..)
                    .filter(|_| lowered.starts_with("whisper-"))
            })
            .unwrap_or(without_device)
            .trim();
        let model_name = if name.is_empty() { "large-v3" } else { name };
        return OrdinarySttFamily::Whisper {
            model_name: model_name.to_string(),
        };
    }
    if lowered == "canary"
        || lowered.starts_with("canary-")
        || lowered.starts_with("nemo-canary")
        || lowered.starts_with("canary@")
    {
        let without_device = trimmed.split('@').next().unwrap_or(trimmed).trim();
        let model_id = if matches!(
            without_device.to_ascii_lowercase().as_str(),
            "canary" | "canary-1b-v2"
        ) {
            CANARY_DEFAULT_MODEL
        } else {
            without_device
        };
        return OrdinarySttFamily::Canary {
            model_id: model_id.to_string(),
        };
    }
    if matches!(
        trimmed,
        "nemo-parakeet-tdt-0.6b-v2" | "nemo-parakeet-tdt-0.6b-v3"
    ) {
        return OrdinarySttFamily::Parakeet {
            model_id: trimmed.to_string(),
        };
    }
    OrdinarySttFamily::CustomOnnx {
        model_id: trimmed.to_string(),
    }
}

/// Deterministic directory leaf matching `ordinary_speech_models._model_key`.
pub fn model_key_sha256(key_input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(key_input.as_bytes());
    format!("{:x}", hasher.finalize())
}

pub fn default_model_root() -> Option<PathBuf> {
    appdata_sidecar_dir().map(|dir| dir.join("models"))
}

fn non_empty_env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn user_home_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        non_empty_env("USERPROFILE").or_else(|| non_empty_env("HOME"))
    } else {
        non_empty_env("HOME")
    }
}

/// Match `torch.hub.get_dir()`: `$TORCH_HOME/hub`, else `$XDG_CACHE_HOME/torch/hub`, else `~/.cache/torch/hub`.
pub fn default_torch_hub_dir() -> Option<PathBuf> {
    if let Some(torch_home) = non_empty_env("TORCH_HOME") {
        return Some(torch_home.join("hub"));
    }
    if let Some(xdg) = non_empty_env("XDG_CACHE_HOME") {
        return Some(xdg.join("torch").join("hub"));
    }
    user_home_dir().map(|home| home.join(".cache").join("torch").join("hub"))
}

/// Match `huggingface_hub` cache root: `$HF_HUB_CACHE`, else `$HF_HOME/hub`,
/// else `$XDG_CACHE_HOME/huggingface/hub`, else `~/.cache/huggingface/hub`.
pub fn default_hf_hub_cache_dir() -> Option<PathBuf> {
    if let Some(hub_cache) = non_empty_env("HF_HUB_CACHE") {
        return Some(hub_cache);
    }
    if let Some(hf_home) = non_empty_env("HF_HOME") {
        return Some(hf_home.join("hub"));
    }
    if let Some(xdg) = non_empty_env("XDG_CACHE_HOME") {
        return Some(xdg.join("huggingface").join("hub"));
    }
    user_home_dir().map(|home| home.join(".cache").join("huggingface").join("hub"))
}

fn published_onnx_ready(dir: &Path, model_id: &str) -> bool {
    match caption_model_manifest::manifest().onnx.get(model_id) {
        Some(model) => caption_model_manifest::files_ready(dir, &model.files),
        None => custom_onnx_dir_ready(dir, model_id),
    }
}

fn mms_fa_ready(dir: &Path) -> bool {
    caption_model_manifest::files_ready(dir, &caption_model_manifest::manifest().mms_fa.files)
}

fn custom_onnx_dir_ready(dir: &Path, model: &str) -> bool {
    crate::whisper_aligner::inventory_dir_ready(dir, ".cut-inventory.json", model)
}

fn whisper_dir_ready(dir: &Path, model: &str) -> bool {
    caption_model_manifest::whisper_model(model)
        .is_some_and(|entry| caption_model_manifest::files_ready(dir, &entry.files))
}

fn hf_hub_whisper_ready(hf_hub_cache: &Path, model_name: &str) -> bool {
    let Some(entry) = caption_model_manifest::whisper_model(model_name) else {
        return false;
    };
    let repo_dir = hf_hub_cache.join(format!("models--{}", entry.repo.replace('/', "--")));
    caption_model_manifest::files_ready(
        &repo_dir.join("snapshots").join(&entry.revision),
        &entry.files,
    )
}

/// Inspect ordinary on-disk readiness for the active STT model using process env defaults.
pub fn inspect_ordinary_stt(selected: Option<&str>) -> OrdinarySttDiskStatus {
    inspect_ordinary_stt_in(
        selected,
        default_model_root().as_deref(),
        default_torch_hub_dir().as_deref(),
        default_hf_hub_cache_dir().as_deref(),
    )
}

/// Inspect ordinary on-disk readiness over explicit roots (pure local stat, zero network).
pub fn inspect_ordinary_stt_in(
    selected: Option<&str>,
    model_root: Option<&Path>,
    torch_hub_dir: Option<&Path>,
    hf_hub_cache: Option<&Path>,
) -> OrdinarySttDiskStatus {
    let family = classify_stt_model(selected);
    match &family {
        OrdinarySttFamily::Parakeet { model_id } => {
            let onnx_ready = model_root.is_some_and(|root| {
                published_onnx_ready(&root.join(model_key_sha256(model_id)), model_id)
            });
            let missing_parts = if onnx_ready {
                Vec::new()
            } else {
                vec!["speech_model"]
            };
            OrdinarySttDiskStatus {
                family,
                ready: onnx_ready,
                onnx_ready,
                aligner_ready: true,
                missing_parts,
                size_hint: None,
            }
        }
        OrdinarySttFamily::Canary { model_id } => {
            let onnx_ready = model_root.is_some_and(|root| {
                published_onnx_ready(&root.join(model_key_sha256(model_id)), model_id)
            });
            let aligner_ready = model_root.is_some_and(|root| mms_fa_ready(&root.join("mms-fa")))
                || torch_hub_dir.is_some_and(|hub| mms_fa_ready(&hub.join("checkpoints")));
            let mut missing_parts = Vec::new();
            if !onnx_ready {
                missing_parts.push("speech_model");
            }
            if !aligner_ready {
                missing_parts.push("word_aligner");
            }
            let size_hint = match (onnx_ready, aligner_ready) {
                (true, false) => Some(MMS_FA_SIZE_HINT),
                (false, false) => Some(CANARY_AND_ALIGNER_SIZE_HINT),
                _ => None,
            };
            OrdinarySttDiskStatus {
                family,
                ready: onnx_ready && aligner_ready,
                onnx_ready,
                aligner_ready,
                missing_parts,
                size_hint,
            }
        }
        OrdinarySttFamily::Whisper { model_name } => {
            let key = model_key_sha256(&format!("whisper:{model_name}"));
            let ready = model_root
                .is_some_and(|root| whisper_dir_ready(&root.join(&key), model_name))
                || hf_hub_cache.is_some_and(|hub| hf_hub_whisper_ready(hub, model_name));
            let missing_parts = if ready {
                Vec::new()
            } else {
                vec!["speech_model"]
            };
            OrdinarySttDiskStatus {
                family,
                ready,
                onnx_ready: false,
                aligner_ready: true,
                missing_parts,
                size_hint: None,
            }
        }
        OrdinarySttFamily::CustomOnnx { model_id } => {
            let onnx_ready = model_root.is_some_and(|root| {
                custom_onnx_dir_ready(&root.join(model_key_sha256(model_id)), model_id)
            });
            let missing_parts = if onnx_ready {
                Vec::new()
            } else {
                vec!["speech_model"]
            };
            OrdinarySttDiskStatus {
                family,
                ready: onnx_ready,
                onnx_ready,
                aligner_ready: true,
                missing_parts,
                size_hint: None,
            }
        }
    }
}

/// Bytes the preparer must download for this selection. Existing exact-size
/// files are kept; wrong-size files need their full manifest size in staging.
pub fn missing_download_bytes(selected: Option<&str>, language: Option<&str>) -> Option<u64> {
    missing_download_bytes_in(
        selected,
        language,
        default_model_root().as_deref(),
        default_torch_hub_dir().as_deref(),
        default_hf_hub_cache_dir().as_deref(),
    )
}

fn missing_download_bytes_in(
    selected: Option<&str>,
    language: Option<&str>,
    model_root: Option<&Path>,
    torch_hub_dir: Option<&Path>,
    hf_hub_cache: Option<&Path>,
) -> Option<u64> {
    let root = model_root?;
    let selected = ordinary_model_for_selection(selected, language);
    let status = inspect_ordinary_stt_in(Some(selected), Some(root), torch_hub_dir, hf_hub_cache);
    let manifest = caption_model_manifest::manifest();
    let missing = |dir: &Path, files: &[caption_model_manifest::CaptionFile]| -> u64 {
        files
            .iter()
            .filter(|file| {
                !std::fs::metadata(dir.join(&file.path))
                    .is_ok_and(|meta| meta.is_file() && meta.len() == file.size)
            })
            .fold(0u64, |total, file| total.saturating_add(file.size))
    };
    let mut bytes = 0u64;
    match status.family {
        OrdinarySttFamily::Parakeet { model_id } | OrdinarySttFamily::CustomOnnx { model_id } => {
            if let Some(model) = manifest.onnx.get(&model_id) {
                bytes = missing(&root.join(model_key_sha256(&model_id)), &model.files);
            }
        }
        OrdinarySttFamily::Canary { model_id } => {
            if let Some(model) = manifest.onnx.get(&model_id) {
                bytes = missing(&root.join(model_key_sha256(&model_id)), &model.files);
            }
            if !status.aligner_ready {
                bytes = bytes.saturating_add(missing(&root.join("mms-fa"), &manifest.mms_fa.files));
            }
        }
        OrdinarySttFamily::Whisper { model_name } => {
            let model = caption_model_manifest::whisper_model(&model_name)?;
            if !status.ready {
                bytes = missing(
                    &root.join(model_key_sha256(&format!("whisper:{model_name}"))),
                    &model.files,
                );
            }
            if let Some(language) = crate::whisper_aligner::selected_language(&model_name, language)
            {
                if !crate::whisper_aligner::is_ready(Some(root), &language) {
                    let dir = root
                        .join("whisper-aligners")
                        .join(model_key_sha256(&language));
                    let files = manifest
                        .torch_aligner
                        .get(&language)
                        .map(|entry| &entry.files)
                        .or_else(|| {
                            manifest
                                .whisper_aligner
                                .get(&language)
                                .map(|entry| &entry.files)
                        })?;
                    bytes = bytes.saturating_add(missing(&dir, files));
                }
            }
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_bytes_match_only_files_the_preparer_will_download() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("models");
        let hub = tmp.path().join("torch/hub");
        let hf = tmp.path().join("hf/hub");
        let manifest = caption_model_manifest::manifest();
        let p = &manifest.onnx[DEFAULT_STT_MODEL];
        let dir = root.join(model_key_sha256(DEFAULT_STT_MODEL));
        std::fs::create_dir_all(&dir).unwrap();
        for file in &p.files {
            std::fs::File::create(dir.join(&file.path))
                .unwrap()
                .set_len(file.size)
                .unwrap();
        }
        assert_eq!(
            missing_download_bytes_in(None, None, Some(&root), Some(&hub), Some(&hf)),
            Some(0)
        );
        let vocab = p
            .files
            .iter()
            .find(|file| file.path == "vocab.txt")
            .unwrap();
        std::fs::File::create(dir.join("vocab.txt"))
            .unwrap()
            .set_len(vocab.size - 1)
            .unwrap();
        assert_eq!(
            missing_download_bytes_in(None, None, Some(&root), Some(&hub), Some(&hf)),
            Some(vocab.size)
        );
        let canary = &manifest.onnx[CANARY_DEFAULT_MODEL];
        let canary_bytes = canary.files.iter().map(|f| f.size).sum::<u64>();
        let expected = canary_bytes + manifest.mms_fa.files[0].size;
        assert_eq!(
            missing_download_bytes_in(None, Some("lv"), Some(&root), Some(&hub), Some(&hf)),
            Some(expected)
        );
        let checkpoints = hub.join("checkpoints");
        std::fs::create_dir_all(&checkpoints).unwrap();
        let mms = &manifest.mms_fa.files[0];
        std::fs::File::create(checkpoints.join(&mms.path))
            .unwrap()
            .set_len(mms.size)
            .unwrap();
        assert_eq!(
            missing_download_bytes_in(None, Some("lv"), Some(&root), Some(&hub), Some(&hf)),
            Some(canary_bytes)
        );
        let speech = caption_model_manifest::whisper_model("large-v3").unwrap();
        let speech_bytes: u64 = speech.files.iter().map(|f| f.size).sum();
        assert_eq!(
            missing_download_bytes_in(
                Some("whisperx-large-v3"),
                None,
                Some(&root),
                Some(&hub),
                Some(&hf)
            ),
            Some(speech_bytes)
        );
        let aligner_bytes: u64 = manifest.torch_aligner["en"]
            .files
            .iter()
            .map(|f| f.size)
            .sum();
        assert_eq!(
            missing_download_bytes_in(
                Some("whisperx-large-v3"),
                Some("en"),
                Some(&root),
                Some(&hub),
                Some(&hf)
            ),
            Some(speech_bytes + aligner_bytes)
        );
        let snapshot = hf
            .join(format!("models--{}", speech.repo.replace('/', "--")))
            .join("snapshots")
            .join(&speech.revision);
        std::fs::create_dir_all(&snapshot).unwrap();
        for file in &speech.files {
            std::fs::File::create(snapshot.join(&file.path))
                .unwrap()
                .set_len(file.size)
                .unwrap();
        }
        assert_eq!(
            missing_download_bytes_in(
                Some("whisperx-large-v3"),
                Some("en"),
                Some(&root),
                Some(&hub),
                Some(&hf)
            ),
            Some(aligner_bytes)
        );
    }

    fn write_files(dir: &Path, names: &[&str]) {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.to_string_lossy();
        let manifest = caption_model_manifest::manifest();
        let files = if path.contains("mms-fa") || path.contains("checkpoints") {
            &manifest.mms_fa.files
        } else if path.contains("faster-whisper-large-v3")
            || path.contains(&model_key_sha256("whisper:large-v3"))
        {
            &manifest.whisper["large-v3"].files
        } else if path.contains(&model_key_sha256("whisper:small")) {
            &manifest.whisper["small"].files
        } else if path.contains(&model_key_sha256(CANARY_DEFAULT_MODEL)) {
            &manifest.onnx[CANARY_DEFAULT_MODEL].files
        } else {
            &manifest.onnx[DEFAULT_STT_MODEL].files
        };
        for name in names {
            let size = files
                .iter()
                .find(|file| file.path == *name)
                .map_or(5, |file| file.size);
            std::fs::File::create(dir.join(name))
                .unwrap()
                .set_len(size)
                .unwrap();
        }
    }

    #[test]
    fn custom_canary_uses_its_successful_load_inventory() {
        let tmp = tempfile::tempdir().unwrap();
        let model = "nemo-canary-personal";
        let dir = tmp.path().join(model_key_sha256(model));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("custom.onnx"), b"custom").unwrap();
        std::fs::write(
            dir.join(".cut-inventory.json"),
            format!(r#"{{"language":"{model}","files":[{{"path":"custom.onnx","size":6}}]}}"#),
        )
        .unwrap();
        write_files(&tmp.path().join("mms-fa"), &["model.pt"]);
        assert!(inspect_ordinary_stt_in(Some(model), Some(tmp.path()), None, None).ready);
    }

    #[test]
    fn published_parakeet_requires_exact_file_lengths() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(model_key_sha256(DEFAULT_STT_MODEL));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, size) in [
            ("config.json", 97),
            ("vocab.txt", 93_939),
            ("encoder-model.onnx", 41_770_866),
            ("encoder-model.onnx.data", 2_435_420_160),
            ("decoder_joint-model.onnx", 72_520_893),
        ] {
            std::fs::File::create(dir.join(name))
                .unwrap()
                .set_len(size)
                .unwrap();
        }
        assert!(inspect_ordinary_stt_in(None, Some(tmp.path()), None, None).ready);
        let weights = std::fs::OpenOptions::new()
            .write(true)
            .open(dir.join("encoder-model.onnx.data"))
            .unwrap();
        weights.set_len(2_435_420_159).unwrap();
        assert!(
            !inspect_ordinary_stt_in(None, Some(tmp.path()), None, None).ready,
            "one byte short is not complete"
        );
        weights.set_len(2_000_000_000).unwrap();
        assert!(
            !inspect_ordinary_stt_in(None, Some(tmp.path()), None, None).ready,
            "old threshold is not complete"
        );
    }

    #[test]
    fn truncated_companion_and_aligner_are_not_ready() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let parakeet = root.join(model_key_sha256(DEFAULT_STT_MODEL));
        write_files(
            &parakeet,
            &[
                "config.json",
                "vocab.txt",
                "encoder-model.onnx",
                "encoder-model.onnx.data",
                "decoder_joint-model.onnx",
            ],
        );
        std::fs::write(parakeet.join("encoder-model.onnx.data"), b"x").unwrap();
        assert!(
            !inspect_ordinary_stt_in(Some(DEFAULT_STT_MODEL), Some(root), None, None).ready,
            "truncated external weights must not be ready"
        );
        let canary = root.join(model_key_sha256(CANARY_DEFAULT_MODEL));
        write_files(
            &canary,
            &[
                "config.json",
                "vocab.txt",
                "encoder-model.onnx",
                "encoder-model.onnx.data",
                "decoder-model.onnx",
            ],
        );
        write_files(&root.join("mms-fa"), &["model.pt"]);
        std::fs::write(root.join("mms-fa/model.pt"), b"x").unwrap();
        assert!(
            !inspect_ordinary_stt_in(Some(CANARY_DEFAULT_MODEL), Some(root), None, None)
                .aligner_ready,
            "truncated aligner must not be ready"
        );
        let custom = root.join(model_key_sha256("owner/custom"));
        write_files(&custom, &["config.json", "encoder.onnx"]);
        assert!(
            !inspect_ordinary_stt_in(Some("owner/custom"), Some(root), None, None).ready,
            "custom model without a verified inventory must not be ready"
        );
    }

    #[test]
    fn classifies_all_supported_model_families_and_aliases() {
        assert_eq!(
            classify_stt_model(None),
            OrdinarySttFamily::Parakeet {
                model_id: DEFAULT_STT_MODEL.into()
            }
        );
        assert_eq!(
            classify_stt_model(Some("canary@cpu")),
            OrdinarySttFamily::Canary {
                model_id: CANARY_DEFAULT_MODEL.into()
            }
        );
        assert_eq!(
            classify_stt_model(Some("whisperx-large-v3@cuda")),
            OrdinarySttFamily::Whisper {
                model_name: "large-v3".into()
            }
        );
        assert_eq!(
            classify_stt_model(Some("owner/custom-onnx")),
            OrdinarySttFamily::CustomOnnx {
                model_id: "owner/custom-onnx".into()
            }
        );
    }

    #[test]
    fn parakeet_requires_nonempty_published_files_and_ignores_staging() {
        let tmp = tempfile::tempdir().unwrap();
        let models = tmp.path().join("models");
        let key = model_key_sha256(DEFAULT_STT_MODEL);
        // Only staging present (failed download) -> not ready.
        write_files(
            &models.join(format!(".{key}.staging")),
            &[
                "config.json",
                "vocab.txt",
                "encoder-model.onnx",
                "decoder_joint-model.onnx",
            ],
        );
        assert!(!inspect_ordinary_stt_in(None, Some(&models), None, None).ready);

        // Empty encoder file -> not ready.
        let final_dir = models.join(&key);
        write_files(
            &final_dir,
            &["config.json", "vocab.txt", "decoder_joint-model.onnx"],
        );
        std::fs::write(final_dir.join("encoder-model.onnx"), b"").unwrap();
        assert!(!inspect_ordinary_stt_in(None, Some(&models), None, None).ready);

        // Complete non-empty files -> ready.
        write_files(
            &final_dir,
            &["encoder-model.onnx", "encoder-model.onnx.data"],
        );
        assert!(inspect_ordinary_stt_in(None, Some(&models), None, None).ready);
    }

    #[test]
    fn parakeet_external_encoder_data_is_required() {
        let tmp = tempfile::tempdir().unwrap();
        let models = tmp.path().join("models");
        let final_dir = models.join(model_key_sha256(DEFAULT_STT_MODEL));
        write_files(
            &final_dir,
            &[
                "config.json",
                "vocab.txt",
                "encoder-model.onnx",
                "encoder-model.onnx.data",
                "decoder_joint-model.onnx",
            ],
        );
        assert!(inspect_ordinary_stt_in(None, Some(&models), None, None).ready);
        std::fs::remove_file(final_dir.join("encoder-model.onnx.data")).unwrap();
        assert!(!inspect_ordinary_stt_in(None, Some(&models), None, None).ready);
    }

    #[test]
    fn canary_requires_both_onnx_and_mms_fa_aligner() {
        let tmp = tempfile::tempdir().unwrap();
        let models = tmp.path().join("models");
        let hub = tmp.path().join("torch_hub");
        let key = model_key_sha256(CANARY_DEFAULT_MODEL);
        write_files(
            &models.join(&key),
            &[
                "config.json",
                "vocab.txt",
                "encoder-model.onnx",
                "encoder-model.onnx.data",
                "decoder-model.onnx",
            ],
        );
        let missing_aligner =
            inspect_ordinary_stt_in(Some("nemo-canary-1b-v2"), Some(&models), Some(&hub), None);
        assert!(!missing_aligner.ready);
        assert!(missing_aligner.onnx_ready);
        assert!(!missing_aligner.aligner_ready);
        assert_eq!(missing_aligner.missing_parts, vec!["word_aligner"]);
        assert_eq!(missing_aligner.size_hint, Some(MMS_FA_SIZE_HINT));

        // Aligner in torch hub cache satisfies readiness too.
        write_files(&hub.join("checkpoints"), &["model.pt"]);
        let with_hub =
            inspect_ordinary_stt_in(Some("nemo-canary-1b-v2"), Some(&models), Some(&hub), None);
        assert!(with_hub.ready);
        assert!(with_hub.missing_parts.is_empty());

        // Or aligner in app-owned models/mms-fa.
        std::fs::remove_file(hub.join("checkpoints/model.pt")).unwrap();
        write_files(&models.join("mms-fa"), &["model.pt"]);
        let with_app_dir =
            inspect_ordinary_stt_in(Some("nemo-canary-1b-v2"), Some(&models), Some(&hub), None);
        assert!(with_app_dir.ready);
    }

    #[test]
    fn whisper_hub_cache_requires_the_pinned_snapshot() {
        let tmp = tempfile::tempdir().unwrap();
        let hf = tmp.path().join("hub");
        let repo = hf.join("models--Systran--faster-whisper-large-v3");
        write_files(
            &repo.join("snapshots/old"),
            &[
                "config.json",
                "model.bin",
                "tokenizer.json",
                "preprocessor_config.json",
                "vocabulary.json",
            ],
        );
        assert!(!inspect_ordinary_stt_in(Some("whisperx-large-v3"), None, None, Some(&hf)).ready);
        write_files(&repo.join("refs"), &["main"]);
        std::fs::write(repo.join("refs/main"), b"old").unwrap();
        assert!(!inspect_ordinary_stt_in(Some("whisperx-large-v3"), None, None, Some(&hf)).ready);
        let revision = &caption_model_manifest::whisper_model("large-v3")
            .unwrap()
            .revision;
        std::fs::rename(
            repo.join("snapshots/old"),
            repo.join("snapshots").join(revision),
        )
        .unwrap();
        assert!(inspect_ordinary_stt_in(Some("whisperx-large-v3"), None, None, Some(&hf)).ready);
    }

    #[test]
    fn whisper_recognizes_app_dir_and_hf_hub_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let models = tmp.path().join("models");
        let hf = tmp.path().join("hf_hub");
        assert!(
            !inspect_ordinary_stt_in(Some("whisperx-large-v3"), Some(&models), None, Some(&hf))
                .ready
        );

        // HF hub cache hit.
        let repo = hf.join("models--Systran--faster-whisper-large-v3");
        write_files(&repo.join("refs"), &["main"]);
        std::fs::write(repo.join("refs/main"), b"rev123\n").unwrap();
        let revision = &caption_model_manifest::whisper_model("large-v3")
            .unwrap()
            .revision;
        write_files(
            &repo.join("snapshots").join(revision),
            &[
                "config.json",
                "model.bin",
                "tokenizer.json",
                "preprocessor_config.json",
                "vocabulary.json",
            ],
        );
        assert!(
            inspect_ordinary_stt_in(Some("whisperx-large-v3"), Some(&models), None, Some(&hf))
                .ready
        );

        // App-owned directory hit.
        let key = model_key_sha256("whisper:small");
        write_files(
            &models.join(&key),
            &[
                "config.json",
                "model.bin",
                "tokenizer.json",
                "preprocessor_config.json",
                "vocabulary.txt",
            ],
        );
        assert!(
            inspect_ordinary_stt_in(Some("whisperx-small"), Some(&models), None, Some(&hf)).ready
        );
    }
}
