//! Estimate storage needed for missing caption models and aligners.

use super::{
    default_hf_hub_cache_dir, default_model_root, default_torch_hub_dir, inspect_ordinary_stt_in,
    model_key_sha256, ordinary_model_for_selection, OrdinarySttFamily,
};
use crate::caption_model_manifest;
use std::path::{Path, PathBuf};

/// Filesystem targets of ordinary_speech_models.py. Publication moves staged
/// files, so never charge a second copy of the model on the same drive.
#[derive(Debug, Default)]
pub struct CaptionDownloadPlan {
    pub missing_bytes: u64,
    pub targets: Vec<(PathBuf, u64)>,
}

impl CaptionDownloadPlan {
    fn add(
        &mut self,
        parent: &Path,
        key: &str,
        files: &[caption_model_manifest::CaptionFile],
        hub: bool,
    ) {
        let dest = parent.join(key);
        let bytes = files
            .iter()
            .filter(|file| {
                !std::fs::metadata(dest.join(&file.path))
                    .is_ok_and(|meta| meta.is_file() && meta.len() == file.size)
            })
            .fold(0u64, |total, file| total.saturating_add(file.size));
        if bytes == 0 {
            return;
        }
        let stage = parent.join(format!(".{key}.staging"));
        self.missing_bytes = self.missing_bytes.saturating_add(bytes);
        self.targets.push((dest, bytes));
        if hub {
            // snapshot_download(local_dir=stage) puts its resume files here.
            // Global HF and torch snapshots are lookup sources, not destinations.
            self.targets
                .push((stage.join(".cache/huggingface/download"), bytes));
        }
        self.targets.push((stage, bytes));
    }
}

pub fn caption_download_plan(
    selected: Option<&str>,
    language: Option<&str>,
) -> Option<CaptionDownloadPlan> {
    caption_download_plan_in(
        selected,
        language,
        default_model_root().as_deref(),
        default_torch_hub_dir().as_deref(),
        default_hf_hub_cache_dir().as_deref(),
    )
}

pub fn missing_download_bytes(selected: Option<&str>, language: Option<&str>) -> Option<u64> {
    caption_download_plan(selected, language).map(|plan| plan.missing_bytes)
}

pub(super) fn caption_download_plan_in(
    selected: Option<&str>,
    language: Option<&str>,
    model_root: Option<&Path>,
    torch_hub_dir: Option<&Path>,
    hf_hub_cache: Option<&Path>,
) -> Option<CaptionDownloadPlan> {
    let root = model_root?;
    let selected = ordinary_model_for_selection(selected, language);
    let status = inspect_ordinary_stt_in(Some(selected), Some(root), torch_hub_dir, hf_hub_cache);
    let manifest = caption_model_manifest::manifest();
    let mut plan = CaptionDownloadPlan::default();
    match status.family {
        OrdinarySttFamily::Parakeet { model_id }
        | OrdinarySttFamily::CustomOnnx { model_id }
        | OrdinarySttFamily::Canary { model_id } => {
            if let Some(model) = manifest.onnx.get(&model_id) {
                plan.add(root, &model_key_sha256(&model_id), &model.files, true);
            }
            if !status.aligner_ready {
                plan.add(root, "mms-fa", &manifest.mms_fa.files, false);
            }
        }
        OrdinarySttFamily::Whisper { model_name } => {
            let model = caption_model_manifest::whisper_model(&model_name)?;
            if !status.ready {
                plan.add(
                    root,
                    &model_key_sha256(&format!("whisper:{model_name}")),
                    &model.files,
                    true,
                );
            }
            if let Some(language) = crate::whisper_aligner::selected_language(&model_name, language)
            {
                if !crate::whisper_aligner::is_ready(Some(root), &language) {
                    let parent = root.join("whisper-aligners");
                    let key = model_key_sha256(&language);
                    if let Some(entry) = manifest.torch_aligner.get(&language) {
                        plan.add(&parent, &key, &entry.files, false);
                    } else if let Some(entry) = manifest.whisper_aligner.get(&language) {
                        plan.add(&parent, &key, &entry.files, true);
                    }
                }
            }
        }
    }
    // Shared model storage must have room for the speech model AND aligner.
    plan.targets.push((root.to_owned(), plan.missing_bytes));
    Some(plan)
}
