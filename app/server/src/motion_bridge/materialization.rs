//! Project-bound entry points for Motion template and script materialization.

use super::*;
use crate::project_materialization::{ProjectMaterialization, ProjectMaterializationPin};

#[derive(serde::Deserialize)]
struct TemplateInput {
    #[serde(default)]
    template: Option<String>,
    #[serde(default)]
    params: Map<String, Value>,
    #[serde(default)]
    policy: Option<String>,
    #[serde(default)]
    out_dir: Option<String>,
    #[serde(default)]
    at_ms: Option<u64>,
    #[serde(default)]
    track: Option<String>,
    #[serde(default)]
    duration_ms: Option<u64>,
    #[serde(default)]
    dry_run_render: Option<bool>,
    #[serde(default)]
    checkpoint: Option<bool>,
    #[serde(default)]
    rationale: Option<String>,
    #[serde(default)]
    job_id: Option<String>,
}

impl TemplateInput {
    fn parse(args: Value) -> Result<Self, CutError> {
        let input: Self = parse_motion_input("motion.template_to_cut", args)?;
        input.policy()?;
        Ok(input)
    }

    fn policy(&self) -> Result<MotionPolicy, CutError> {
        MotionPolicy::parse("motion.template_to_cut", self.policy.as_deref())
    }

    async fn build(self, state: &AppState) -> Result<MotionTemplateRequest, CutError> {
        let policy = self.policy()?;
        let template = self
            .template
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_TEMPLATE_ALIAS.to_string());
        let source = MotionSource::Template(&template);
        let (out_dir, caller_scope) =
            motion_output_paths(state, self.out_dir, source, policy).await;
        Ok(MotionTemplateRequest {
            template,
            params: self.params,
            policy,
            out_dir,
            at_ms: self.at_ms.unwrap_or(0),
            track: self.track.unwrap_or_else(|| "v1".to_string()),
            duration_ms: self.duration_ms,
            dry_run_render: policy.dry_run_render(self.dry_run_render),
            checkpoint: self.checkpoint.unwrap_or(true),
            rationale: self.rationale,
            motion_job_id: self.job_id,
            caller_scope,
        })
    }
}

#[derive(serde::Deserialize)]
struct ScriptInput {
    #[serde(default)]
    script: Option<Value>,
    #[serde(default)]
    script_path: Option<String>,
    #[serde(default)]
    policy: Option<String>,
    #[serde(default)]
    out_dir: Option<String>,
    #[serde(default)]
    at_ms: Option<u64>,
    #[serde(default)]
    track: Option<String>,
    #[serde(default)]
    duration_ms: Option<u64>,
    #[serde(default)]
    dry_run_render: Option<bool>,
    #[serde(default)]
    checkpoint: Option<bool>,
    #[serde(default)]
    rationale: Option<String>,
    #[serde(default)]
    job_id: Option<String>,
}

impl ScriptInput {
    fn parse(args: Value) -> Result<Self, CutError> {
        let input: Self = parse_motion_input("motion.script_to_cut", args)?;
        let script_path = input
            .script_path
            .as_deref()
            .filter(|value| !value.trim().is_empty());
        if input.script.is_some() == script_path.is_some() {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "motion.script_to_cut requires exactly one of script or script_path",
                "the request supplied both script forms or neither one",
            )
            .with_suggested_action(
                "Pass exactly one of script or script_path to motion.script_to_cut.",
            ));
        }
        input.policy()?;
        Ok(input)
    }

    fn policy(&self) -> Result<MotionPolicy, CutError> {
        MotionPolicy::parse("motion.script_to_cut", self.policy.as_deref())
    }

    async fn build(self, state: &AppState) -> Result<MotionScriptRequest, CutError> {
        let policy = self.policy()?;
        let script_path = self
            .script_path
            .filter(|value| !value.trim().is_empty())
            .map(PathBuf::from);
        let default_leaf = self
            .script
            .as_ref()
            .and_then(|script| script.get("id"))
            .and_then(Value::as_str)
            .map(safe_fragment)
            .unwrap_or_else(|| "scripted_video".to_string());
        let source = MotionSource::Script(&default_leaf);
        let (out_dir, caller_scope) =
            motion_output_paths(state, self.out_dir, source, policy).await;
        Ok(MotionScriptRequest {
            script: self.script,
            script_path,
            policy,
            out_dir,
            at_ms: self.at_ms.unwrap_or(0),
            track: self.track.unwrap_or_else(|| "v1".to_string()),
            duration_ms: self.duration_ms,
            dry_run_render: policy.dry_run_render(self.dry_run_render),
            checkpoint: self.checkpoint.unwrap_or(true),
            rationale: self.rationale,
            motion_job_id: self.job_id,
            caller_scope,
        })
    }
}

/// Public verb: motion.template_to_cut.
pub(crate) async fn motion_template_to_cut(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    motion_template_to_cut_materialized(state, args, actor, None).await
}

/// Generate holds an already-verified transition through its own adapter wait.
pub(crate) async fn motion_template_to_cut_under_materialization(
    state: &AppState,
    args: Value,
    actor: Actor,
    materialization: &ProjectMaterialization<'_>,
) -> Result<VerbResult, CutError> {
    motion_template_to_cut_materialized(state, args, actor, Some(materialization)).await
}

async fn motion_template_to_cut_materialized(
    state: &AppState,
    args: Value,
    actor: Actor,
    materialization: Option<&ProjectMaterialization<'_>>,
) -> Result<VerbResult, CutError> {
    // Validation is state-free, so an Insert pins before defaults read a project.
    let input = TemplateInput::parse(args)?;
    let direct_materialization = direct_materialization(
        state,
        input.policy()? == MotionPolicy::Insert,
        materialization.is_some(),
    )
    .await?;
    let _materialization = materialization.or(direct_materialization.as_ref());
    let request = input.build(state).await?;
    let connector = run_motion_template_connector(&request).await?;
    match request.policy {
        MotionPolicy::Preview => Ok(VerbResult::ok(motion_preview_result(&request, connector))),
        MotionPolicy::Insert => {
            apply_motion_template_insert(state, request, connector, actor).await
        }
    }
}

/// Public verb: motion.script_to_cut.
pub(crate) async fn motion_script_to_cut(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    motion_script_to_cut_materialized(state, args, actor, None).await
}

/// Generate uses this only while it already owns the project materialization.
pub(crate) async fn motion_script_to_cut_under_materialization(
    state: &AppState,
    args: Value,
    actor: Actor,
    materialization: &ProjectMaterialization<'_>,
) -> Result<VerbResult, CutError> {
    motion_script_to_cut_materialized(state, args, actor, Some(materialization)).await
}

async fn motion_script_to_cut_materialized(
    state: &AppState,
    args: Value,
    actor: Actor,
    materialization: Option<&ProjectMaterialization<'_>>,
) -> Result<VerbResult, CutError> {
    // Validation is state-free, so an Insert pins before defaults read a project.
    let input = ScriptInput::parse(args)?;
    let direct_materialization = direct_materialization(
        state,
        input.policy()? == MotionPolicy::Insert,
        materialization.is_some(),
    )
    .await?;
    let _materialization = materialization.or(direct_materialization.as_ref());
    let request = input.build(state).await?;
    let script_path = materialize_motion_script(&request).await?;
    let connector = run_motion_script_connector(&request, &script_path).await?;
    match request.policy {
        MotionPolicy::Preview => Ok(VerbResult::ok(motion_script_preview_result(
            &request,
            &script_path,
            connector,
        ))),
        MotionPolicy::Insert => {
            apply_motion_script_insert(state, request, script_path, connector, actor).await
        }
    }
}

async fn direct_materialization<'a>(
    state: &'a AppState,
    inserting: bool,
    caller_owns_materialization: bool,
) -> Result<Option<ProjectMaterialization<'a>>, CutError> {
    if !inserting || caller_owns_materialization {
        return Ok(None);
    }
    let materialization = ProjectMaterializationPin::capture(state, "Motion")
        .await?
        .lock_verified(state)
        .await?;
    #[cfg(all(test, unix))]
    wait_for_motion_request_build_gate().await;
    Ok(Some(materialization))
}

#[cfg(all(test, unix))]
#[derive(Clone)]
pub(crate) struct MotionRequestBuildGate {
    pub project_pinned: std::sync::Arc<tokio::sync::Notify>,
    pub continue_after_pin: std::sync::Arc<tokio::sync::Notify>,
}

#[cfg(all(test, unix))]
impl MotionRequestBuildGate {
    pub(crate) fn new() -> Self {
        Self {
            project_pinned: std::sync::Arc::new(tokio::sync::Notify::new()),
            continue_after_pin: std::sync::Arc::new(tokio::sync::Notify::new()),
        }
    }
}

#[cfg(all(test, unix))]
static MOTION_REQUEST_BUILD_GATE: std::sync::OnceLock<
    std::sync::Mutex<Option<MotionRequestBuildGate>>,
> = std::sync::OnceLock::new();

#[cfg(all(test, unix))]
pub(crate) fn install_motion_request_build_gate(value: Option<MotionRequestBuildGate>) {
    *MOTION_REQUEST_BUILD_GATE
        .get_or_init(|| std::sync::Mutex::new(None))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = value;
}

#[cfg(all(test, unix))]
async fn wait_for_motion_request_build_gate() {
    let value = MOTION_REQUEST_BUILD_GATE
        .get_or_init(|| std::sync::Mutex::new(None))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if let Some(value) = value {
        value.project_pinned.notify_one();
        value.continue_after_pin.notified().await;
    }
}

#[tokio::test]
async fn motion_output_defaults_follow_project_policy_and_source() -> Result<(), CutError> {
    let tmp = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project = cut_core::ProjectStore::create(tmp.path(), "Motion", None)?;
    let dir = project.dir.clone();
    let fallback = std::env::temp_dir().join("shellx-cut");
    for (store, root) in [(None, &fallback), (Some(project), &dir)] {
        let has_project = store.is_some();
        *state.project.write().await = store;
        for policy in ["preview", "insert"] {
            if !has_project && policy == "insert" {
                continue;
            }
            let template_args = json!({"policy": policy, "template": "Title / A"});
            let script_args =
                json!({"policy": policy, "script": {"id": "Title / A"}, "out_dir": " "});
            let template = TemplateInput::parse(template_args)?.build(&state).await?;
            let script = ScriptInput::parse(script_args)?.build(&state).await?;
            assert_eq!(template.dry_run_render, policy == "preview");
            assert_eq!(script.dry_run_render, policy == "preview");
            let motion = root.join("motion");
            let scripts = motion.join("script-to-cut");
            assert_eq!(template.out_dir, motion.join(policy).join("title_a"));
            assert_eq!(script.out_dir, scripts.join(policy).join("title_a"));
            for (output, scope) in [
                (template.out_dir, template.caller_scope),
                (script.out_dir, script.caller_scope),
            ] {
                assert_eq!(&scope, if has_project { &dir } else { &output });
            }
        }
    }
    let script = ScriptInput::parse(json!({"script_path": "input.json", "out_dir": tmp.path()}))?
        .build(&state)
        .await?;
    assert_eq!(script.out_dir, tmp.path());
    assert_eq!(script.caller_scope, dir);
    Ok(())
}
