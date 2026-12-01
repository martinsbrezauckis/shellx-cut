//! Compare the importable perception capabilities before replacing a runtime.
use cut_core::{error_codes, CutError};
use std::{collections::BTreeSet, path::Path, process::Command, time::Duration};

// Include every Doctor captions import plus direct optional perception and
// matte imports. The extra checks are conservative and do not reduce Doctor's
// capability definition. A failed probe is never treated as an empty set.
const EXTRA_IMPORTS: &[&str] = &[
    "filelock",
    "huggingface_hub",
    "PIL",
    "torchvision",
    "silero_vad",
    "transformers",
    "sentencepiece",
    "scenedetect",
    "cv2",
    "supervision",
    "mediapipe",
    "rapidocr_onnxruntime",
];
const PREFIX: &str = "__cut_import_probe:";

fn modules() -> Vec<&'static str> {
    use crate::doctor::perception_card::{
        BASE_CAPABILITY_IMPORTS, CANARY_CAPABILITY_IMPORTS, WHISPER_CAPABILITY_IMPORTS,
    };
    BASE_CAPABILITY_IMPORTS
        .iter()
        .chain(CANARY_CAPABILITY_IMPORTS)
        .chain(WHISPER_CAPABILITY_IMPORTS)
        .chain(EXTRA_IMPORTS)
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn problem(cause: String) -> CutError {
    CutError::new(
        error_codes::SIDECAR,
        "The replacement could not provide all existing perception tools.",
        cause,
    )
    .with_suggested_action("Keep using the existing tools and try Install captions again. If it keeps failing, check the setup details.")
}

pub(super) fn probe(python: &Path) -> Result<BTreeSet<String>, CutError> {
    probe_inner(python, true, &modules())
}

pub(super) fn probe_after_rollback(python: &Path) -> bool {
    let selection = cut_perception::effective_stt_selection();
    let required = selected_modules(&selection);
    probe_inner(python, false, &required)
        .is_ok_and(|modules| selected_imports_ready(&modules, &selection))
}

fn selected_modules(selection: &cut_perception::EffectiveSttSelection) -> Vec<&'static str> {
    use crate::doctor::perception_card::{
        BASE_CAPABILITY_IMPORTS, CANARY_CAPABILITY_IMPORTS, WHISPER_CAPABILITY_IMPORTS,
    };
    use cut_perception::ordinary_stt::{
        classify_stt_model, ordinary_model_for_selection, OrdinarySttFamily,
    };
    let selected =
        ordinary_model_for_selection(selection.model.as_deref(), selection.language.as_deref());
    match classify_stt_model(Some(selected)) {
        OrdinarySttFamily::Whisper { .. } => WHISPER_CAPABILITY_IMPORTS.to_vec(),
        OrdinarySttFamily::Canary { .. } => BASE_CAPABILITY_IMPORTS
            .iter()
            .chain(CANARY_CAPABILITY_IMPORTS)
            .copied()
            .collect(),
        _ => BASE_CAPABILITY_IMPORTS.to_vec(),
    }
}

fn selected_imports_ready(
    modules: &BTreeSet<String>,
    selection: &cut_perception::EffectiveSttSelection,
) -> bool {
    selected_modules(selection)
        .iter()
        .all(|name| modules.contains(*name))
}

fn probe_inner(
    python: &Path,
    cancellable: bool,
    modules: &[&str],
) -> Result<BTreeSet<String>, CutError> {
    // Reuse the exact import probe Doctor uses; require a complete, parseable
    // result rather than Doctor's compatibility fallback for minimal mocks.
    let code = crate::doctor::perception_card::capability_probe_script(modules);
    let mut command = Command::new(python);
    cut_perception::apply_python_command_policy(&mut command, false);
    command.args(["-c", &code]);
    let cancellation = if cancellable {
        super::SETUP_CANCELLATION.with(|slot| slot.borrow().clone())
    } else {
        None
    };
    let timeout = if cancellable { 90 } else { 15 };
    let control =
        cut_media::ffmpeg::OwnedProcessControl::bounded(Duration::from_secs(timeout), move || {
            cancellation.as_ref().is_some_and(|c| c.is_cancelled())
        });
    let output = cut_media::ffmpeg::run_owned_command(
        &mut command,
        &control,
        "check perception capabilities",
    )
    .map_err(|error| {
        problem(format!(
            "Capability check for {} failed: {error}",
            python.display()
        ))
    })?;
    if !output.status.success() {
        return Err(problem(format!(
            "Capability check for {} exited with {}",
            python.display(),
            output.status
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let map: std::collections::HashMap<String, bool> = text
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix(PREFIX)
                .and_then(|value| serde_json::from_str(value).ok())
        })
        .ok_or_else(|| {
            problem(format!(
                "Capability check for {} gave no complete result",
                python.display()
            ))
        })?;
    if modules.iter().any(|name| !map.contains_key(*name)) {
        return Err(problem(format!(
            "Capability check for {} gave an incomplete result",
            python.display()
        )));
    }
    Ok(modules
        .iter()
        .filter(|name| map.get(**name) == Some(&true))
        .map(|name| (*name).to_string())
        .collect())
}

#[cfg(test)]
mod selected_tests {
    use super::*;

    #[test]
    fn rollback_confirmation_requires_selected_model_imports() {
        let selection = |model: &str| cut_perception::EffectiveSttSelection {
            model: Some(model.into()),
            language: Some("en".into()),
        };
        let set = |names: &[&str]| {
            names
                .iter()
                .map(|name| (*name).to_string())
                .collect::<BTreeSet<_>>()
        };
        assert!(!selected_imports_ready(
            &set(&["numpy"]),
            &selection("nemo-parakeet-tdt-0.6b-v3")
        ));
        assert!(!selected_modules(&selection("nemo-parakeet-tdt-0.6b-v3"))
            .contains(&"whisperx_vad_model"));
        let base = ["onnx_asr", "onnxruntime", "numpy", "soundfile"];
        assert!(selected_imports_ready(
            &set(&base),
            &selection("nemo-parakeet-tdt-0.6b-v3")
        ));
        assert!(!selected_imports_ready(
            &set(&base),
            &selection("nemo-canary-1b-v2")
        ));
        assert!(selected_imports_ready(
            &set(&[
                "onnx_asr",
                "onnxruntime",
                "numpy",
                "soundfile",
                "torch",
                "torchaudio"
            ]),
            &selection("nemo-canary-1b-v2")
        ));
        assert!(!selected_imports_ready(
            &set(&["torch", "whisperx", "faster_whisper"]),
            &selection("whisperx-large-v3")
        ));
        assert!(selected_imports_ready(
            &set(&["torch", "whisperx", "faster_whisper", "whisperx_vad_model"]),
            &selection("whisperx-large-v3")
        ));
    }
}

pub(super) fn require_superset(
    old: &BTreeSet<String>,
    new: &BTreeSet<String>,
) -> Result<(), CutError> {
    let missing: Vec<_> = old.difference(new).cloned().collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(problem(format!(
            "The replacement is missing previously working imports: {}",
            missing.join(", ")
        )))
    }
}
