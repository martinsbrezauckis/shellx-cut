//! Perception (captions and transcription) Doctor card builder.
//!
//! Combines the bounded Python runtime import probe with an offline, cheap
//! disk-readiness check for the currently selected speech model so `Ready` is
//! reported only when offline transcription actually has every required file.

use super::{
    doctor_stt_preference, fast_scan, import_check, missing_perception_card,
    perception_stt_readiness, prepared_stt_details, stt_preference, Card, CardStatus,
};
use cut_perception::ordinary_stt::{
    inspect_ordinary_stt, ordinary_model_for_selection, OrdinarySttDiskStatus, OrdinarySttFamily,
};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

pub(crate) const BASE_CAPABILITY_IMPORTS: &[&str] =
    &["onnx_asr", "onnxruntime", "numpy", "soundfile"];
pub(crate) const CANARY_CAPABILITY_IMPORTS: &[&str] = &["torch", "torchaudio"];
pub(crate) const WHISPER_CAPABILITY_IMPORTS: &[&str] =
    &["torch", "whisperx", "faster_whisper", "whisperx_vad_model"];

pub(crate) fn capability_probe_script(modules: &[&str]) -> String {
    fast_scan::python_module_probe_script(modules)
}

pub(crate) fn display_model_name(model: &str) -> &str {
    match model.trim() {
        "nemo-parakeet-tdt-0.6b-v3" => "Fast captions",
        "nemo-parakeet-tdt-0.6b-v2" => "Fast captions (previous version)",
        "nemo-canary-1b-v2" | "canary" | "canary-1b-v2" => "Smaller European languages",
        "whisperx-large-v3" => "Broad language coverage",
        _ => "Custom model",
    }
}

struct OrdinaryReadiness {
    ready: bool,
    runtime_ready: bool,
    model_ready: bool,
    engine: &'static str,
    tier: &'static str,
    status: CardStatus,
    hint: Option<String>,
    whisperx_importable: bool,
    size_hint: Option<&'static str>,
    missing_parts: Vec<&'static str>,
}

fn evaluate_ordinary_readiness(
    py_pool: &fast_scan::PythonScanPool,
    python: &Path,
    stt_model: &str,
    language: Option<&str>,
    onnx_ok: bool,
) -> OrdinaryReadiness {
    let disk: OrdinarySttDiskStatus = inspect_ordinary_stt(Some(stt_model));
    let label = display_model_name(stt_model);

    match &disk.family {
        OrdinarySttFamily::Parakeet { .. } | OrdinarySttFamily::CustomOnnx { .. } => {
            let whisper_ok = if onnx_ok {
                false
            } else {
                import_check(python, "whisperx", Duration::from_secs(15))
            };
            let runtime_ready = onnx_ok;
            let model_ready = disk.ready;
            let ready = runtime_ready && model_ready;
            let hint = if !runtime_ready {
                Some(
                    "Python is present but no speech-to-text engine imports (onnx-asr / \
                     whisperX) — the ffmpeg-based instruments work, but word-level \
                     transcription / captions do not. Choose Install captions to \
                     install the speech-to-text tools."
                        .to_string(),
                )
            } else if !model_ready {
                Some(format!(
                    "The speech model ({label}) is still to be downloaded for offline \
                     transcription. Choose Download model to fetch it."
                ))
            } else {
                None
            };
            let engine = if ready {
                if matches!(disk.family, OrdinarySttFamily::Parakeet { .. }) {
                    "onnx-asr (Parakeet-TDT)"
                } else {
                    "onnx-asr"
                }
            } else {
                "none"
            };
            OrdinaryReadiness {
                ready,
                runtime_ready,
                model_ready,
                engine,
                tier: if ready { "full" } else { "instruments-capable" },
                status: if ready {
                    CardStatus::Ok
                } else {
                    CardStatus::Degraded
                },
                hint,
                whisperx_importable: whisper_ok,
                size_hint: disk.size_hint,
                missing_parts: disk.missing_parts,
            }
        }
        OrdinarySttFamily::Canary { .. } => {
            let torch_mods = py_pool.probe_modules(
                python,
                CANARY_CAPABILITY_IMPORTS,
                false,
                Duration::from_secs(15),
            );
            let torch_ok = torch_mods.get("torch").copied().unwrap_or(false);
            let torchaudio_ok = torch_mods.get("torchaudio").copied().unwrap_or(false);
            let runtime_ready = onnx_ok && torch_ok && torchaudio_ok;
            let model_ready = disk.ready;
            let ready = runtime_ready && model_ready;
            let hint = if !runtime_ready {
                Some(
                    "Captions for smaller European languages need additional tools \
                     for word timing. Choose Install captions to set them up."
                        .to_string(),
                )
            } else if !disk.onnx_ready && !disk.aligner_ready {
                let size = disk.size_hint.unwrap_or("at least 1.2 GB");
                Some(format!(
                    "The speech model and word aligner for smaller European languages ({size}) \
                     are still to be downloaded for offline transcription. Choose Download model \
                     to fetch them."
                ))
            } else if !disk.aligner_ready {
                let size = disk.size_hint.unwrap_or("about 1.2 GB");
                Some(format!(
                    "The word aligner for smaller European languages ({size}) is still to be \
                     downloaded for offline transcription. Choose Download model to fetch it."
                ))
            } else if !disk.onnx_ready {
                Some(
                    "The speech model for smaller European languages is still to be downloaded for offline \
                     transcription. Choose Download model to fetch it."
                        .to_string(),
                )
            } else {
                None
            };
            OrdinaryReadiness {
                ready,
                runtime_ready,
                model_ready,
                engine: if ready {
                    "onnx-asr (Canary + MMS_FA)"
                } else {
                    "none"
                },
                tier: if ready { "full" } else { "instruments-capable" },
                status: if ready {
                    CardStatus::Ok
                } else {
                    CardStatus::Degraded
                },
                hint,
                whisperx_importable: false,
                size_hint: disk.size_hint,
                missing_parts: disk.missing_parts,
            }
        }
        OrdinarySttFamily::Whisper { model_name } => {
            let whisper_mods = py_pool.probe_modules(
                python,
                WHISPER_CAPABILITY_IMPORTS,
                false,
                Duration::from_secs(15),
            );
            let torch_ok = whisper_mods.get("torch").copied().unwrap_or(false);
            let whisperx_ok = whisper_mods.get("whisperx").copied().unwrap_or(false);
            let faster_whisper_ok = whisper_mods.get("faster_whisper").copied().unwrap_or(false);
            let vad_ok = whisper_mods
                .get("whisperx_vad_model")
                .copied()
                .unwrap_or(false);
            let runtime_ready = torch_ok && whisperx_ok && faster_whisper_ok && vad_ok;
            let language = cut_perception::whisper_aligner::selected_language(model_name, language);
            let aligner_ready = language.as_deref().is_some_and(|language| {
                cut_perception::whisper_aligner::is_ready(
                    cut_perception::ordinary_stt::default_model_root().as_deref(),
                    language,
                )
            });
            let model_ready = disk.ready && aligner_ready;
            let ready = runtime_ready && model_ready;
            let mut missing_parts = disk.missing_parts.clone();
            if language.is_none() {
                missing_parts.push("language");
            } else if !aligner_ready {
                missing_parts.push("word_aligner");
            }
            let hint = if !runtime_ready {
                Some(format!(
                    "{label} needs the full captions runtime (PyTorch, WhisperX, its voice detection model and faster-whisper) before it \
                     can transcribe. Choose Install captions to set it up."
                ))
            } else if language.is_none() {
                Some(if disk.ready {
                    "The speech model is ready. Automatic language detection needs an internet connection to download the detected language's word aligner during transcription. Offline readiness cannot be confirmed in advance.".to_string()
                } else {
                    "Download the speech model first. Automatic language detection then needs an internet connection to download the detected language's word aligner during transcription.".to_string()
                })
            } else if !aligner_ready {
                Some(format!(
                    "The word aligner for {} is still to be downloaded for offline transcription. Choose Download model to fetch it.",
                    language.as_deref().unwrap_or_default()
                ))
            } else if !disk.ready {
                Some(format!(
                    "The speech model ({label}) is still to be downloaded for offline \
                     transcription. Choose Download model to fetch it."
                ))
            } else {
                None
            };
            let engine = if !ready {
                "none"
            } else if whisperx_ok {
                "whisperX"
            } else {
                "faster-whisper"
            };
            OrdinaryReadiness {
                ready,
                runtime_ready,
                model_ready,
                engine,
                tier: if ready { "full" } else { "instruments-capable" },
                status: if ready {
                    CardStatus::Ok
                } else {
                    CardStatus::Degraded
                },
                hint,
                whisperx_importable: whisperx_ok,
                size_hint: disk.size_hint,
                missing_parts,
            }
        }
    }
}

/// Use the same selected-model runtime probe for model-only setup retries.
pub(crate) fn selected_runtime_ready(
    python: &Path,
    selection: &cut_perception::EffectiveSttSelection,
) -> bool {
    let pool = fast_scan::PythonScanPool::default();
    let modules = pool.probe_modules(
        python,
        BASE_CAPABILITY_IMPORTS,
        false,
        Duration::from_secs(15),
    );
    let onnx_ok = ["onnx_asr", "onnxruntime", "numpy", "soundfile"]
        .iter()
        .all(|m| modules.get(*m).copied().unwrap_or(false));
    let selected =
        ordinary_model_for_selection(selection.model.as_deref(), selection.language.as_deref());
    evaluate_ordinary_readiness(
        &pool,
        python,
        selected,
        selection.language.as_deref(),
        onnx_ok,
    )
    .runtime_ready
}

pub(super) fn perception_card_with_pool(py_pool: &fast_scan::PythonScanPool) -> Card {
    let stt_setting = cut_perception::read_stt_setting();
    let native_context = match cut_perception::native_runtime_context() {
        Ok(context) => context,
        Err(error) => {
            let (stt_model, stt_model_default, stt_language) =
                stt_preference(stt_setting.0, stt_setting.1);
            let hint = format!(
                "{} {}",
                error.message,
                error.suggested_action.as_deref().unwrap_or_default()
            );
            let mut card = missing_perception_card(
                json!(null),
                Some(true),
                &hint,
                stt_model,
                stt_model_default,
                stt_language,
            );
            card.details["installation"] = json!({
                "state": "damaged", "installation_id": "prepared-captions-runtime",
                "python": null, "version": null, "error": error,
            });
            card.details["stt_runtime_ready"] = json!(false);
            card.details["stt_model_ready"] = json!(false);
            return card;
        }
    };
    let selection = cut_perception::effective_stt_selection();
    let (mut stt_model, mut stt_model_default, mut stt_language) =
        doctor_stt_preference(native_context.is_some(), stt_setting, selection.clone());
    if native_context.is_none() {
        stt_model =
            ordinary_model_for_selection(selection.model.as_deref(), selection.language.as_deref())
                .to_string();
        stt_model_default = selection.model.is_none();
        stt_language = selection.language.clone();
    }
    let installation = cut_perception::captions_installation::inspect_captions_installation();
    if installation.state != cut_perception::captions_installation::InstallationState::Ready {
        let damaged =
            installation.state == cut_perception::captions_installation::InstallationState::Damaged;
        let hint = installation.error.as_ref().map(|error| {
            if native_context.is_some() {
                "The prepared captions tools cannot run. Cut did not change them. Reinstall ShellX Cut, or ask the provider of the prepared tools for a working copy, then try again.".to_string()
            } else {
                format!(
                    "Captions tools could not run: {}. {} Repair the captions tools in Settings > AI & transcription.",
                    error.message, error.cause
                )
            }
        }).unwrap_or_else(|| {
            "Captions and transcription are not installed yet. Core editing and render still work. Choose Install captions when you need transcripts, captions, or word-based cleanup.".into()
        });
        let mut card = missing_perception_card(
            json!(installation.python),
            Some(damaged),
            &hint,
            stt_model,
            stt_model_default,
            stt_language,
        );
        card.details["installation"] = json!(installation);
        card.details["stt_runtime_ready"] = json!(false);
        card.details["stt_model_ready"] = json!(false);
        return card;
    }

    let python = installation
        .python
        .clone()
        .expect("ready installation has a Python");
    let py_str = python.to_string_lossy().into_owned();
    let py_version = installation.version.clone();

    let mod_map = py_pool.probe_modules(
        &python,
        BASE_CAPABILITY_IMPORTS,
        native_context.is_some(),
        Duration::from_secs(15),
    );
    let onnx_ok = ["onnx_asr", "onnxruntime", "numpy", "soundfile"]
        .iter()
        .all(|m| mod_map.get(*m).copied().unwrap_or(false));

    if let Some(context) = native_context.as_ref() {
        let prepared_stt = cut_perception::prepared_stt_model(
            context,
            &stt_model,
            stt_model_default,
            stt_language.as_deref(),
        );
        let readiness = perception_stt_readiness(Some(&prepared_stt), onnx_ok, false);
        let model_ready = prepared_stt.is_ok();
        let hint = if onnx_ok {
            readiness.hint
        } else {
            readiness.hint.map(|hint| format!("{hint} Cut did not change the prepared tools. Reinstall ShellX Cut, or ask the provider of the prepared tools for a working copy, then try again."))
        };
        return Card {
            id: "perception".into(),
            kind: "perception".into(),
            status: readiness.status,
            source: None,
            version: py_version,
            hint,
            details: json!({
                "tier": readiness.tier,
                "installation": installation,
                "python": py_str,
                "stt_ready": readiness.ready,
                "stt_runtime_ready": onnx_ok,
                "stt_model_ready": model_ready,
                "stt_model_size_hint": Value::Null,
                "stt_model_missing": if model_ready { json!([]) } else { json!(["speech_model"]) },
                "stt_engine": readiness.engine,
                "onnx_asr_importable": onnx_ok,
                "whisperx_importable": false,
                "stt_model": stt_model,
                "stt_model_default": stt_model_default,
                "stt_language": stt_language,
                "prepared_stt": prepared_stt_details(Some(&prepared_stt)),
                "unlocks": {
                    "instruments-capable": "silence/scene/loudness instruments (ffmpeg-based)",
                    "full": "word-level transcription (Parakeet/Canary/Whisper), filler/silence-by-words, captions",
                    "prepared-stt-structurally-admitted": "selected Parakeet assets are structurally admitted; Doctor did not load the model or run inference"
                }
            }),
        };
    }

    // Ordinary install: require BOTH runtime imports AND on-disk model files for the active model.
    let active_model =
        ordinary_model_for_selection(selection.model.as_deref(), selection.language.as_deref());
    let readiness = evaluate_ordinary_readiness(
        py_pool,
        &python,
        active_model,
        selection.language.as_deref(),
        onnx_ok,
    );
    let online_transcription_ready = readiness.runtime_ready
        && matches!(
            &inspect_ordinary_stt(Some(active_model)).family,
            OrdinarySttFamily::Whisper { model_name }
                if cut_perception::whisper_aligner::selected_language(model_name, selection.language.as_deref()).is_none()
        )
        && inspect_ordinary_stt(Some(active_model)).ready;
    Card {
        id: "perception".into(),
        kind: "perception".into(),
        status: readiness.status,
        source: None,
        version: py_version,
        hint: readiness.hint,
        details: json!({
            "tier": readiness.tier,
            "installation": installation,
            "python": py_str,
            "stt_ready": readiness.ready,
            "stt_online_transcription_ready": online_transcription_ready,
            "stt_runtime_ready": readiness.runtime_ready,
            "stt_model_ready": readiness.model_ready,
            "stt_model_size_hint": readiness.size_hint,
            "stt_model_missing": readiness.missing_parts,
            "stt_engine": readiness.engine,
            "onnx_asr_importable": onnx_ok,
            "whisperx_importable": readiness.whisperx_importable,
            "stt_model": stt_model,
            "stt_model_default": stt_model_default,
            "stt_language": stt_language,
            "prepared_stt": Value::Null,
            "unlocks": {
                "instruments-capable": "silence/scene/loudness instruments (ffmpeg-based)",
                "full": "word-level transcription (Parakeet/Canary/Whisper), filler/silence-by-words, captions",
                "prepared-stt-structurally-admitted": "selected Parakeet assets are structurally admitted; Doctor did not load the model or run inference"
            }
        }),
    }
}
