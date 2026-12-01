#![cfg(unix)]

use crate::doctor::{Card, CardStatus};
use crate::state::AppState;
use cut_core::Actor;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

async fn wait_for_marker(ready: impl Fn() -> bool) -> Duration {
    let started = Instant::now();
    while !ready() && started.elapsed() < Duration::from_secs(60) {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    started.elapsed()
}

fn run_in_clean_subprocess(exact_test: &str, env_var: &str) -> bool {
    if std::env::var_os(env_var).is_some() {
        return false;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", exact_test, "--nocapture"])
        .env(env_var, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "isolated captions readiness test failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    true
}

fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn find_card<'a>(cards: &'a [Card], id: &str) -> &'a Card {
    cards
        .iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("missing card {id}"))
}

fn write_model_fixture(dir: &Path, files: &[cut_perception::caption_model_manifest::CaptionFile]) {
    fs::create_dir_all(dir).unwrap();
    for file in files {
        let path = dir.join(&file.path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::File::create(path).unwrap().set_len(file.size).unwrap();
    }
}

fn test_actor() -> Actor {
    Actor {
        kind: cut_core::ActorKind::Human,
        name: "tester".into(),
        via: "test".into(),
        request: None,
    }
}

struct FakePerceptionEnv {
    sidecar_data_dir: PathBuf,
    torch_home: PathBuf,
    hf_home: PathBuf,
    fail_model_flag: PathBuf,
    fail_full_flag: PathBuf,
    fail_vad_flag: PathBuf,
    forbid_uv_flag: PathBuf,
}

impl FakePerceptionEnv {
    fn setup(root: &Path) -> Self {
        let bin = root.join("bin");
        let data = root.join("data");
        let home = root.join("home");
        let sidecar_src = root.join("sidecar_src");
        let torch_home = root.join("torch_home");
        let hf_home = root.join("hf_home");
        let fail_model_flag = root.join("fail_model_download");
        let fail_full_flag = root.join("fail_full_imports");
        let fail_vad_flag = root.join("fail_vad_model");
        let forbid_uv_flag = root.join("forbid_uv");
        let sidecar_data_dir = if cfg!(target_os = "macos") {
            home.join("Library/Application Support/ShellX Cut/perception")
        } else {
            data.join("shellx-cut/perception")
        };

        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&sidecar_src).unwrap();
        fs::create_dir_all(&torch_home).unwrap();
        fs::create_dir_all(&hf_home).unwrap();

        fs::write(sidecar_src.join("requirements.txt"), "onnx-asr\n").unwrap();
        fs::write(
            sidecar_src.join("requirements-full.txt"),
            "torch\ntorchaudio\nwhisperx\n",
        )
        .unwrap();
        fs::write(sidecar_src.join("ordinary_speech_models.py"), "# stub\n").unwrap();
        fs::write(sidecar_src.join("instruments.py"), "# stub\n").unwrap();

        let ffmpeg = bin.join("ffmpeg");
        let ffprobe = bin.join("ffprobe");
        fs::write(
            &ffmpeg,
            "#!/bin/sh\ncase \" $* \" in\n *\" -version \"*) echo 'ffmpeg version 8.0.1-fixture'; exit 0;;\n *\" -filters \"*) printf 'Filters:\\n .. ass\\n .. vidstabdetect\\n .. zscale\\n'; exit 0;;\n *\" -encoders \"*) printf 'Encoders:\\n V..... libx265\\n'; exit 0;;\nesac\nexit 0\n",
        )
        .unwrap();
        fs::set_permissions(&ffmpeg, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(
            &ffprobe,
            "#!/bin/sh\necho 'ffprobe version 8.0.1-fixture'\n",
        )
        .unwrap();
        fs::set_permissions(&ffprobe, fs::Permissions::from_mode(0o755)).unwrap();

        let managed_py = root.join("managed-python");
        let python_script = format!(
            r#"#!/usr/bin/env python3
import hashlib
import json
import os
import pathlib
import sys
import time

manifest = json.loads(r'''{manifest_json}''')
def model_fixture(directory, files):
    directory.mkdir(parents=True, exist_ok=True)
    for item in files:
        path = directory / item["path"]
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("wb") as stream:
            stream.truncate(item["size"])

args = sys.argv[1:]
if "--version" in args:
    print("Python 3.12.16")
    sys.exit(0)

while args and args[0] in ("-E", "-s", "-B"):
    args = args[1:]

if len(args) >= 2 and args[0] == "-c":
    code = args[1]
    if "shellx-cut-onnx-asr-import-ok" in code:
        print("shellx-cut-onnx-asr-import-ok")
        sys.exit(0)
    if "shellx-cut-full-perception-import-ok" in code:
        if pathlib.Path("{fail_full_flag}").exists():
            sys.stderr.write("optional extras unavailable\n")
            sys.exit(1)
        print("shellx-cut-full-perception-import-ok")
        sys.exit(0)
    if "shellx-cut-whisperx-version:" in code:
        print("shellx-cut-whisperx-version:3.4.5")
        sys.exit(0)
    if "shellx-cut-whisperx-vad-ok" in code:
        if "expected = None" not in code and (pathlib.Path(sys.argv[0]).parent.parent / 'fixture-new-runtime').exists():
            with pathlib.Path("{vad_hash_checks}").open('a') as counts:
                counts.write('hash\n')
        if not pathlib.Path("{fail_vad_flag}").exists():
            print("shellx-cut-whisperx-vad-ok")
            sys.exit(0)
        sys.exit(1)
    if "__cut_capabilities:" in code:
        if pathlib.Path("{fail_capabilities_probe}").exists():
            print('incomplete result')
            sys.exit(0)
        new_runtime = (pathlib.Path(sys.argv[0]).parent.parent / 'fixture-new-runtime').exists()
        if not new_runtime and pathlib.Path("{fail_after_swap}").exists() and pathlib.Path("{stage_probe_seen}").exists():
            pathlib.Path("{old_reprobe_seen}").touch()
        names = ["onnx_asr", "onnxruntime", "numpy", "soundfile", "filelock", "huggingface_hub", "PIL", "torch", "torchaudio", "torchvision", "whisperx", "faster_whisper", "silero_vad", "transformers", "sentencepiece", "scenedetect", "cv2", "supervision", "mediapipe", "rapidocr_onnxruntime", "whisperx_vad_model"]
        res = {{name: True for name in names}}
        if not new_runtime and pathlib.Path("{fail_full_flag}.torch").exists():
            res["torch"] = res["torchaudio"] = False
        if new_runtime and pathlib.Path("{fail_new_capabilities}").exists():
            res["cv2"] = res["scenedetect"] = res["rapidocr_onnxruntime"] = False
        print("__cut_capabilities:" + json.dumps(res))
        sys.exit(0)
    if "__cut_import_probe:" in code:
        if 'filelock' in code and pathlib.Path("{fail_capabilities_probe}").exists():
            print('incomplete result')
            sys.exit(0)
        new_runtime = (pathlib.Path(sys.argv[0]).parent.parent / 'fixture-new-runtime').exists()
        if pathlib.Path("{fail_after_swap}").exists():
            if new_runtime:
                pathlib.Path("{stage_probe_seen}").touch()
            elif pathlib.Path("{stage_probe_seen}").exists():
                pathlib.Path("{old_reprobe_seen}").touch()
        torch_ready = new_runtime or not pathlib.Path("{fail_full_flag}.torch").exists()
        onnx_ready = not pathlib.Path("{fail_full_flag}.onnx").exists()
        if new_runtime and pathlib.Path("{fail_after_swap}").exists() and '.captions-repair-' not in sys.argv[0]:
            onnx_ready = False
        extras_ready = not (new_runtime and pathlib.Path("{fail_new_capabilities}").exists())
        res = {{"onnx_asr":onnx_ready,"onnxruntime":onnx_ready,"numpy":True,"soundfile":True,"PIL":True,"torch":torch_ready,"torchaudio":torch_ready,"whisperx":True,"faster_whisper":True,"whisperx_vad_model":not pathlib.Path("{fail_vad_flag}").exists(),"cv2":extras_ready,"scenedetect":extras_ready,"rapidocr_onnxruntime":extras_ready}}
        for name in ['filelock', 'huggingface_hub', 'torchvision', 'silero_vad', 'transformers', 'sentencepiece', 'supervision', 'mediapipe']:
            res[name] = True
        if pathlib.Path("{numpy_only_after_rollback}").exists() and not new_runtime and pathlib.Path("{stage_probe_seen}").exists():
            res = {{name: name == 'numpy' for name in res}}
        print('__cut_import_probe:' + json.dumps(res))
        sys.exit(0)
    sys.exit(0)

if args and args[0].endswith("ordinary_speech_models.py"):
    if "--verify-whisperx-vad" in args:
        if pathlib.Path("{bad_vad_integrity}").exists() and not (pathlib.Path(sys.argv[0]).parent.parent / 'fixture-new-runtime').exists():
            print(json.dumps({{"voice_detector_verified": False}}))
            sys.exit(0)
        if pathlib.Path("{fail_vad_check}").exists():
            sys.stderr.write('voice detector could not be checked\n')
            sys.exit(2)
        print(json.dumps({{"voice_detector_verified": True}}))
        sys.exit(0)
    if pathlib.Path("{pause_flag}").exists():
        pathlib.Path("{started_flag}").touch()
        for _ in range(500):
            if pathlib.Path("{release_flag}").exists():
                break
            time.sleep(0.02)
        else:
            sys.exit(4)
    if pathlib.Path("{fail_flag}").exists():
        sys.stderr.write("huggingface_hub.errors.LocalEntryNotFoundError: Got: ConnectError: [Errno 11001] getaddrinfo failed\n")
        sys.exit(1)
    if "--prepare-whisper-aligner" in args:
        model_root = pathlib.Path(args[args.index("--root") + 1])
        language = args[args.index("--language") + 1]
        final = model_root / "whisper-aligners" / hashlib.sha256(language.encode("utf-8")).hexdigest()
        entry = manifest["torch_aligner"].get(language) or manifest["whisper_aligner"][language]
        model_fixture(final, entry["files"])
        print(json.dumps({{"aligner": language, "prepared": True}}))
        sys.exit(0)
    if "--prepare-aligner" in args:
        model_root = None
        i = 1
        while i < len(args):
            if args[i] == "--root" and i + 1 < len(args):
                model_root = pathlib.Path(args[i + 1])
                i += 2
            else:
                i += 1
        if not model_root:
            sys.exit(2)
        stage = model_root / ".mms-fa.staging"
        final = model_root / "mms-fa"
        stage.mkdir(parents=True, exist_ok=True)
        model_fixture(stage, manifest["mms_fa"]["files"])
        if final.exists():
            import shutil
            shutil.rmtree(final)
        os.replace(stage, final)
        print(json.dumps({{"model": "mms-fa", "root": str(final), "prepared": True}}))
        sys.exit(0)
    prepare_whisper = "--prepare-whisper" in args
    model = None
    model_root = None
    i = 1
    while i < len(args):
        if args[i] == "--model" and i + 1 < len(args):
            model = args[i + 1]
            i += 2
        elif args[i] == "--root" and i + 1 < len(args):
            model_root = pathlib.Path(args[i + 1])
            i += 2
        else:
            i += 1
    if not model or not model_root:
        sys.exit(2)
    hash_input = f"whisper:{{model}}" if prepare_whisper else model
    key = hashlib.sha256(hash_input.encode("utf-8")).hexdigest()
    stage = model_root / f".{{key}}.staging"
    final = model_root / key
    stage.mkdir(parents=True, exist_ok=True)
    if prepare_whisper:
        model_fixture(stage, manifest["whisper"][model]["files"])
    else:
        model_fixture(stage, manifest["onnx"][model]["files"])
    if final.exists():
        import shutil
        shutil.rmtree(final)
    os.replace(stage, final)
    print(json.dumps({{"model": model, "root": str(final), "prepared": True}}))
    sys.exit(0)

if args and args[0].endswith("instruments.py"):
    req = json.loads(sys.stdin.read())
    selected = (os.environ.get("SHELLX_CUT_STT_MODEL") or "nemo-parakeet-tdt-0.6b-v3").strip()
    key = hashlib.sha256(selected.encode("utf-8")).hexdigest()
    model_dir = pathlib.Path("{sidecar_data_dir}") / "models" / key
    if not (model_dir / "encoder-model.onnx").is_file():
        sys.stderr.write("selected model missing on disk for offline transcription\n")
        sys.exit(1)
    out = {{
        "schema": "shellx-cut/perception/1",
        "asset_hash": req["asset_hash"],
        "source_path": req["media_path"],
        "instruments_run": ["words"],
        "words": {{
            "asset": req["asset_id"],
            "model": f"parakeet-tdt/{{selected}}@onnx",
            "language": "en",
            "words": [{{"idx": 0, "word": "hello", "start_ms": 0, "end_ms": 300, "confidence": 0.99}}],
        }},
    }}
    print(json.dumps(out))
    sys.exit(0)

sys.exit(0)
"#,
            manifest_json = include_str!("../../../perception/py/caption_model_manifest.json"),
            fail_flag = fail_model_flag.display(),
            pause_flag = root.join("pause_model").display(),
            started_flag = root.join("model_started").display(),
            release_flag = root.join("release_model").display(),
            fail_full_flag = fail_full_flag.display(),
            fail_new_capabilities = root.join("fail_new_capabilities").display(),
            fail_capabilities_probe = root.join("fail_capabilities_probe").display(),
            fail_after_swap = root.join("fail_after_swap").display(),
            stage_probe_seen = root.join("stage_probe_seen").display(),
            old_reprobe_seen = root.join("old_reprobe_seen").display(),
            fail_vad_flag = fail_vad_flag.display(),
            numpy_only_after_rollback = root.join("numpy_only_after_rollback").display(),
            bad_vad_integrity = root.join("bad_vad_integrity").display(),
            fail_vad_check = root.join("fail_vad_check").display(),
            vad_hash_checks = root.join("vad_hash_checks").display(),
            sidecar_data_dir = sidecar_data_dir.display(),
        );
        fs::write(&managed_py, python_script).unwrap();
        fs::set_permissions(&managed_py, fs::Permissions::from_mode(0o755)).unwrap();

        let uv = bin.join("uv");
        let uv_script = format!(
            r#"#!/bin/sh
set -eu
if [ -e "{forbid_uv_flag}" ]; then echo 'unexpected installer invocation' >&2; exit 42; fi
case "${{1:-}}" in
  --version)
    echo "uv 0.13.9 (fixture)"
    exit 0
    ;;
  python)
    if [ "${{2:-}}" = "find" ]; then
      echo "{managed_py}"
      exit 0
    fi
    exit 0
    ;;
  venv)
    echo "$2" > "{venv_created}"
    if [ -e "{pause_venv}" ]; then
      touch "{venv_started}"
      while [ ! -e "{release_venv}" ]; do sleep 0.05; done
    fi
    mkdir -p "$2/bin"
    echo 'home = fixture' > "$2/pyvenv.cfg"
    touch "$2/fixture-new-runtime"
    cp "{managed_py}" "$2/bin/python"
    chmod 755 "$2/bin/python"
    exit 0
    ;;
  pip)
    if [ -e "{fail_runtime_setup}" ] && [ "${{2:-}}" = "install" ]; then echo 'fixture install failed' >&2; exit 42; fi
    case " $* " in *" install "*) rm -f "{fail_vad_flag}";; esac
    if [ "${{2:-}}" = "freeze" ]; then
      echo "onnx-asr==0.12.0"
      echo "onnxruntime==1.32.0"
      echo "numpy==2.5.5"
      echo "soundfile==0.14.0"
    fi
    exit 0
    ;;
esac
exit 0
"#,
            managed_py = managed_py.display(),
            venv_created = root.join("venv_created").display(),
            fail_runtime_setup = root.join("fail_runtime_setup").display(),
            pause_venv = root.join("pause_venv").display(),
            venv_started = root.join("venv_started").display(),
            release_venv = root.join("release_venv").display(),
            fail_vad_flag = fail_vad_flag.display(),
            forbid_uv_flag = forbid_uv_flag.display(),
        );
        fs::write(&uv, uv_script).unwrap();
        fs::set_permissions(&uv, fs::Permissions::from_mode(0o755)).unwrap();

        cut_media::toolpath::set_test_ffmpeg_candidates(vec![ffmpeg.clone()]);
        std::env::set_var("PATH", format!("{}:/usr/bin:/bin", bin.display()));
        std::env::set_var("XDG_DATA_HOME", &data);
        std::env::set_var("HOME", &home);
        std::env::set_var("SHELLX_CUT_HOME", &home);
        std::env::set_var("SHELLX_CUT_FFMPEG", &ffmpeg);
        std::env::set_var("SHELLX_CUT_FFPROBE", &ffprobe);
        std::env::set_var("SHELLX_CUT_SIDECAR_DIR", &sidecar_src);
        std::env::set_var("SHELLX_CUT_UV", &uv);
        std::env::set_var("TORCH_HOME", &torch_home);
        std::env::set_var("HF_HOME", &hf_home);
        std::env::remove_var("HF_HUB_CACHE");
        std::env::remove_var("XDG_CACHE_HOME");
        std::env::remove_var("SHELLX_CUT_PYTHON");
        std::env::remove_var(cut_native_runtime_context::CONTEXT_ENV);

        Self {
            sidecar_data_dir,
            torch_home,
            hf_home,
            fail_model_flag,
            fail_full_flag,
            fail_vad_flag,
            forbid_uv_flag,
        }
    }

    fn write_parakeet_files(&self, model: &str) {
        let dir = self.sidecar_data_dir.join("models").join(sha256_hex(model));
        write_model_fixture(
            &dir,
            &cut_perception::caption_model_manifest::manifest().onnx[model].files,
        );
    }

    fn write_canary_onnx_files(&self, model: &str) {
        let dir = self.sidecar_data_dir.join("models").join(sha256_hex(model));
        write_model_fixture(
            &dir,
            &cut_perception::caption_model_manifest::manifest().onnx[model].files,
        );
    }

    fn write_mms_fa_file(&self) {
        let dir = self.sidecar_data_dir.join("models").join("mms-fa");
        write_model_fixture(
            &dir,
            &cut_perception::caption_model_manifest::manifest()
                .mms_fa
                .files,
        );
    }

    fn write_whisper_aligner(&self, language: &str) {
        let dir = self
            .sidecar_data_dir
            .join("models/whisper-aligners")
            .join(sha256_hex(language));
        let manifest = cut_perception::caption_model_manifest::manifest();
        let files = manifest
            .torch_aligner
            .get(language)
            .map(|entry| &entry.files)
            .or_else(|| {
                manifest
                    .whisper_aligner
                    .get(language)
                    .map(|entry| &entry.files)
            })
            .unwrap();
        write_model_fixture(&dir, files);
    }

    fn write_whisper_files(&self, whisper_name: &str) {
        let dir = self
            .sidecar_data_dir
            .join("models")
            .join(sha256_hex(&format!("whisper:{whisper_name}")));
        write_model_fixture(
            &dir,
            &cut_perception::caption_model_manifest::whisper_model(whisper_name)
                .unwrap()
                .files,
        );
    }
}

async fn run_setup_job(state: &AppState) -> Value {
    run_setup_job_with_warm_model(state, true).await
}

async fn run_setup_job_with_warm_model(state: &AppState, warm_model: bool) -> Value {
    run_setup_job_as(state, warm_model, test_actor()).await
}

async fn run_setup_job_as(state: &AppState, warm_model: bool, actor: Actor) -> Value {
    let resp = crate::dispatch::dispatch(
        state,
        "system.setup_perception",
        json!({"warm_model": warm_model}),
        actor,
    )
    .await;
    assert!(
        resp.ok,
        "system.setup_perception failed to start: {:?}",
        resp.error
    );
    let job_id = resp.result.unwrap()["job_id"].as_str().unwrap().to_string();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(60) {
        let status = crate::dispatch::dispatch(
            state,
            "jobs.status",
            json!({"job_id": job_id}),
            test_actor(),
        )
        .await;
        let rec = status.result.unwrap();
        let st = rec["state"].as_str().unwrap();
        if st == "done" || st == "failed" {
            return rec;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "setup_perception job {job_id} timed out after {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn model_download_failure_leaves_captions_card_not_ready_and_retry_prepares_offline_transcription(
) {
    if run_in_clean_subprocess(
        "doctor::captions_installation_tests::model_readiness::model_download_failure_leaves_captions_card_not_ready_and_retry_prepares_offline_transcription",
        "SHELLX_CUT_TEST_MODEL_FAIL_SUBPROC",
    ) {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    fs::write(&env.fail_model_flag, b"1").unwrap();

    let state = AppState::new();
    let job = run_setup_job(&state).await;
    assert_eq!(
        job["state"], "done",
        "setup job should finish with warnings: {job}"
    );
    assert_eq!(job["completion"], "done_with_warnings", "{job}");
    assert_eq!(job["result"]["model_warmed"], false, "{job}");
    assert!(job["result"]["model_warm_error"].is_object(), "{job}");

    let report = state.doctor_rescan().await;
    let perception = find_card(&report.cards, "perception");
    assert_ne!(
        perception.status,
        CardStatus::Ok,
        "captions card must NOT report Ready when model download failed: {perception:?}"
    );
    assert_eq!(perception.status, CardStatus::Degraded, "{perception:?}");
    assert_eq!(perception.details["stt_ready"], false, "{perception:?}");
    assert_eq!(
        perception.details["stt_model_ready"], false,
        "{perception:?}"
    );
    let hint = perception
        .hint
        .as_deref()
        .unwrap_or_default()
        .to_lowercase();
    assert!(
        hint.contains("download"),
        "card hint must explain the model is still to be downloaded: {hint}"
    );

    // Retry once network recovers -> model downloads, card turns Ready, offline stand-in transcribes.
    fs::remove_file(&env.fail_model_flag).unwrap();
    let retry_job = run_setup_job(&state).await;
    assert_eq!(retry_job["state"], "done", "{retry_job}");
    assert_eq!(retry_job["completion"], "success", "{retry_job}");
    assert_eq!(retry_job["result"]["model_warmed"], true, "{retry_job}");

    let report_after = state.doctor_rescan().await;
    let perception_after = find_card(&report_after.cards, "perception");
    assert_eq!(
        perception_after.status,
        CardStatus::Ok,
        "{perception_after:?}"
    );
    assert_eq!(
        perception_after.details["stt_ready"], true,
        "{perception_after:?}"
    );
    assert_eq!(
        perception_after.details["stt_model_ready"], true,
        "{perception_after:?}"
    );

    let media = tmp.path().join("clip.wav");
    fs::write(&media, b"fake-wav").unwrap();
    let receipts = tmp.path().join("receipts");
    fs::create_dir_all(&receipts).unwrap();
    let transcript = cut_perception::transcribe(&media, &receipts, "a1", "sha256:test", None)
        .expect("prepared model must transcribe in offline stand-in");
    assert_eq!(transcript.words.len(), 1);
    assert_eq!(transcript.words[0].word, "hello");
}

#[tokio::test]
async fn per_model_offline_readiness_for_parakeet_canary_and_whisper() {
    if run_in_clean_subprocess(
        "doctor::captions_installation_tests::model_readiness::per_model_offline_readiness_for_parakeet_canary_and_whisper",
        "SHELLX_CUT_TEST_PER_MODEL_SUBPROC",
    ) {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    // Install runtime (without downloading any model yet by dropping venv python + install marker).
    let venv_bin = env.sidecar_data_dir.join(".venv/bin");
    fs::create_dir_all(&venv_bin).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv_bin.join("python")).unwrap();
    fs::set_permissions(venv_bin.join("python"), fs::Permissions::from_mode(0o755)).unwrap();
    cut_perception::captions_installation::remember_captions_installation(
        &env.sidecar_data_dir,
        "3.12.16",
    )
    .unwrap();

    let state = AppState::new();
    // 1. Default Parakeet v3 without model files -> Degraded / stt_ready false.
    let rep = state.doctor_rescan().await;
    let p = find_card(&rep.cards, "perception");
    assert_eq!(p.status, CardStatus::Degraded, "{p:?}");
    assert_eq!(p.details["stt_ready"], false);

    // Prepare Parakeet v3 files -> Ok / stt_ready true.
    env.write_parakeet_files("nemo-parakeet-tdt-0.6b-v3");
    let rep = state.doctor_rescan().await;
    let p = find_card(&rep.cards, "perception");
    assert_eq!(p.status, CardStatus::Ok, "{p:?}");
    assert_eq!(p.details["stt_ready"], true);

    // 2. Switch to Canary -> missing Canary ONNX & MMS_FA -> Degraded.
    let set_canary = crate::dispatch::dispatch(
        &state,
        "system.set_stt_model",
        json!({"model": "nemo-canary-1b-v2"}),
        test_actor(),
    )
    .await;
    assert!(set_canary.ok, "{:?}", set_canary.error);
    let rep = state.doctor_rescan().await;
    let p = find_card(&rep.cards, "perception");
    assert_eq!(p.status, CardStatus::Degraded, "{p:?}");
    assert_eq!(p.details["stt_ready"], false);

    // Canary ONNX alone without MMS_FA aligner -> MUST remain Degraded and name aligner size!
    env.write_canary_onnx_files("nemo-canary-1b-v2");
    let rep = state.doctor_rescan().await;
    let p = find_card(&rep.cards, "perception");
    assert_eq!(
        p.status,
        CardStatus::Degraded,
        "Canary without MMS_FA aligner must not be Ready: {p:?}"
    );
    assert_eq!(p.details["stt_ready"], false);
    let canary_hint = p.hint.as_deref().unwrap_or_default().to_lowercase();
    assert!(
        canary_hint.contains("aligner") && canary_hint.contains("1.2 gb"),
        "expected aligner + size hint, got: {canary_hint}"
    );

    // Add MMS_FA -> Canary is now Ready!
    env.write_mms_fa_file();
    let rep = state.doctor_rescan().await;
    let p = find_card(&rep.cards, "perception");
    assert_eq!(p.status, CardStatus::Ok, "{p:?}");
    assert_eq!(p.details["stt_ready"], true);

    // 3. Switch to Whisper large-v3 -> missing Whisper files -> Degraded.
    let set_whisper = crate::dispatch::dispatch(
        &state,
        "system.set_stt_model",
        json!({"model": "whisperx-large-v3"}),
        test_actor(),
    )
    .await;
    assert!(set_whisper.ok, "{:?}", set_whisper.error);
    let rep = state.doctor_rescan().await;
    let p = find_card(&rep.cards, "perception");
    assert_eq!(
        p.status,
        CardStatus::Degraded,
        "Whisper without model files must not be Ready: {p:?}"
    );
    assert_eq!(p.details["stt_ready"], false);

    // A complete speech model cannot identify an automatic-language aligner.
    env.write_whisper_files("large-v3");
    let rep = state.doctor_rescan().await;
    let p = find_card(&rep.cards, "perception");
    assert_eq!(p.status, CardStatus::Degraded, "{p:?}");
    cut_perception::write_stt_setting(Some("whisperx-large-v3"), Some("en")).unwrap();
    env.write_whisper_aligner("en");
    let rep = state.doctor_rescan().await;
    let p = find_card(&rep.cards, "perception");
    assert_eq!(p.status, CardStatus::Ok, "{p:?}");
    assert_eq!(p.details["stt_ready"], true);

    let _ = (&env.torch_home, &env.hf_home);
}

#[tokio::test]
async fn whisper_needs_a_known_language_and_a_prepared_aligner() {
    if run_in_clean_subprocess(
        "doctor::captions_installation_tests::model_readiness::whisper_needs_a_known_language_and_a_prepared_aligner",
        "SHELLX_CUT_TEST_WHISPER_ALIGNER_SUBPROC",
    ) {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv_bin = env.sidecar_data_dir.join(".venv/bin");
    fs::create_dir_all(&venv_bin).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv_bin.join("python")).unwrap();
    fs::set_permissions(venv_bin.join("python"), fs::Permissions::from_mode(0o755)).unwrap();
    cut_perception::captions_installation::remember_captions_installation(
        &env.sidecar_data_dir,
        "3.12.16",
    )
    .unwrap();
    env.write_whisper_files("large-v3");
    cut_perception::write_stt_setting(Some("whisperx-large-v3"), None).unwrap();
    let state = AppState::new();
    let report = state.doctor_rescan().await;
    let card = find_card(&report.cards, "perception");
    assert_ne!(card.status, CardStatus::Ok, "unknown language: {card:?}");
    assert!(card
        .hint
        .as_deref()
        .unwrap_or_default()
        .to_lowercase()
        .contains("language"));

    cut_perception::write_stt_setting(Some("whisperx-large-v3"), Some("en")).unwrap();
    let report = state.doctor_rescan().await;
    let card = find_card(&report.cards, "perception");
    assert_ne!(card.status, CardStatus::Ok, "aligner missing: {card:?}");
    assert!(card
        .hint
        .as_deref()
        .unwrap_or_default()
        .to_lowercase()
        .contains("aligner"));

    let job = run_setup_job(&state).await;
    assert_eq!(job["result"]["model_warmed"], true, "{job}");
    let report = state.doctor_rescan().await;
    let card = find_card(&report.cards, "perception");
    assert_eq!(card.status, CardStatus::Ok, "{card:?}");
    fs::write(&env.fail_vad_flag, b"missing").unwrap();
    let report = state.doctor_rescan().await;
    let card = find_card(&report.cards, "perception");
    assert_ne!(
        card.status,
        CardStatus::Ok,
        "missing WhisperX VAD: {card:?}"
    );
    let job = run_setup_job(&state).await;
    assert_eq!(job["result"]["model_warmed"], true, "{job}");
    assert!(
        !env.fail_vad_flag.exists(),
        "retry must repair the VAD package"
    );
    let report = state.doctor_rescan().await;
    assert_eq!(
        find_card(&report.cards, "perception").status,
        CardStatus::Ok
    );
}

#[tokio::test]
async fn base_runtime_retries_missing_parakeet_without_reinstalling_optional_tools() {
    if run_in_clean_subprocess(
        "doctor::captions_installation_tests::model_readiness::base_runtime_retries_missing_parakeet_without_reinstalling_optional_tools",
        "SHELLX_CUT_TEST_BASE_RETRY_SUBPROC",
    ) {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv_bin = env.sidecar_data_dir.join(".venv/bin");
    fs::create_dir_all(&venv_bin).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv_bin.join("python")).unwrap();
    fs::set_permissions(venv_bin.join("python"), fs::Permissions::from_mode(0o755)).unwrap();
    cut_perception::captions_installation::remember_captions_installation(
        &env.sidecar_data_dir,
        "3.12.16",
    )
    .unwrap();
    fs::write(&env.fail_full_flag, b"1").unwrap();
    fs::write(&env.forbid_uv_flag, b"1").unwrap();
    let state = AppState::new();
    let job = run_setup_job(&state).await;
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["result"]["model_warmed"], true, "{job}");
    let report = state.doctor_rescan().await;
    assert_eq!(
        find_card(&report.cards, "perception").status,
        CardStatus::Ok
    );
}

#[tokio::test]
async fn default_weak_language_requires_the_canary_route_and_retry_prepares_it() {
    if run_in_clean_subprocess(
        "doctor::captions_installation_tests::model_readiness::default_weak_language_requires_the_canary_route_and_retry_prepares_it",
        "SHELLX_CUT_TEST_WEAK_LANGUAGE_SUBPROC",
    ) {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv_bin = env.sidecar_data_dir.join(".venv/bin");
    fs::create_dir_all(&venv_bin).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv_bin.join("python")).unwrap();
    fs::set_permissions(venv_bin.join("python"), fs::Permissions::from_mode(0o755)).unwrap();
    cut_perception::captions_installation::remember_captions_installation(
        &env.sidecar_data_dir,
        "3.12.16",
    )
    .unwrap();
    env.write_parakeet_files("nemo-parakeet-tdt-0.6b-v3");
    cut_perception::write_stt_setting(None, Some("lv")).unwrap();

    let state = AppState::new();
    let report = state.doctor_rescan().await;
    let card = find_card(&report.cards, "perception");
    assert_ne!(card.status, CardStatus::Ok, "Canary is missing: {card:?}");
    assert_eq!(card.details["stt_ready"], false);
    assert_eq!(
        card.details["stt_model"], "nemo-canary-1b-v2",
        "effective model: {card:?}"
    );

    let job = run_setup_job(&state).await;
    assert_eq!(job["result"]["model_warmed"], true, "{job}");
    let report = state.doctor_rescan().await;
    let card = find_card(&report.cards, "perception");
    assert_eq!(card.status, CardStatus::Ok, "{card:?}");
    assert_eq!(
        card.details["stt_model"], "nemo-canary-1b-v2",
        "effective model: {card:?}"
    );
    assert!(env
        .sidecar_data_dir
        .join("models/mms-fa/model.pt")
        .is_file());
    assert!(env
        .sidecar_data_dir
        .join("models")
        .join(sha256_hex("nemo-canary-1b-v2"))
        .join("encoder-model.onnx")
        .is_file());
}

#[tokio::test]
async fn automatic_language_still_downloads_the_whisper_speech_model() {
    if run_in_clean_subprocess(
        "doctor::captions_installation_tests::model_readiness::automatic_language_still_downloads_the_whisper_speech_model",
        "SHELLX_CUT_TEST_WHISPER_AUTO_SUBPROC",
    ) { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv_bin = env.sidecar_data_dir.join(".venv/bin");
    fs::create_dir_all(&venv_bin).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv_bin.join("python")).unwrap();
    fs::set_permissions(venv_bin.join("python"), fs::Permissions::from_mode(0o755)).unwrap();
    cut_perception::captions_installation::remember_captions_installation(
        &env.sidecar_data_dir,
        "3.12.16",
    )
    .unwrap();
    cut_perception::write_stt_setting(Some("whisperx-large-v3"), None).unwrap();
    let state = AppState::new();
    let job = run_setup_job(&state).await;
    let speech = env
        .sidecar_data_dir
        .join("models")
        .join(sha256_hex("whisper:large-v3"))
        .join("model.bin");
    assert!(
        speech.is_file(),
        "automatic language must still prepare the speech model: {job}"
    );
    let report = state.doctor_rescan().await;
    let card = find_card(&report.cards, "perception");
    assert_ne!(card.status, CardStatus::Ok);
    assert_eq!(card.details["stt_online_transcription_ready"], true);
    assert!(card
        .hint
        .as_deref()
        .unwrap_or_default()
        .contains("internet connection"));
}

#[tokio::test]
async fn changed_selection_during_model_download_reports_warning() {
    if run_in_clean_subprocess(
        "doctor::captions_installation_tests::model_readiness::changed_selection_during_model_download_reports_warning",
        "SHELLX_CUT_TEST_MODEL_RACE_SUBPROC",
    ) { return; }
    changed_selection_race(false, false).await;
}

#[tokio::test]
async fn changed_selection_to_ready_model_reports_warning() {
    if run_in_clean_subprocess(
        "doctor::captions_installation_tests::model_readiness::changed_selection_to_ready_model_reports_warning",
        "SHELLX_CUT_TEST_READY_MODEL_RACE_SUBPROC",
    ) { return; }
    changed_selection_race(true, false).await;
}

#[tokio::test]
async fn changed_selection_to_missing_runtime_still_finishes_with_model_names() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::changed_selection_to_missing_runtime_still_finishes_with_model_names", "SHELLX_CUT_TEST_MISSING_RUNTIME_RACE") { return; }
    changed_selection_race(false, true).await;
}

async fn changed_selection_race(new_model_ready: bool, missing_runtime: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv_bin = env.sidecar_data_dir.join(".venv/bin");
    fs::create_dir_all(&venv_bin).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv_bin.join("python")).unwrap();
    fs::set_permissions(venv_bin.join("python"), fs::Permissions::from_mode(0o755)).unwrap();
    cut_perception::captions_installation::remember_captions_installation(
        &env.sidecar_data_dir,
        "3.12.16",
    )
    .unwrap();
    if new_model_ready {
        env.write_canary_onnx_files("nemo-canary-1b-v2");
        env.write_mms_fa_file();
    }
    fs::write(tmp.path().join("pause_model"), b"1").unwrap();
    let state = AppState::new();
    let job_state = state.clone();
    let job = tokio::spawn(async move { run_setup_job(&job_state).await });
    let elapsed = wait_for_marker(|| tmp.path().join("model_started").is_file()).await;
    assert!(
        tmp.path().join("model_started").is_file(),
        "model_started not found after {elapsed:?}"
    );
    cut_perception::write_stt_setting(Some("nemo-canary-1b-v2"), None).unwrap();
    if missing_runtime {
        fs::write(env.fail_full_flag.with_extension("torch"), b"1").unwrap();
    }
    fs::write(tmp.path().join("release_model"), b"1").unwrap();
    let job = job.await.unwrap();
    assert_eq!(
        job["completion"], "done_with_warnings",
        "changed selection: {job}"
    );
    assert_eq!(
        job["result"]["prepared_model"], "nemo-parakeet-tdt-0.6b-v3",
        "{job}"
    );
    assert_eq!(job["result"]["current_model"], "nemo-canary-1b-v2", "{job}");
    assert!(job["result"]["warnings"]
        .to_string()
        .contains("nemo-parakeet-tdt-0.6b-v3"));
    assert_eq!(
        job["result"]["perception_ok_after"], new_model_ready,
        "{job}"
    );
}

#[tokio::test]
async fn changed_selection_to_online_whisper_needs_no_download() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::changed_selection_to_online_whisper_needs_no_download", "SHELLX_CUT_TEST_AUTO_READY_RACE") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let bin = env.sidecar_data_dir.join(".venv/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(tmp.path().join("managed-python"), bin.join("python")).unwrap();
    fs::set_permissions(bin.join("python"), fs::Permissions::from_mode(0o755)).unwrap();
    cut_perception::captions_installation::remember_captions_installation(
        &env.sidecar_data_dir,
        "3.12.16",
    )
    .unwrap();
    env.write_whisper_files("large-v3");
    fs::write(tmp.path().join("pause_model"), b"1").unwrap();
    let state = AppState::new();
    let job_state = state.clone();
    let job = tokio::spawn(async move { run_setup_job(&job_state).await });
    let elapsed = wait_for_marker(|| tmp.path().join("model_started").is_file()).await;
    assert!(
        tmp.path().join("model_started").is_file(),
        "model_started not found after {elapsed:?}"
    );
    cut_perception::write_stt_setting(Some("whisperx-large-v3"), None).unwrap();
    fs::write(tmp.path().join("release_model"), b"1").unwrap();
    let job = job.await.unwrap();
    assert_eq!(job["completion"], "done_with_warnings", "{job}");
    assert_eq!(
        job["result"]["prepared_model"], "nemo-parakeet-tdt-0.6b-v3",
        "{job}"
    );
    assert_eq!(job["result"]["current_model"], "whisperx-large-v3", "{job}");
    assert!(
        !job["result"]["warnings"]
            .to_string()
            .to_lowercase()
            .contains("download"),
        "{job}"
    );
}

#[tokio::test]
async fn model_only_retry_checks_missing_manifest_bytes_not_full_install_floor() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::model_only_retry_checks_missing_manifest_bytes_not_full_install_floor", "SHELLX_CUT_TEST_MODEL_ONLY_DISK") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let bin = env.sidecar_data_dir.join(".venv/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(tmp.path().join("managed-python"), bin.join("python")).unwrap();
    fs::set_permissions(bin.join("python"), fs::Permissions::from_mode(0o755)).unwrap();
    env.write_parakeet_files("nemo-parakeet-tdt-0.6b-v3");
    let model = env
        .sidecar_data_dir
        .join("models")
        .join(sha256_hex("nemo-parakeet-tdt-0.6b-v3"));
    fs::remove_file(model.join("vocab.txt")).unwrap();
    fs::write(&env.forbid_uv_flag, b"1").unwrap();
    let low: crate::doctor::setup_disk::TestFreeProbe =
        std::sync::Arc::new(|_| Some(200 * 1024 * 1024));
    crate::doctor::setup_disk::TEST_FREE_PROBE.with(|slot| *slot.borrow_mut() = Some(low));
    let state = AppState::new();
    let refused = crate::dispatch::dispatch(
        &state,
        "system.setup_perception",
        json!({"warm_model":true}),
        test_actor(),
    )
    .await;
    assert_eq!(
        refused.error.unwrap().code,
        cut_core::error_codes::NOT_ENOUGH_SPACE
    );
    let probe: crate::doctor::setup_disk::TestFreeProbe =
        std::sync::Arc::new(|_| Some(300 * 1024 * 1024));
    crate::doctor::setup_disk::TEST_FREE_PROBE.with(|slot| *slot.borrow_mut() = Some(probe));
    let job = run_setup_job(&state).await;
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["result"]["model_warmed"], true, "{job}");
}

#[tokio::test]
async fn unrecorded_working_runtime_is_reused_for_model_download() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::unrecorded_working_runtime_is_reused_for_model_download", "SHELLX_CUT_TEST_UNRECORDED_RUNTIME") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let bin = env.sidecar_data_dir.join(".venv/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(tmp.path().join("managed-python"), bin.join("python")).unwrap();
    fs::set_permissions(bin.join("python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(env.sidecar_data_dir.join(".venv/keep-me"), b"original").unwrap();
    fs::write(&env.forbid_uv_flag, b"1").unwrap();
    let job = run_setup_job(&AppState::new()).await;
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["result"]["model_warmed"], true, "{job}");
    assert_eq!(
        fs::read(env.sidecar_data_dir.join(".venv/keep-me")).unwrap(),
        b"original"
    );
    assert!(env
        .sidecar_data_dir
        .join("captions-installed.json")
        .is_file());
}

#[tokio::test]
async fn unrecorded_automatic_whisper_runtime_is_recorded_after_speech_model_prepared() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::unrecorded_automatic_whisper_runtime_is_recorded_after_speech_model_prepared", "SHELLX_CUT_TEST_WHISPER_AUTO_RECORD") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(venv.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv.join("bin/python")).unwrap();
    fs::set_permissions(venv.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(venv.join("marker"), b"untouched").unwrap();
    cut_perception::write_stt_setting(Some("whisperx-large-v3"), None).unwrap();
    fs::write(&env.forbid_uv_flag, b"1").unwrap();
    let job = run_setup_job(&AppState::new()).await;
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["completion"], "done_with_warnings", "{job}");
    assert_eq!(fs::read(venv.join("marker")).unwrap(), b"untouched");
    assert!(
        env.sidecar_data_dir
            .join("captions-installed.json")
            .is_file(),
        "{job}"
    );
}

#[tokio::test]
async fn unrecorded_whisper_runtime_is_reused_even_if_unrelated_extras_are_missing() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::unrecorded_whisper_runtime_is_reused_even_if_unrelated_extras_are_missing", "SHELLX_CUT_TEST_WHISPER_PARTIAL_RUNTIME") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(venv.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv.join("bin/python")).unwrap();
    fs::set_permissions(venv.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(venv.join("marker"), b"untouched").unwrap();
    cut_perception::write_stt_setting(Some("whisperx-large-v3"), Some("en")).unwrap();
    fs::write(&env.fail_full_flag, b"1").unwrap();
    fs::write(&env.forbid_uv_flag, b"1").unwrap();
    let job = run_setup_job(&AppState::new()).await;
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["result"]["model_warmed"], true, "{job}");
    assert_eq!(fs::read(venv.join("marker")).unwrap(), b"untouched");
    assert!(env
        .sidecar_data_dir
        .join("captions-installed.json")
        .is_file());
}

#[tokio::test]
async fn unrecorded_doctor_selected_external_python_is_reused() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::unrecorded_doctor_selected_external_python_is_reused", "SHELLX_CUT_TEST_EXTERNAL_RUNTIME") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    std::env::set_var("SHELLX_CUT_PYTHON", tmp.path().join("managed-python"));
    fs::write(&env.forbid_uv_flag, b"1").unwrap();
    let job = run_setup_job(&AppState::new()).await;
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["result"]["model_warmed"], true, "{job}");
    assert_eq!(
        job["result"]["venv_python"],
        tmp.path().join("managed-python").to_string_lossy().as_ref(),
        "{job}"
    );
    assert!(!env.sidecar_data_dir.join(".venv").exists());
    assert!(env
        .sidecar_data_dir
        .join("captions-installed.json")
        .is_file());
}

#[tokio::test]
async fn read_only_external_venv_still_takes_model_only_path() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::read_only_external_venv_still_takes_model_only_path", "SHELLX_CUT_TEST_READONLY_RUNTIME") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let parent = tmp.path().join("external");
    let venv = parent.join("selected-venv");
    fs::create_dir_all(venv.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv.join("bin/python")).unwrap();
    fs::set_permissions(venv.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(venv.join("pyvenv.cfg"), b"home = old\n").unwrap();
    fs::write(venv.join("marker"), b"untouched").unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o555)).unwrap();
    std::env::set_var("SHELLX_CUT_PYTHON", venv.join("bin/python"));
    fs::write(&env.forbid_uv_flag, b"1").unwrap();
    let job = run_setup_job(&AppState::new()).await;
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["result"]["model_warmed"], true, "{job}");
    assert_eq!(fs::read(venv.join("marker")).unwrap(), b"untouched");
    assert!(!parent.join(".captions-setup.lock").exists());
}

async fn rename_failure_job_case(mode: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let live = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(live.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), live.join("bin/python")).unwrap();
    fs::set_permissions(live.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(live.join("old-marker"), b"old").unwrap();
    let backup = env.sidecar_data_dir.join(".venv.previous");
    if mode == "begin" {
        fs::create_dir_all(&backup).unwrap();
        fs::write(backup.join("old-marker"), b"old backup").unwrap();
        fs::write(
            env.sidecar_data_dir.join(".venv.captions-repair-active"),
            b"shellx-cut/captions-repair/1\n",
        )
        .unwrap();
    }
    if mode == "rollback" {
        fs::write(tmp.path().join("fail_after_swap"), b"1").unwrap();
    }
    std::env::set_var("SHELLX_CUT_TEST_RENAME_FAILURE", mode);
    let agent = Actor {
        kind: cut_core::ActorKind::Agent,
        name: "test-agent".into(),
        via: "test".into(),
        request: None,
    };
    let job = run_setup_job_as(&AppState::new(), false, agent).await;
    assert_eq!(job["state"], "failed", "{job}");
    let previous = if mode == "save" { &live } else { &backup };
    assert!(previous.join("old-marker").is_file(), "{job}");
    let message = job["error"]["message"].as_str().unwrap_or_default();
    let action = job["error"]["suggested_action"]
        .as_str()
        .unwrap_or_default();
    assert!(
        message.contains(previous.to_string_lossy().as_ref()) && !message.contains("kept"),
        "{job}"
    );
    assert!(
        action.contains("rename") || action.contains("Install captions"),
        "{job}"
    );
    assert_eq!(
        job["result"]["recovery_path"],
        previous.to_string_lossy().as_ref(),
        "{job}"
    );
    assert_eq!(job["result"]["preservation_message"], message, "{job}");
    assert_eq!(job["result"]["suggested_action"], action, "{job}");
}

#[tokio::test]
async fn save_rename_failure_reports_live_runtime_location() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::save_rename_failure_reports_live_runtime_location", "SHELLX_CUT_TEST_RENAME_SAVE") { return; }
    rename_failure_job_case("save").await;
}

#[tokio::test]
async fn commit_cleanup_failure_reports_previous_runtime_location() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::commit_cleanup_failure_reports_previous_runtime_location", "SHELLX_CUT_TEST_RENAME_CLEANUP") { return; }
    rename_failure_job_case("cleanup").await;
}

#[tokio::test]
async fn begin_rename_failure_reports_previous_runtime_location() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::begin_rename_failure_reports_previous_runtime_location", "SHELLX_CUT_TEST_RENAME_BEGIN") { return; }
    rename_failure_job_case("begin").await;
}

#[tokio::test]
async fn swap_rename_failure_reports_previous_runtime_location() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::swap_rename_failure_reports_previous_runtime_location", "SHELLX_CUT_TEST_RENAME_SWAP") { return; }
    rename_failure_job_case("swap").await;
}

#[tokio::test]
async fn rollback_rename_failure_reports_previous_runtime_location() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::rollback_rename_failure_reports_previous_runtime_location", "SHELLX_CUT_TEST_RENAME_ROLLBACK") { return; }
    rename_failure_job_case("rollback").await;
}

#[tokio::test]
async fn successful_rollback_reprobes_before_claiming_kept() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::successful_rollback_reprobes_before_claiming_kept", "SHELLX_CUT_TEST_ROLLBACK_REPROBE") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let live = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(live.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), live.join("bin/python")).unwrap();
    fs::set_permissions(live.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(live.join("old-marker"), b"old").unwrap();
    fs::write(tmp.path().join("fail_after_swap"), b"1").unwrap();
    let job = run_setup_job_with_warm_model(&AppState::new(), false).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(fs::read(live.join("old-marker")).unwrap(), b"old");
    assert!(tmp.path().join("old_reprobe_seen").exists(), "{job}");
    assert!(
        job["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("kept"),
        "{job}"
    );
}

#[tokio::test]
async fn cancel_after_swap_rename_failure_reports_previous_location() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::cancel_after_swap_rename_failure_reports_previous_location", "SHELLX_CUT_TEST_CANCEL_RENAME") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let live = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(live.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), live.join("bin/python")).unwrap();
    fs::set_permissions(live.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(live.join("old-marker"), b"old").unwrap();
    std::env::set_var("SHELLX_CUT_TEST_RENAME_FAILURE", "rollback");
    std::env::set_var("SHELLX_CUT_TEST_PAUSE_CAPTIONS_AFTER_WORKER", tmp.path());
    let state = AppState::new();
    let response = crate::dispatch::dispatch(
        &state,
        "system.setup_perception",
        json!({"warm_model":false}),
        test_actor(),
    )
    .await;
    assert!(response.ok, "{:?}", response.error);
    let job_id = response.result.unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_string();
    let elapsed = wait_for_marker(|| tmp.path().join("after_worker_started").exists()).await;
    assert!(
        tmp.path().join("after_worker_started").exists(),
        "after_worker_started not found after {elapsed:?}"
    );
    let cancel = crate::dispatch::dispatch(
        &state,
        "jobs.cancel",
        json!({"job_id":job_id}),
        test_actor(),
    )
    .await;
    assert!(cancel.ok, "{:?}", cancel.error);
    let reply = cancel.result.unwrap();
    assert_eq!(reply["cancelled"], false, "{reply}");
    assert_eq!(reply["job_failed"], true, "{reply}");
    assert_eq!(reply["recovery_failed"], true, "{reply}");
    assert!(
        reply["message"]
            .as_str()
            .unwrap_or_default()
            .contains("failed job"),
        "{reply}"
    );
    assert_eq!(reply["job_id"], job_id, "{reply}");
    let job = serde_json::to_value(state.jobs.get(&job_id).unwrap()).unwrap();
    let backup = env.sidecar_data_dir.join(".venv.previous");
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(
        job["result"]["recovery_path"],
        backup.to_string_lossy().as_ref(),
        "{job}"
    );
    let message = job["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(backup.to_string_lossy().as_ref()) && !message.contains("kept"),
        "{job}"
    );
    assert_eq!(job["result"]["preservation_message"], message, "{job}");
    assert_eq!(
        job["result"]["suggested_action"], job["error"]["suggested_action"],
        "{job}"
    );
    assert_eq!(fs::read(backup.join("old-marker")).unwrap(), b"old");
}

#[tokio::test]
async fn project_switch_rollback_failure_is_persisted_as_failure() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::project_switch_rollback_failure_is_persisted_as_failure", "SHELLX_CUT_TEST_SWITCH_RENAME") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let live = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(live.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), live.join("bin/python")).unwrap();
    fs::set_permissions(live.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(live.join("old-marker"), b"old").unwrap();
    std::env::set_var("SHELLX_CUT_TEST_RENAME_FAILURE", "rollback");
    std::env::set_var("SHELLX_CUT_TEST_PAUSE_CAPTIONS_AFTER_WORKER", tmp.path());
    let state = AppState::new();
    let project = tmp.path().join("project");
    fs::create_dir(&project).unwrap();
    state.jobs.attach_project(&project).unwrap();
    let response = crate::dispatch::dispatch(
        &state,
        "system.setup_perception",
        json!({"warm_model":false}),
        test_actor(),
    )
    .await;
    assert!(response.ok, "{:?}", response.error);
    let job_id = response.result.unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_string();
    let elapsed = wait_for_marker(|| tmp.path().join("after_worker_started").exists()).await;
    assert!(
        tmp.path().join("after_worker_started").exists(),
        "after_worker_started not found after {elapsed:?}"
    );
    state.jobs.detach_project().await.unwrap();
    let job: Value = serde_json::from_slice(
        &fs::read(project.join("jobs").join(format!("{job_id}.json"))).unwrap(),
    )
    .unwrap();
    let backup = env.sidecar_data_dir.join(".venv.previous");
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(job["outcome"], "failed", "{job}");
    assert_eq!(
        job["result"]["recovery_path"],
        backup.to_string_lossy().as_ref(),
        "{job}"
    );
    let message = job["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(backup.to_string_lossy().as_ref()) && !message.contains("kept"),
        "{job}"
    );
    assert_eq!(fs::read(backup.join("old-marker")).unwrap(), b"old");
}

#[tokio::test]
async fn rollback_numpy_only_does_not_claim_selected_captions_kept() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::rollback_numpy_only_does_not_claim_selected_captions_kept", "SHELLX_CUT_TEST_NUMPY_ONLY_ROLLBACK") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let live = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(live.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), live.join("bin/python")).unwrap();
    fs::set_permissions(live.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(tmp.path().join("fail_after_swap"), b"1").unwrap();
    fs::write(tmp.path().join("numpy_only_after_rollback"), b"1").unwrap();
    let job = run_setup_job_with_warm_model(&AppState::new(), false).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert!(tmp.path().join("old_reprobe_seen").exists());
    assert!(
        !job["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("were kept"),
        "{job}"
    );
}

#[tokio::test]
async fn panic_after_swap_failed_rollback_reports_recovery() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::panic_after_swap_failed_rollback_reports_recovery", "SHELLX_CUT_TEST_PANIC_ROLLBACK") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let live = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(live.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), live.join("bin/python")).unwrap();
    fs::set_permissions(live.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(live.join("old-marker"), b"old").unwrap();
    std::env::set_var("SHELLX_CUT_TEST_PANIC_AFTER_SWAP", "1");
    std::env::set_var("SHELLX_CUT_TEST_RENAME_FAILURE", "rollback");
    let job = run_setup_job_with_warm_model(&AppState::new(), false).await;
    let backup = env.sidecar_data_dir.join(".venv.previous");
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(
        job["result"]["recovery_path"],
        backup.to_string_lossy().as_ref(),
        "{job}"
    );
    assert_eq!(
        job["result"]["preservation_message"], job["error"]["message"],
        "{job}"
    );
    assert_eq!(
        job["result"]["suggested_action"], job["error"]["suggested_action"],
        "{job}"
    );
    assert!(
        !job["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("kept"),
        "{job}"
    );
    let action = job["error"]["suggested_action"]
        .as_str()
        .unwrap_or_default();
    assert!(
        action.contains(&backup.display().to_string())
            && action.contains(&format!(" to {}", live.display())),
        "{job}"
    );
    assert!(backup.join("old-marker").exists());
}

#[tokio::test]
async fn parakeet_retry_ignores_bad_whisper_detector() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::parakeet_retry_ignores_bad_whisper_detector", "SHELLX_CUT_TEST_PARAKEET_BAD_VAD") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = tmp.path().join("external/venv");
    fs::create_dir_all(venv.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv.join("bin/python")).unwrap();
    fs::set_permissions(venv.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    fs::write(tmp.path().join("bad_vad_integrity"), b"1").unwrap();
    std::env::set_var("SHELLX_CUT_PYTHON", venv.join("bin/python"));
    cut_perception::write_stt_setting(Some("nemo-parakeet-tdt-0.6b-v3"), Some("en")).unwrap();
    let job = run_setup_job(&AppState::new()).await;
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["result"]["model_warmed"], true, "{job}");
    assert_eq!(fs::read(venv.join("old-marker")).unwrap(), b"old");
    assert!(!tmp.path().join("venv_created").exists());
    assert!(env.sidecar_data_dir.join("models").exists());
}

#[tokio::test]
async fn slow_owned_runtime_rebuild_finishes_after_five_seconds() {
    if run_in_clean_subprocess(
        "doctor::captions_installation_tests::model_readiness::slow_owned_runtime_rebuild_finishes_after_five_seconds",
        "SHELLX_CUT_TEST_SLOW_RUNTIME_REBUILD",
    ) {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(venv.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv.join("bin/python")).unwrap();
    fs::set_permissions(venv.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    fs::write(tmp.path().join("bad_vad_integrity"), b"1").unwrap();
    cut_perception::write_stt_setting(Some("whisperx-large-v3"), Some("en")).unwrap();
    let uv = tmp.path().join("bin/uv");
    let script = fs::read_to_string(&uv).unwrap();
    assert!(script.contains("  venv)\n"));
    fs::write(&uv, script.replace("  venv)\n", "  venv)\n    sleep 7\n")).unwrap();

    let job = run_setup_job(&AppState::new()).await;
    assert_eq!(job["state"], "done", "{job}");
    assert!(tmp.path().join("venv_created").is_file(), "{job}");
    assert!(!venv.join("old-marker").exists(), "{job}");
}

#[tokio::test]
async fn same_size_bad_voice_detector_rebuilds_only_owned_runtime() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::same_size_bad_voice_detector_rebuilds_only_owned_runtime", "SHELLX_CUT_TEST_BAD_VAD") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(venv.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv.join("bin/python")).unwrap();
    fs::set_permissions(venv.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    fs::write(tmp.path().join("bad_vad_integrity"), b"1").unwrap();
    cut_perception::write_stt_setting(Some("whisperx-large-v3"), Some("en")).unwrap();
    let job = run_setup_job(&AppState::new()).await;
    assert_eq!(job["state"], "done", "{job}");
    assert!(!venv.join("old-marker").exists(), "{job}");
    assert!(tmp.path().join("venv_created").is_file(), "{job}");
    assert_eq!(
        fs::read_to_string(tmp.path().join("vad_hash_checks"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

#[tokio::test]
async fn symlinked_default_venv_is_not_replaced_even_with_warm_model_false() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::symlinked_default_venv_is_not_replaced_even_with_warm_model_false", "SHELLX_CUT_TEST_LINKED_DEFAULT_RUNTIME") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let external = tmp.path().join("person-owned-venv");
    fs::create_dir_all(external.join("bin")).unwrap();
    fs::copy(
        tmp.path().join("managed-python"),
        external.join("bin/python"),
    )
    .unwrap();
    fs::set_permissions(
        external.join("bin/python"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::write(external.join("old-marker"), b"old").unwrap();
    fs::create_dir_all(&env.sidecar_data_dir).unwrap();
    let live = env.sidecar_data_dir.join(".venv");
    std::os::unix::fs::symlink(&external, &live).unwrap();
    std::env::set_var("SHELLX_CUT_PYTHON", live.join("bin/python"));
    let agent = Actor {
        kind: cut_core::ActorKind::Agent,
        name: "test-agent".into(),
        via: "test".into(),
        request: None,
    };
    let job = run_setup_job_as(&AppState::new(), false, agent).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert!(
        job["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("did not change"),
        "{job}"
    );
    assert!(fs::symlink_metadata(&live)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read(external.join("old-marker")).unwrap(), b"old");
    assert!(!tmp.path().join("venv_created").exists());
}

#[tokio::test]
async fn vad_verification_error_does_not_rebuild_a_working_runtime() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::vad_verification_error_does_not_rebuild_a_working_runtime", "SHELLX_CUT_TEST_VAD_CHECK_ERROR") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(venv.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv.join("bin/python")).unwrap();
    fs::set_permissions(venv.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    fs::write(tmp.path().join("fail_vad_check"), b"1").unwrap();
    cut_perception::write_stt_setting(Some("whisperx-large-v3"), Some("en")).unwrap();
    let job = run_setup_job(&AppState::new()).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(fs::read(venv.join("old-marker")).unwrap(), b"old");
    assert!(!tmp.path().join("venv_created").exists());
}

#[tokio::test]
async fn bad_voice_detector_in_external_venv_is_not_modified() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::bad_voice_detector_in_external_venv_is_not_modified", "SHELLX_CUT_TEST_EXTERNAL_BAD_VAD") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = tmp.path().join("external/venv");
    fs::create_dir_all(venv.join("bin")).unwrap();
    let python = venv.join("bin/python");
    fs::copy(tmp.path().join("managed-python"), &python).unwrap();
    fs::set_permissions(&python, fs::Permissions::from_mode(0o755)).unwrap();
    let original = fs::read(&python).unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    fs::write(tmp.path().join("bad_vad_integrity"), b"1").unwrap();
    std::env::set_var("SHELLX_CUT_PYTHON", &python);
    cut_perception::write_stt_setting(Some("whisperx-large-v3"), Some("en")).unwrap();
    let job = run_setup_job(&AppState::new()).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert!(
        job["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("did not change"),
        "{job}"
    );
    assert_eq!(fs::read(&python).unwrap(), original);
    assert_eq!(fs::read(venv.join("old-marker")).unwrap(), b"old");
    assert!(!tmp.path().join("venv_created").exists());
    assert!(!env.sidecar_data_dir.join(".venv").exists());
}

#[tokio::test]
async fn broken_standalone_python_is_preserved_with_actionable_error() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::broken_standalone_python_is_preserved_with_actionable_error", "SHELLX_CUT_TEST_STANDALONE_REPAIR") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let python = tmp.path().join("managed-python");
    let original = fs::read(&python).unwrap();
    std::env::set_var("SHELLX_CUT_PYTHON", &python);
    cut_perception::write_stt_setting(Some("nemo-canary-1b-v2"), None).unwrap();
    fs::write(env.fail_full_flag.with_extension("torch"), b"1").unwrap();
    let job = run_setup_job(&AppState::new()).await;
    assert_eq!(job["state"], "failed", "{job}");
    let message = job["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("SHELLX_CUT_PYTHON")
            && message.contains("cannot run captions")
            && message.contains("did not change"),
        "{job}"
    );
    let action = job["error"]["suggested_action"]
        .as_str()
        .unwrap_or_default();
    assert!(
        action.contains("Fix that Python")
            && action.contains("remove the SHELLX_CUT_PYTHON setting")
            && action.contains("Install captions"),
        "{job}"
    );
    assert_eq!(fs::read(&python).unwrap(), original);
    assert!(!env.sidecar_data_dir.join(".venv").exists());
}

#[tokio::test]
async fn invalid_prepared_native_context_shows_a_real_repair_step() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::invalid_prepared_native_context_shows_a_real_repair_step", "SHELLX_CUT_TEST_INVALID_NATIVE_CONTEXT") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let locator = tmp.path().join("invalid-context.json");
    fs::write(&locator, b"not json").unwrap();
    std::env::set_var(cut_native_runtime_context::CONTEXT_ENV, &locator);
    fs::write(&env.forbid_uv_flag, b"1").unwrap();
    let state = AppState::new();
    let report = state.doctor_rescan().await;
    let card = find_card(&report.cards, "perception");
    let hint = card.hint.as_deref().unwrap_or_default();
    assert!(
        hint.contains("prepared")
            && hint.contains("did not change")
            && hint.contains("Reinstall ShellX Cut")
            && hint.contains("provider"),
        "{hint}"
    );
    let job = run_setup_job(&state).await;
    assert_eq!(job["state"], "failed", "{job}");
    let message = job["error"]["message"].as_str().unwrap_or_default();
    let action = job["error"]["suggested_action"]
        .as_str()
        .unwrap_or_default();
    assert!(
        message.contains("prepared") && message.contains("did not change"),
        "{job}"
    );
    assert!(
        action.contains("Reinstall ShellX Cut")
            && action.contains("provider")
            && action.contains("try"),
        "{job}"
    );
    assert_eq!(fs::read(locator).unwrap(), b"not json");
    assert!(!env.sidecar_data_dir.join(".venv").exists());
}

#[tokio::test]
async fn broken_prepared_native_runtime_is_preserved_with_actionable_error() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::broken_prepared_native_runtime_is_preserved_with_actionable_error", "SHELLX_CUT_TEST_PREPARED_NATIVE_REPAIR") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let root = tmp.path().join("prepared-runtime");
    fs::create_dir(&root).unwrap();
    let root = fs::canonicalize(root).unwrap();
    let python = root.join("python");
    let module = root.join("module.py");
    fs::write(&python, b"provider-owned interpreter").unwrap();
    fs::write(&module, b"provider-owned import").unwrap();
    let locator = tmp.path().join("native-context.json");
    let mut context = json!({
        "schema":cut_native_runtime_context::CONTEXT_CONTRACT, "root":root,
        "manifestSha256":"a".repeat(64), "receiptSha256":"b".repeat(64),
        "interpreter":{"path":python,"sha256":"0".repeat(64),"version":"3.12.16"},
        "imports":[{"module":"onnx_asr","path":module,"sha256":"0".repeat(64)}],
        "models":[], "files":2, "totalBytes":42
    });
    fs::write(&locator, serde_json::to_vec(&context).unwrap()).unwrap();
    std::env::set_var(cut_native_runtime_context::CONTEXT_ENV, &locator);
    fs::write(&env.forbid_uv_flag, b"1").unwrap();
    let state = AppState::new();
    let report = state.doctor_rescan().await;
    let card = find_card(&report.cards, "perception");
    let hint = card.hint.as_deref().unwrap_or_default();
    assert!(
        hint.contains("prepared")
            && hint.contains("did not change")
            && hint.contains("Reinstall ShellX Cut")
            && hint.contains("provider"),
        "{hint}"
    );
    assert!(
        !hint.contains("Repair the captions tools in Settings"),
        "{hint}"
    );
    let job = run_setup_job(&state).await;
    assert_eq!(job["state"], "failed", "{job}");
    let message = job["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("prepared") && message.contains("did not change"),
        "{job}"
    );
    let action = job["error"]["suggested_action"]
        .as_str()
        .unwrap_or_default();
    assert!(
        action.contains("Reinstall ShellX Cut")
            && action.contains("provider")
            && action.contains("try"),
        "{job}"
    );
    // A structurally valid, hash-matching interpreter can still fail to run.
    // Doctor must not send the person to the ineffective ordinary installer.
    context["interpreter"]["sha256"] = json!(sha256_hex("provider-owned interpreter"));
    context["imports"][0]["sha256"] = json!(sha256_hex("provider-owned import"));
    fs::write(&locator, serde_json::to_vec(&context).unwrap()).unwrap();
    let report = state.doctor_rescan().await;
    let hint = find_card(&report.cards, "perception")
        .hint
        .as_deref()
        .unwrap_or_default();
    assert!(
        hint.contains("prepared")
            && hint.contains("did not change")
            && hint.contains("Reinstall ShellX Cut")
            && hint.contains("provider"),
        "{hint}"
    );
    assert!(
        !hint.contains("Repair the captions tools in Settings"),
        "{hint}"
    );
    assert_eq!(fs::read(&python).unwrap(), b"provider-owned interpreter");
    assert_eq!(fs::read(&module).unwrap(), b"provider-owned import");
    assert!(!env.sidecar_data_dir.join(".venv").exists());

    // A runnable sealed interpreter with an incomplete model also needs a
    // provider-owned repair; the ordinary installer cannot supply it.
    fs::copy(tmp.path().join("managed-python"), &python).unwrap();
    fs::set_permissions(&python, fs::Permissions::from_mode(0o755)).unwrap();
    let original = fs::read(&python).unwrap();
    context["interpreter"]["sha256"] = json!(sha256_hex(std::str::from_utf8(&original).unwrap()));
    fs::write(&locator, serde_json::to_vec(&context).unwrap()).unwrap();
    fs::write(env.fail_full_flag.with_extension("onnx"), b"1").unwrap();
    let report = state.doctor_rescan().await;
    let hint = find_card(&report.cards, "perception")
        .hint
        .as_deref()
        .unwrap_or_default();
    assert!(
        hint.contains("Cut did not change the prepared tools")
            && hint.contains("Reinstall ShellX Cut")
            && hint.contains("provider"),
        "{hint}"
    );
    assert_eq!(fs::read(python).unwrap(), original);
}

#[tokio::test]
async fn broken_doctor_selected_external_venv_is_preserved() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::broken_doctor_selected_external_venv_is_preserved", "SHELLX_CUT_TEST_EXTERNAL_REPAIR") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = tmp.path().join("external/selected-venv");
    fs::create_dir_all(venv.join("bin")).unwrap();
    fs::write(venv.join("pyvenv.cfg"), b"home = old\n").unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    std::env::set_var("SHELLX_CUT_PYTHON", venv.join("bin/python"));
    let job = run_setup_job(&AppState::new()).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert!(
        job["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("did not change"),
        "{job}"
    );
    assert_eq!(fs::read(venv.join("old-marker")).unwrap(), b"old");
    assert!(!venv.join("bin/python").exists());
    assert!(!env.sidecar_data_dir.join(".venv").exists());
    assert!(!tmp.path().join("venv_created").exists());
}

#[tokio::test]
async fn warm_model_false_does_not_replace_external_venv() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::warm_model_false_does_not_replace_external_venv", "SHELLX_CUT_TEST_EXTERNAL_NO_WARM") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = tmp.path().join("external/selected-venv");
    fs::create_dir_all(venv.join("bin")).unwrap();
    let python = venv.join("bin/python");
    fs::copy(tmp.path().join("managed-python"), &python).unwrap();
    fs::set_permissions(&python, fs::Permissions::from_mode(0o755)).unwrap();
    let original = fs::read(&python).unwrap();
    fs::write(venv.join("pyvenv.cfg"), b"home = old\n").unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    std::env::set_var("SHELLX_CUT_PYTHON", &python);
    let agent = Actor {
        kind: cut_core::ActorKind::Agent,
        name: "test-agent".into(),
        via: "test".into(),
        request: None,
    };
    let job = run_setup_job_as(&AppState::new(), false, agent).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert!(
        job["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("did not change"),
        "{job}"
    );
    assert_eq!(fs::read(venv.join("old-marker")).unwrap(), b"old");
    assert_eq!(fs::read(&python).unwrap(), original);
    assert!(!env.sidecar_data_dir.join(".venv").exists());
    assert!(!tmp.path().join("venv_created").exists());
}

#[tokio::test]
async fn recorded_runtime_missing_python_is_repaired_through_staging() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::recorded_runtime_missing_python_is_repaired_through_staging", "SHELLX_CUT_TEST_REPAIR_STAGING") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(&venv).unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    cut_perception::captions_installation::remember_captions_installation(
        &env.sidecar_data_dir,
        "3.12.16",
    )
    .unwrap();
    let job = run_setup_job(&AppState::new()).await;
    assert_eq!(job["state"], "done", "{job}");
    assert!(venv.join("bin/python").is_file(), "{job}");
    assert_eq!(
        fs::read(venv.join(".shellx-cut-owned")).unwrap(),
        b"shellx-cut/captions-runtime/1\n"
    );
    let staged = fs::read_to_string(tmp.path().join("venv_created")).unwrap();
    assert_ne!(Path::new(staged.trim()), venv);
}

#[tokio::test]
async fn recorded_runtime_missing_selected_model_imports_is_repaired() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::recorded_runtime_missing_selected_model_imports_is_repaired", "SHELLX_CUT_TEST_REPAIR_IMPORTS") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(venv.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv.join("bin/python")).unwrap();
    fs::set_permissions(venv.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    cut_perception::captions_installation::remember_captions_installation(
        &env.sidecar_data_dir,
        "3.12.16",
    )
    .unwrap();
    cut_perception::write_stt_setting(Some("nemo-canary-1b-v2"), None).unwrap();
    fs::write(env.fail_full_flag.with_extension("torch"), b"1").unwrap();
    let job = run_setup_job(&AppState::new()).await;
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["result"]["model_warmed"], true, "{job}");
    assert!(!venv.join("old-marker").exists());
}

#[tokio::test]
async fn replacement_must_preserve_previously_working_capabilities() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::replacement_must_preserve_previously_working_capabilities", "SHELLX_CUT_TEST_CAPABILITY_PRESERVE") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(venv.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv.join("bin/python")).unwrap();
    fs::set_permissions(venv.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    cut_perception::write_stt_setting(Some("nemo-canary-1b-v2"), None).unwrap();
    fs::write(env.fail_full_flag.with_extension("torch"), b"1").unwrap();
    fs::write(tmp.path().join("fail_new_capabilities"), b"1").unwrap();
    let job = run_setup_job(&AppState::new()).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert!(
        job["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("could not"),
        "{job}"
    );
    assert_eq!(fs::read(venv.join("old-marker")).unwrap(), b"old");
}

#[tokio::test]
async fn no_warm_replacement_must_preserve_previously_working_capabilities() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::no_warm_replacement_must_preserve_previously_working_capabilities", "SHELLX_CUT_TEST_CAPABILITY_NO_WARM") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(venv.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv.join("bin/python")).unwrap();
    fs::set_permissions(venv.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    fs::write(tmp.path().join("fail_new_capabilities"), b"1").unwrap();
    let job = run_setup_job_with_warm_model(&AppState::new(), false).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(fs::read(venv.join("old-marker")).unwrap(), b"old");
}

#[tokio::test]
async fn unconfirmed_old_capabilities_refuse_replacement() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::unconfirmed_old_capabilities_refuse_replacement", "SHELLX_CUT_TEST_UNKNOWN_CAPABILITIES") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(venv.join("bin")).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv.join("bin/python")).unwrap();
    fs::set_permissions(venv.join("bin/python"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    fs::write(tmp.path().join("fail_capabilities_probe"), b"1").unwrap();
    let job = run_setup_job_with_warm_model(&AppState::new(), false).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(fs::read(venv.join("old-marker")).unwrap(), b"old");
    assert!(!tmp.path().join("venv_created").exists());
}

#[tokio::test]
async fn failed_runtime_repair_keeps_old_folder_and_explains() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::failed_runtime_repair_keeps_old_folder_and_explains", "SHELLX_CUT_TEST_FAILED_REPAIR") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(&venv).unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    cut_perception::captions_installation::remember_captions_installation(
        &env.sidecar_data_dir,
        "3.12.16",
    )
    .unwrap();
    fs::write(tmp.path().join("fail_runtime_setup"), b"1").unwrap();
    let job = run_setup_job(&AppState::new()).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert!(
        !job["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("kept"),
        "{job}"
    );
    assert_eq!(fs::read(venv.join("old-marker")).unwrap(), b"old");
    assert!(!venv.join("bin/python").exists());
}

#[tokio::test]
async fn cancel_after_worker_before_job_completion_restores_old_runtime() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::cancel_after_worker_before_job_completion_restores_old_runtime", "SHELLX_CUT_TEST_CANCEL_AFTER_WORKER") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(&venv).unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    cut_perception::captions_installation::remember_captions_installation(
        &env.sidecar_data_dir,
        "3.12.16",
    )
    .unwrap();
    std::env::set_var("SHELLX_CUT_TEST_PAUSE_CAPTIONS_AFTER_WORKER", tmp.path());
    let state = AppState::new();
    let resp = crate::dispatch::dispatch(
        &state,
        "system.setup_perception",
        json!({"warm_model":true}),
        test_actor(),
    )
    .await;
    assert!(resp.ok, "{:?}", resp.error);
    let job_id = resp.result.unwrap()["job_id"].as_str().unwrap().to_string();
    let elapsed = wait_for_marker(|| tmp.path().join("after_worker_started").is_file()).await;
    assert!(
        tmp.path().join("after_worker_started").is_file(),
        "worker never reached the handoff after {elapsed:?}"
    );
    let cancelled = crate::dispatch::dispatch(
        &state,
        "jobs.cancel",
        json!({"job_id":job_id}),
        test_actor(),
    )
    .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    assert_eq!(fs::read(venv.join("old-marker")).unwrap(), b"old");
    assert!(!venv.join("bin/python").exists());
}

#[tokio::test]
async fn cancel_after_doctor_scan_invalidates_ready_cache_after_rollback() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::cancel_after_doctor_scan_invalidates_ready_cache_after_rollback", "SHELLX_CUT_TEST_CANCEL_AFTER_SCAN") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(&venv).unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    cut_perception::captions_installation::remember_captions_installation(
        &env.sidecar_data_dir,
        "3.12.16",
    )
    .unwrap();
    std::env::set_var("SHELLX_CUT_TEST_PAUSE_CAPTIONS_AFTER_SCAN", tmp.path());
    let state = AppState::new();
    let resp = crate::dispatch::dispatch(
        &state,
        "system.setup_perception",
        json!({"warm_model":true}),
        test_actor(),
    )
    .await;
    assert!(resp.ok, "{:?}", resp.error);
    let job_id = resp.result.unwrap()["job_id"].as_str().unwrap().to_string();
    let elapsed = wait_for_marker(|| tmp.path().join("after_scan_started").is_file()).await;
    assert!(
        tmp.path().join("after_scan_started").is_file(),
        "the replacement was not scanned after {elapsed:?}"
    );
    let report = state.doctor_cached().await;
    let card = report.cards.iter().find(|c| c.id == "perception").unwrap();
    assert_eq!(card.details.get("stt_runtime_ready"), Some(&json!(true)));
    let cancelled = crate::dispatch::dispatch(
        &state,
        "jobs.cancel",
        json!({"job_id":job_id}),
        test_actor(),
    )
    .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    assert_eq!(fs::read(venv.join("old-marker")).unwrap(), b"old");
    let report = state.doctor_cached().await;
    let card = report.cards.iter().find(|c| c.id == "perception").unwrap();
    assert_ne!(
        card.details.get("stt_runtime_ready"),
        Some(&json!(true)),
        "stale report after rollback"
    );
}

#[tokio::test]
async fn failed_final_doctor_scan_restores_old_runtime_and_says_so() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::failed_final_doctor_scan_restores_old_runtime_and_says_so", "SHELLX_CUT_TEST_FINAL_SCAN_FAILURE") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(&venv).unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    cut_perception::captions_installation::remember_captions_installation(
        &env.sidecar_data_dir,
        "3.12.16",
    )
    .unwrap();
    std::env::set_var("SHELLX_CUT_TEST_PAUSE_CAPTIONS_AFTER_WORKER", tmp.path());
    let state = AppState::new();
    let resp = crate::dispatch::dispatch(
        &state,
        "system.setup_perception",
        json!({"warm_model":true}),
        test_actor(),
    )
    .await;
    assert!(resp.ok, "{:?}", resp.error);
    let job_id = resp.result.unwrap()["job_id"].as_str().unwrap().to_string();
    let elapsed = wait_for_marker(|| tmp.path().join("after_worker_started").is_file()).await;
    assert!(
        tmp.path().join("after_worker_started").is_file(),
        "worker never reached the handoff after {elapsed:?}"
    );
    fs::remove_file(venv.join("bin/python")).unwrap();
    fs::write(tmp.path().join("after_worker_release"), b"1").unwrap();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(60) {
        let job = state.jobs.get(&job_id).unwrap();
        if job.state == crate::jobs::JobState::Failed {
            let job = serde_json::to_value(job).unwrap();
            assert!(
                !job["error"]["message"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("kept"),
                "{job}"
            );
            assert_eq!(fs::read(venv.join("old-marker")).unwrap(), b"old");
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "final doctor failure did not finish after {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn cancel_runtime_repair_preserves_the_old_folder() {
    if run_in_clean_subprocess("doctor::captions_installation_tests::model_readiness::cancel_runtime_repair_preserves_the_old_folder", "SHELLX_CUT_TEST_CANCEL_REPAIR") { return; }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv = env.sidecar_data_dir.join(".venv");
    fs::create_dir_all(&venv).unwrap();
    fs::write(venv.join("old-marker"), b"old").unwrap();
    cut_perception::captions_installation::remember_captions_installation(
        &env.sidecar_data_dir,
        "3.12.16",
    )
    .unwrap();
    fs::write(tmp.path().join("pause_venv"), b"1").unwrap();
    let state = AppState::new();
    let resp = crate::dispatch::dispatch(
        &state,
        "system.setup_perception",
        json!({"warm_model":true}),
        test_actor(),
    )
    .await;
    assert!(resp.ok, "{:?}", resp.error);
    let job_id = resp.result.unwrap()["job_id"].as_str().unwrap().to_string();
    let elapsed = wait_for_marker(|| tmp.path().join("venv_started").is_file()).await;
    assert!(
        tmp.path().join("venv_started").is_file(),
        "repair never reached staging after {elapsed:?}"
    );
    let cancel = crate::dispatch::dispatch(
        &state,
        "jobs.cancel",
        json!({"job_id":job_id}),
        test_actor(),
    )
    .await;
    assert!(cancel.ok, "{:?}", cancel.error);
    let status = crate::dispatch::dispatch(
        &state,
        "jobs.status",
        json!({"job_id":job_id}),
        test_actor(),
    )
    .await
    .result
    .unwrap();
    assert!(
        status["result"]["preservation_message"]
            .as_str()
            .unwrap_or_default()
            .contains("not confirmed"),
        "{status}"
    );
    assert_eq!(fs::read(venv.join("old-marker")).unwrap(), b"old");
    assert!(!venv.join("bin/python").exists());
}

#[tokio::test]
async fn canary_model_retry_preserves_a_working_partial_runtime() {
    if run_in_clean_subprocess(
        "doctor::captions_installation_tests::model_readiness::canary_model_retry_preserves_a_working_partial_runtime",
        "SHELLX_CUT_TEST_CANARY_PARTIAL_SUBPROC",
    ) {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let venv_bin = env.sidecar_data_dir.join(".venv/bin");
    fs::create_dir_all(&venv_bin).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv_bin.join("python")).unwrap();
    fs::set_permissions(venv_bin.join("python"), fs::Permissions::from_mode(0o755)).unwrap();
    cut_perception::captions_installation::remember_captions_installation(
        &env.sidecar_data_dir,
        "3.12.16",
    )
    .unwrap();
    cut_perception::write_stt_setting(Some("nemo-canary-1b-v2"), None).unwrap();
    env.write_canary_onnx_files("nemo-canary-1b-v2");
    fs::write(&env.fail_full_flag, b"1").unwrap();
    fs::write(&env.forbid_uv_flag, b"1").unwrap();
    let state = AppState::new();
    let report = state.doctor_rescan().await;
    assert_eq!(
        find_card(&report.cards, "perception").details["stt_runtime_ready"],
        true
    );
    let job = run_setup_job(&state).await;
    assert_eq!(
        job["state"], "done",
        "model-only retry must not rebuild runtime: {job}"
    );
    assert_eq!(job["result"]["model_warmed"], true, "{job}");
    assert!(venv_bin.join("python").is_file());
}

#[tokio::test]
async fn interrupted_setup_at_61_percent_does_not_show_ready() {
    if run_in_clean_subprocess(
        "doctor::captions_installation_tests::model_readiness::interrupted_setup_at_61_percent_does_not_show_ready",
        "SHELLX_CUT_TEST_INTERRUPTED_61_SUBPROC",
    ) {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    // Simulate kill at 61%: venv python exists and imports base packages,
    // no captions-installed.json and no model downloaded.
    let venv_bin = env.sidecar_data_dir.join(".venv/bin");
    fs::create_dir_all(&venv_bin).unwrap();
    fs::copy(tmp.path().join("managed-python"), venv_bin.join("python")).unwrap();
    fs::set_permissions(venv_bin.join("python"), fs::Permissions::from_mode(0o755)).unwrap();

    let state = AppState::new();
    let rep = state.doctor_rescan().await;
    let p = find_card(&rep.cards, "perception");
    assert_ne!(
        p.status,
        CardStatus::Ok,
        "interrupted setup without model must not show Ready: {p:?}"
    );
    assert_eq!(p.details["stt_ready"], false);
}
