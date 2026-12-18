//! Exercise the public Motion job verbs with only the external CLI replaced.
use super::*;
use crate::motion_runtime::{motion_caller_id, ENV_MOTION_CLI};
use std::fs;

// Use a native executable on both Windows and Unix. Record each argv before
// serving the next fixture so a missing, repeated or cross-caller call fails.
fn install_cli(root: &Path) {
    let source = root.join("motion.rs");
    let cli = root.join(format!("motion{}", std::env::consts::EXE_SUFFIX));
    fs::write(
        &source,
        r#"
use std::{env, fs, io::Write};
fn main() {
    let exe = env::current_exe().unwrap();
    let mut log = fs::OpenOptions::new().create(true).append(true)
        .open(exe.with_extension("args")).unwrap();
    writeln!(log, "{}", env::args().skip(1).collect::<Vec<_>>().join("\0")).unwrap();
    println!("{}", fs::read_to_string(exe.with_extension("json")).unwrap());
}
"#,
    )
    .unwrap();
    let compiled =
        std::process::Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .arg("--edition=2021")
            .arg(&source)
            .arg("-o")
            .arg(&cli)
            .output()
            .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    std::env::set_var(ENV_MOTION_CLI, cli);
}

async fn query(
    root: &Path,
    state: &AppState,
    verb: &str,
    args: Value,
    expected_argv: &[&str],
    envelope: Value,
) -> VerbResult {
    fs::write(root.join("motion.json"), envelope.to_string()).unwrap();
    let reply = dispatch(state, verb, args, test_actor()).await;
    let log = root.join("motion.args");
    let actual = fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(
        actual,
        format!("{}\n", expected_argv.join("\0")),
        "{verb}: {:?}",
        reply.error
    );
    fs::remove_file(log).unwrap();
    reply
}

async fn open_project(state: &AppState, root: &Path, name: &str) -> String {
    let dir = root.join(format!("{name}.cutproj"));
    let reply = dispatch(
        state,
        "project.create",
        json!({"dir":dir,"name":name}),
        test_actor(),
    )
    .await;
    assert!(reply.ok, "{:?}", reply.error);
    motion_caller_id(&dir.canonicalize().unwrap())
}

fn public_jobs() -> Vec<Value> {
    let mut jobs = vec![
        json!({"jobId":"cut:waiting","state":"pending","lifecycle":"pending","outcome":null,
         "pollAfterMs":3000,"receiptAvailable":false}),
        json!({"jobId":"cut:render","state":"running","lifecycle":"running","outcome":null,
         "startedAtMs":10,"queueWaitMs":9,"pollAfterMs":1500,"receiptAvailable":false}),
        json!({"jobId":"cut:live","state":"running","lifecycle":"running","outcome":null,
         "startedAtMs":12,"queueWaitMs":11,"pollAfterMs":2000,"receiptAvailable":false}),
        json!({"jobId":"cut:done","state":"succeeded","lifecycle":"ended","outcome":"succeeded",
         "endedAtMs":30,"durationMs":20,"queueWaitMs":9,"receiptAvailable":true}),
        json!({"jobId":"cut:failed","state":"failed","lifecycle":"ended","outcome":"failed",
         "error":{"code":"render_failed","message":"Render failed","retryable":false},"receiptAvailable":false}),
        json!({"jobId":"cut:stopped","state":"cancelled","lifecycle":"ended","outcome":"cancelled",
         "cancellation":{"requestedBy":"operator","reason":"Stopped"},"receiptAvailable":false}),
        json!({"jobId":"cut:skipped","state":"skipped","lifecycle":"ended","outcome":"skipped",
         "skip":{"code":"already_satisfied"},"receiptAvailable":false}),
    ];
    for job in &mut jobs {
        job["schema"] = json!("shellx-motion/job-status@1");
        job["lane"] = json!("ffmpeg");
        job["operation"] = json!("render.final");
        job["createdAtMs"] = json!(1);
        job["warnings"] = json!(["Fixture warning"]);
    }
    jobs
}

// Add private transport fields to the expected public records. Only a
// receipt path, never a precomputed availability flag, comes from Motion.
fn upstream(job: &Value, caller: &str) -> Value {
    let mut raw = job.clone();
    let has_receipt = raw
        .as_object_mut()
        .unwrap()
        .remove("receiptAvailable")
        .unwrap();
    if has_receipt.as_bool().unwrap() {
        raw["receiptPath"] = json!("/private/motion/receipt.json");
    }
    raw["callerId"] = json!(caller);
    raw["registryRoot"] = json!("/private/motion/jobs");
    if raw["lifecycle"] != "ended" {
        raw["pid"] = json!(31415);
    }
    raw
}

#[tokio::test]
async fn list_and_poll_in_active_project() {
    if private_home::run_with_private_home(
        "dispatch::tests::motion_job_queries::list_and_poll_in_active_project",
    ) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    install_cli(root);
    let state = AppState::new();
    let get = json!({"job_id":"cut:render"});
    for (name, args) in [
        ("motion.job.list", json!({})),
        ("motion.job.get", get.clone()),
    ] {
        let reply = dispatch(&state, name, args, test_actor()).await;
        assert_eq!(reply.error.unwrap().code, error_codes::NO_PROJECT);
    }
    let caller = open_project(&state, root, "first").await;
    for (name, args) in [
        ("motion.job.list", json!({"all_callers":true})),
        (
            "motion.job.get",
            json!({"job_id":"cut:render","caller_id":"other"}),
        ),
    ] {
        let reply = dispatch(&state, name, args, test_actor()).await;
        assert_eq!(reply.error.unwrap().code, error_codes::INVALID_ARGS);
    }
    assert!(!root.join("motion.args").exists());

    let jobs = public_jobs();
    let raw: Vec<_> = jobs.iter().map(|job| upstream(job, &caller)).collect();
    let list = query(
        root,
        &state,
        "motion.job.list",
        json!({"limit":10}),
        &["job", "list", "--limit", "10", "--caller-id", &caller],
        json!({"ok":true,"jobs":raw,"registryRoot":"/private/motion/jobs"}),
    )
    .await;
    assert!(list.ok, "{:?}", list.error);
    assert_eq!(
        list.result.unwrap(),
        json!({
            "schema":"shellx-cut/motion-job-list@1","caller_scope":"active-project",
            "job_count":7,"in_flight_count":3,
            "state_counts":{"pending":1,"running":2,"succeeded":1,"failed":1,"cancelled":1,"skipped":1},
            "jobs":jobs
        })
    );

    // Poll the same job twice. The second response must lose pollAfterMs
    // altogether, including any stale value from the first response.
    let mut finished = jobs[3].clone();
    finished["jobId"] = json!("cut:render");
    for job in [&jobs[1], &finished] {
        let reply = query(
            root,
            &state,
            "motion.job.get",
            get.clone(),
            &["job", "get", "cut:render", "--caller-id", &caller],
            json!({"ok":true,"job":upstream(job, &caller)}),
        )
        .await;
        assert!(reply.ok, "{:?}", reply.error);
        assert_eq!(
            reply.result.unwrap(),
            json!({
                "schema":"shellx-cut/motion-job-query@1","caller_scope":"active-project","job":job
            })
        );
    }

    let other = open_project(&state, root, "second").await;
    assert_ne!(other, caller);
    let empty = query(
        root,
        &state,
        "motion.job.list",
        json!({}),
        &["job", "list", "--caller-id", &other],
        json!({"ok":true,"jobs":[]}),
    )
    .await;
    assert!(empty.ok, "{:?}", empty.error);
    assert_eq!(
        empty.result.unwrap(),
        json!({
            "schema":"shellx-cut/motion-job-list@1","caller_scope":"active-project",
            "job_count":0,"in_flight_count":0,
            "state_counts":{"pending":0,"running":0,"succeeded":0,"failed":0,"cancelled":0,"skipped":0},
            "jobs":[]
        })
    );
    let denied = query(
        root,
        &state,
        "motion.job.get",
        get,
        &["job", "get", "cut:render", "--caller-id", &other],
        json!({"ok":false,"error":{"code":"job_not_visible","message":"Owned by another project"}}),
    )
    .await;
    assert_eq!(denied.error.unwrap().code, error_codes::JOB_NOT_VISIBLE);
}
