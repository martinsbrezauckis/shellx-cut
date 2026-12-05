//! Locked-track behavior at the dubbing import and autopilot's reviewed edit.

use super::*;
use crate::dispatch::media::{install_media_import_transition_gate, MediaImportTransitionGate};
use std::sync::Arc;

struct ImportGateReset;

impl Drop for ImportGateReset {
    fn drop(&mut self) {
        install_media_import_transition_gate(None);
    }
}

struct ScopedEnv(Vec<(&'static str, Option<std::ffi::OsString>)>);

impl ScopedEnv {
    fn set(pairs: &[(&'static str, &std::path::Path)]) -> Self {
        let previous = pairs
            .iter()
            .map(|(key, _)| (*key, std::env::var_os(key)))
            .collect();
        for (key, value) in pairs {
            std::env::set_var(key, value);
        }
        Self(previous)
    }
}

impl Drop for ScopedEnv {
    fn drop(&mut self) {
        for (key, previous) in self.0.drain(..) {
            match previous {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}

async fn transcribed_empty_timeline(root: &std::path::Path, name: &str) -> AppState {
    let state = AppState::new();
    let dir = root.join(format!("{name}.cutproj"));
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":name,"dir":dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "project setup: {:?}", created.error);
    {
        let mut guard = state.project.write().await;
        guard
            .as_mut()
            .unwrap()
            .record_import(
                Some("a1".into()),
                cut_core::Asset {
            full_file_digest: None,
                    path: "/fixture/retained-source.mp4".into(),
                    hash: format!("sha256:{name}"),
                    probe: Some(json!({"kind":"video","width":320,"height":180,"duration_ms":2000,"has_audio":true})),
                    transcript: Some("receipts/a1.words.json".into()),
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                test_actor(),
                None,
            )
            .unwrap();
    }
    std::fs::create_dir_all(dir.join("receipts")).unwrap();
    std::fs::write(
        dir.join("receipts/a1.words.json"),
        serde_json::to_vec(&json!({
            "asset":"a1","model":"fixture","language":"en",
            "words":[{"idx":0,"word":"hello","start_ms":100,"end_ms":600,"confidence":0.9}]
        }))
        .unwrap(),
    )
    .unwrap();
    state
}

#[tokio::test]
async fn dub_returns_locked_import_refusal_on_an_empty_timeline() {
    dub_returns_locked_import_refusal_on_an_empty_timeline_case().await;
}

pub(super) async fn dub_returns_locked_import_refusal_on_an_empty_timeline_case() {
    let _env = JUDGE_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _agent_env = lock_agent_cli_env();
    let _transition_gate_lock = transition_test_support::transition_gate_test_lock()
        .lock()
        .await;
    let root = tempfile::tempdir().unwrap();
    let python = find_python_on_path().expect("fixture Python");
    let sidecar = root.path().join("sidecar");
    std::fs::create_dir_all(&sidecar).unwrap();
    std::fs::write(sidecar.join("instruments.py"), "# fixture\n").unwrap();
    let translate = root.path().join("translate.py");
    std::fs::write(&translate, "import json,sys\njson.load(sys.stdin)\nprint(json.dumps({'translations':['Hola'],'model':'fixture','backend':'opus-mt'}))\n").unwrap();
    let synth = root.path().join("synth.py");
    std::fs::write(&synth, r#"import json,sys,wave
job=json.load(sys.stdin)
with wave.open(job['out_wav'],'wb') as wav:
    wav.setnchannels(1); wav.setsampwidth(2); wav.setframerate(24000)
    wav.writeframes(b'\0\0'*24000)
segments=[]
for i,segment in enumerate(job['segments']):
    segments.append({'i':i,'start_ms':segment['start_ms'],'slot_ms':segment['slot_ms'],'synth_ms':500.0,'fit_ratio':1.0,'atempo':1.0,'placed_at_ms':segment['start_ms'],'placed_ms':500})
print(json.dumps({'out_wav':job['out_wav'],'sample_rate':24000,'voice':job['voice'],'endpoint':job['endpoint'],'n_segments':len(segments),'total_ms':1000,'segments':segments}))
"#).unwrap();
    let _paths = ScopedEnv::set(&[
        (cut_perception::sidecar::ENV_SIDECAR_DIR, &sidecar),
        (cut_perception::sidecar::ENV_PYTHON, &python),
        ("TRANSLATE_RUNNER_PY", &python),
        ("TRANSLATE_RUNNER_SCRIPT", &translate),
        ("DUB_RUNNER_PY", &python),
        ("DUB_RUNNER_SCRIPT", &synth),
    ]);
    let locked = transcribed_empty_timeline(root.path(), "dub-locked").await;
    let lock = dispatch(
        &locked,
        "edit.track_lock",
        json!({"track":"a1t","on":true}),
        test_actor(),
    )
    .await;
    assert!(lock.ok, "lock setup: {:?}", lock.error);
    let args = json!({"asset":"a1","target_lang":"es","backend":"local"});
    // media.import matches this gate against its canonicalized source. On
    // Windows canonicalization also adds the extended-length path prefix.
    let source = root
        .path()
        .join("dub-locked.cutproj")
        .canonicalize()
        .unwrap()
        .join("dub/a1.es.wav");
    let gate = MediaImportTransitionGate {
        source,
        committed: Arc::new(tokio::sync::Notify::new()),
        resume: Arc::new(tokio::sync::Notify::new()),
        admitted: Arc::new(tokio::sync::Notify::new()),
        resume_admitted: Arc::new(tokio::sync::Notify::new()),
    };
    install_media_import_transition_gate(Some(gate.clone()));
    let _gate_reset = ImportGateReset;
    let locked_for_dispatch = locked.clone();
    let locked_args = args.clone();
    let dub = tokio::spawn(async move {
        dispatch(&locked_for_dispatch, "audio.dub", locked_args, test_actor()).await
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(30),
        gate.committed.notified(),
    )
    .await
    .expect("dub did not commit its WAV import");
    gate.resume.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), gate.admitted.notified())
        .await
        .expect("dub import job was not admitted");
    // The source import is admitted, but audio.dub is held before its dub1 edit.
    // Its import job must decide placement while a1t is still empty and locked.
    let import = locked
        .jobs
        .list()
        .into_iter()
        .find(|job| job.kind == "import_chain")
        .expect("dub import job");
    let settled = wait_job(&locked, &import.job_id, 30).await;
    gate.resume_admitted.notify_one();
    let response = tokio::time::timeout(std::time::Duration::from_secs(10), dub)
        .await
        .expect("dub completed after its import")
        .expect("dub task panicked");
    assert!(!response.ok, "dub concealed the import refusal");
    let response_error = response.error.expect("dub lock refusal");
    assert_eq!(response_error.code, "conflict");
    assert!(response_error.cause.contains("a1t") && response_error.cause.contains("locked"));
    assert!(response_error
        .suggested_action
        .as_deref()
        .unwrap_or("")
        .contains("edit.track_lock"));
    assert_eq!(settled.state, crate::jobs::JobState::Failed, "{settled:?}");
    let error = settled.error.expect("import lock refusal");
    assert_eq!(response_error.code, error.code);
    assert_eq!(response_error.cause, error.cause);
    assert_eq!(response_error.suggested_action, error.suggested_action);
    let guard = locked.project.read().await;
    let project = &guard.as_ref().unwrap().project;
    assert!(project.track("a1t").unwrap().clips.is_empty());
    assert!(project.track("dub1").is_none());
    assert!(project
        .assets
        .values()
        .any(|asset| asset.path.ends_with("a1.es.wav")));
    assert!(root
        .path()
        .join("dub-locked.cutproj/dub/a1.es.wav")
        .is_file());
    drop(guard);

    let open = transcribed_empty_timeline(root.path(), "dub-open").await;
    let applied = dispatch(&open, "audio.dub", args, test_actor()).await;
    assert!(applied.ok, "unlocked dub: {:?}", applied.error);
    let result = applied.result.as_ref().expect("unlocked dub result");
    assert_eq!(result["track_id"], "dub1");
    let dub_asset = result["dub_asset"].as_str().expect("dubbed asset id");
    let import = open
        .jobs
        .list()
        .into_iter()
        .find(|job| job.kind == "import_chain")
        .expect("open dub import job");
    let settled = wait_job(&open, &import.job_id, 30).await;
    assert_eq!(settled.state, crate::jobs::JobState::Done, "{settled:?}");
    let guard = open.project.read().await;
    let project = &guard.as_ref().unwrap().project;
    // The import may decide auto-placement before or after audio.dub adds its
    // clip to dub1. Both timings are valid on an unlocked timeline.
    assert!(project.track("a1t").unwrap().clips.len() <= 1);
    let dubbed = project
        .track("dub1")
        .unwrap()
        .clips
        .iter()
        .find_map(|clip| match clip {
            cut_core::Clip::Media(media) => Some(media),
            _ => None,
        })
        .expect("unlocked dub created a media clip");
    assert_eq!(dubbed.asset, dub_asset);
    assert_eq!([dubbed.src_in_ms, dubbed.src_out_ms], [100, 600]);
}

async fn drafted_trim_fixture(root: &std::path::Path, name: &str) -> (AppState, String) {
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":name,"dir":root.join(format!("{name}.cutproj"))}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "project setup: {:?}", created.error);
    {
        let mut guard = state.project.write().await;
        guard.as_mut().unwrap().record_import(
            Some("a1".into()),
            cut_core::Asset {
            full_file_digest: None,
                path: "/fixture/clip.mp4".into(),
                hash: format!("sha256:{name}"),
                probe: Some(json!({"kind":"video","width":320,"height":180,"duration_ms":2000,"has_audio":false})),
                transcript: None,
                perception: None,
                proxy: None,
                filmstrip: None,
            }, test_actor(), None,
        ).unwrap();
    }
    let inserted = dispatch(
        &state,
        "edit.insert",
        json!({"asset":"a1","track":"v1","at_ms":0,"src_range_ms":[0,2000],"ripple":false}),
        test_actor(),
    )
    .await;
    assert!(inserted.ok, "clip setup: {:?}", inserted.error);
    assert_eq!(inserted.result.as_ref().unwrap()["clip_id"], "c1");
    let comment = dispatch(
        &state,
        "comment.add",
        json!({"at_ms":500,"text":"shorten this clip"}),
        test_actor(),
    )
    .await;
    assert!(comment.ok, "comment setup: {:?}", comment.error);
    let id = comment.result.unwrap()["comment"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let draft = dispatch(
        &state,
        "comment.draft",
        json!({"comment_id":id}),
        test_actor(),
    )
    .await;
    assert!(draft.ok, "draft setup: {:?}", draft.error);
    assert_eq!(draft.result.as_ref().unwrap()["status"], "completed");
    (state, id)
}

#[tokio::test]
async fn autopilot_surfaces_a_locked_reviewed_trim_before_starting_its_job() {
    autopilot_surfaces_a_locked_reviewed_trim_before_starting_its_job_case().await;
}

pub(super) async fn autopilot_surfaces_a_locked_reviewed_trim_before_starting_its_job_case() {
    let _env = JUDGE_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _agent_env = lock_agent_cli_env();
    let _adapter_python = TestAdapterPythonEnv::install();
    let root = tempfile::tempdir().unwrap();
    let stub = root.path().join("draft.py");
    std::fs::write(&stub, "import sys,json\nsys.stdin.read()\nprint(json.dumps({'status':'completed','backend':{'provider':'stub'},'draft':{'verbs':[{'verb':'edit.trim','args':{'clip':'c1','src_out_ms':1000,'linked':False}}],'rationale':'shorten the reviewed clip','confidence':0.9},'reason':None}))\n").unwrap();
    let _draft_env = ScopedEnv::set(&[("CUTD_DRAFT_ADAPTER", &stub)]);
    let (locked, comment_id) = drafted_trim_fixture(root.path(), "autopilot-locked").await;
    let lock = dispatch(
        &locked,
        "edit.track_lock",
        json!({"track":"v1","on":true}),
        test_actor(),
    )
    .await;
    assert!(lock.ok, "lock setup: {:?}", lock.error);
    let before = {
        let guard = locked.project.read().await;
        guard
            .as_ref()
            .unwrap()
            .project
            .track("v1")
            .unwrap()
            .clips
            .clone()
    };
    let refusal = dispatch(
        &locked,
        "autopilot.run",
        json!({"comment_id":comment_id,"policy":"preview"}),
        test_actor(),
    )
    .await;
    assert!(!refusal.ok, "autopilot concealed a locked reviewed trim");
    let error = refusal.error.unwrap();
    assert_eq!(error.code, "conflict", "{error:?}");
    assert!(
        error.cause.contains("locked") && error.cause.contains("v1"),
        "{error:?}"
    );
    let action = error.suggested_action.as_deref().unwrap_or("");
    assert!(
        action.contains("edit.track_lock") && action.contains("checkpoint"),
        "{error:?}"
    );
    let guard = locked.project.read().await;
    assert_eq!(
        guard.as_ref().unwrap().project.track("v1").unwrap().clips,
        before
    );
    drop(guard);
    assert!(
        !locked.jobs.list().iter().any(|job| job.kind == "autopilot"),
        "refused reviewed edit started autopilot job"
    );

    let (open, comment_id) = drafted_trim_fixture(root.path(), "autopilot-open").await;
    let admitted = dispatch(
        &open,
        "autopilot.run",
        json!({"comment_id":comment_id,"policy":"preview"}),
        test_actor(),
    )
    .await;
    assert!(admitted.ok, "unlocked reviewed trim: {:?}", admitted.error);
    assert!(admitted.result.as_ref().unwrap()["job_id"].is_string());
    let guard = open.project.read().await;
    let clip = &guard.as_ref().unwrap().project.track("v1").unwrap().clips[0];
    let cut_core::Clip::Media(clip) = clip else {
        panic!("reviewed trim lost the media clip")
    };
    assert_eq!(
        clip.src_out_ms, 1000,
        "unlocked autopilot did not apply its reviewed edit"
    );
}
