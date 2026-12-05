use super::*;

/// Project + manufactured receipt + dummy render output. render.final
/// needs real media; the judge WIRING only needs a persisted receipt and
/// a file at output_path — manufacturing both keeps the test hermetic.
/// The judge fixture render's bytes and their content hash, as render.final
/// records it on the receipt.
const JUDGE_FIXTURE_RENDER: &[u8] = b"fake-render-bytes";
pub(super) const JUDGE_FIXTURE_HASH: &str =
    "sha256:9800009253ab3c9d7917aedfb1aa713379d2b751281deaca8a64c21438baea03";

pub(super) async fn judge_fixture(dir: &std::path::Path) -> (AppState, PathBuf) {
    let state = AppState::new();
    let proj = dir.join("t.cutproj");
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"t","dir": &proj}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);
    let receipts = proj.join("receipts");
    std::fs::create_dir_all(&receipts).unwrap();
    let render = proj.join("exports/render_001.mp4");
    std::fs::create_dir_all(render.parent().unwrap()).unwrap();
    std::fs::write(&render, JUDGE_FIXTURE_RENDER).unwrap();
    let receipt = cut_core::RenderReceipt {
        render_id: "render_001".into(),
        ts: OpRecord::now_ts(),
        output_path: render.display().to_string(),
        output_hash: JUDGE_FIXTURE_HASH.into(),
        duration_ms: 1000,
        preset: "standard".into(),
        at_op: "op_000001".into(),
        checks: vec![],
        pass: false,
        judge: None,
        fix_actions: vec![],
        encode: None,
        outcome: None,
        export_checks: None,
    };
    let rpath = receipts.join("render_001.json");
    std::fs::write(&rpath, serde_json::to_string_pretty(&receipt).unwrap()).unwrap();
    (state, rpath)
}

#[tokio::test]
async fn review_copy_refuses_a_sampled_render_receipt_before_copying() {
    let dir = tempfile::tempdir().unwrap();
    let (state, receipt_path) = judge_fixture(dir.path()).await;
    let mut receipt: cut_core::RenderReceipt =
        serde_json::from_slice(&std::fs::read(&receipt_path).unwrap()).unwrap();
    receipt.output_hash = format!("sha256s:{}", "0".repeat(64));
    std::fs::write(&receipt_path, serde_json::to_vec(&receipt).unwrap()).unwrap();
    let result = dispatch(&state, "comment.export", json!({}), test_actor()).await;
    assert!(
        !result.ok,
        "a sampled receipt cannot authorize a raw review copy"
    );
    assert!(result.error.unwrap().cause.contains("complete file check"));
    let project = receipt_path.parent().unwrap().parent().unwrap();
    assert!(!project.join("exports/review_render_001.mp4").exists());
}
