//! generate_handlers.rs - verb handlers for the native Generate workspace.
//!
//! Keep dispatcher glue thin: domain catalog/IR lives in generate.rs, while
//! public verb handlers live in this owning module.

use crate::dispatch::adapter_python::{
    apply_adapter_python_policy, resolve_adapter_runtime, AdapterRuntime,
};
use crate::dispatch::{
    build_shape_spec, build_title_spec, dispatch_send, no_project, ShapeArgs, TitleArgs,
    ENV_ADAPTER_PYTHON,
};
use crate::generate;
use crate::jobs::{run_owned, ProcessControl, ProcessTermination};
use crate::state::AppState;
use cut_core::{error_codes, Actor, CutError, VerbResult};
use serde_json::{json, Map, Value};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use crate::project_materialization::{ProjectMaterialization, ProjectMaterializationPin};

mod adapter_projection;
pub(crate) mod motion_sanitize;
mod preview_output;

use adapter_projection::{
    canonical_storyboard_brief_field, is_clean_content_str, project_adapter_backend,
    project_generate_prompt_plan, project_generate_storyboard, project_storyboard_brief_fields,
};
#[cfg(test)]
use motion_sanitize::MOTION_WARNING_UNSUPPORTED;
#[cfg(test)]
use motion_sanitize::{sanitize_motion_generate_result, MOTION_WARNING_PREVIEW};
use motion_sanitize::{
    sanitize_motion_generate_result_with_roots, MotionPathRoots, MOTION_WARNING_INSERT,
    MOTION_WARNING_PREVIEW as MOTION_PREVIEW_WARN,
};

pub(crate) fn json_args_parse_cause(
    subject: &str,
    category: serde_json::error::Category,
) -> String {
    use serde_json::error::Category;
    match category {
        Category::Eof => format!("{subject} JSON ended unexpectedly"),
        Category::Io => format!("{subject} could not be read"),
        Category::Syntax => format!("{subject} are not valid JSON"),
        Category::Data => format!("{subject} did not match the expected fields or types"),
    }
}

pub(crate) fn invalid_choice_error(verb: &str, field: &str, allowed: &[&str]) -> CutError {
    let list = if allowed.len() > 1 {
        let (last, head) = allowed.split_last().expect("non-empty allowed list");
        format!("{}, or {last}", head.join(", "))
    } else {
        allowed.join(", ")
    };
    CutError::new(
        error_codes::INVALID_ARGS,
        format!("invalid {verb} {field}"),
        format!("{field} must be {list}"),
    )
    .with_suggested_action(format!("Pass {field} {list} to {verb}."))
}

pub(crate) fn parse_motion_input<T: serde::de::DeserializeOwned>(
    verb: &str,
    args: Value,
) -> Result<T, CutError> {
    serde_json::from_value(args).map_err(|e| {
        CutError::new(
            error_codes::INVALID_ARGS,
            format!("{verb} arguments are invalid"),
            json_args_parse_cause(&format!("{verb} arguments"), e.classify()),
        )
        .with_suggested_action(format!("Check the {verb} argument types and try again."))
    })
}

fn parse_args<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, CutError> {
    serde_json::from_value(args).map_err(|e| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "verb args did not match the schema",
            json_args_parse_cause("verb arguments", e.classify()),
        )
        .with_suggested_action("GET /api/verbs shows the args schema for every verb")
    })
}

pub(crate) fn is_catalog_id_shape(id: &str) -> bool {
    if id.is_empty() || id.len() > 80 {
        return false;
    }
    let mut segments = id.split('.');
    let Some(first) = segments.next() else {
        return false;
    };
    let Some(second) = segments.next() else {
        return false;
    };
    std::iter::once(first)
        .chain(std::iter::once(second))
        .chain(segments)
        .all(|seg| {
            !seg.is_empty()
                && seg
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
                && seg.as_bytes()[0].is_ascii_alphanumeric()
                && seg.as_bytes()[seg.len() - 1].is_ascii_alphanumeric()
        })
}

fn generate_not_found(id: &str) -> CutError {
    let message = if is_catalog_id_shape(id) {
        format!("no generate template '{id}'")
    } else {
        "no generate template for that Generate template id".to_string()
    };
    CutError::new(
        error_codes::NOT_FOUND,
        message,
        "the requested template id is not in the catalog",
    )
    .with_suggested_action("Call generate.list and choose a template id from the results.")
}

fn validate_generate_filter(field: &str, value: &str, allowed: &[&str]) -> Result<(), CutError> {
    if allowed.contains(&value) {
        Ok(())
    } else {
        Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("invalid {field}"),
            format!("the requested {field} is not supported"),
        )
        .with_suggested_action(format!("Choose {field} from: {}.", allowed.join(", "))))
    }
}

/// One catalog-summary JSON per template. `motion_ok` is the ONE-per-call
/// `motion_bridge::motion_available()` probe: motion-kind templates render
/// through the separate ShellX Motion CLI, so on a machine without it they
/// carry `available:false` — the UI can grey them out and the prompt/
/// storyboard planner adapters are instructed to never choose them (a plan
/// that cannot preview/insert is a confusing failure, not honesty).
fn generate_summary_json(t: &generate::GenerateTemplate, motion_ok: bool) -> Value {
    json!({
        "id": t.id,
        "source": t.source,
        "kind": t.kind,
        "title": t.title,
        "summary": t.summary,
        "tags": t.tags,
        "params": t.params,
        "capabilities": t.capabilities,
        "available": t.kind != "motion" || motion_ok,
    })
}

fn generate_template_json(t: &generate::GenerateTemplate) -> Value {
    json!({
        "id": t.id,
        "source": t.source,
        "kind": t.kind,
        "title": t.title,
        "summary": t.summary,
        "tags": t.tags,
        "params": t.params,
        "defaults": t.defaults,
        "capabilities": t.capabilities,
        "lowering": t.lowering,
        "verification": t.verification,
    })
}

pub(crate) fn validate_preview_dimension(
    label: &str,
    value: u32,
    max: u32,
) -> Result<u32, CutError> {
    if (64..=max).contains(&value) {
        Ok(value)
    } else {
        Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("generate.preview {label} must be between 64 and {max}"),
            format!("{label} is {value}, outside the supported range"),
        )
        .with_suggested_action(format!(
            "Pass {label} between 64 and {max} to generate.preview."
        )))
    }
}

pub(crate) fn generate_safe_id_fragment(id: &str) -> String {
    let mut safe: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    while safe.contains("__") {
        safe = safe.replace("__", "_");
    }
    safe = safe.trim_matches('_').to_string();
    if safe.is_empty() {
        safe = "template".to_string();
    }
    safe.truncate(96);
    safe
}

pub(crate) fn generate_preview_id(
    id: &str,
    args: &Value,
    width: u32,
    height: u32,
    frame_ms: u64,
) -> String {
    let safe = generate_safe_id_fragment(id);
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    args.to_string().hash(&mut hasher);
    width.hash(&mut hasher);
    height.hash(&mut hasher);
    frame_ms.hash(&mut hasher);
    format!("generate_preview_{safe}_{:016x}", hasher.finish())
}

pub(crate) fn generate_instance_id(id: &str, lowering_args: &Value, op_ids: &[String]) -> String {
    let safe = generate_safe_id_fragment(id);
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    lowering_args.to_string().hash(&mut hasher);
    op_ids.hash(&mut hasher);
    format!("gen_{safe}_{:016x}", hasher.finish())
}

fn push_unique_string(out: &mut Vec<String>, value: Option<&Value>) {
    match value {
        Some(Value::String(s)) if !s.is_empty() && !out.contains(s) => out.push(s.clone()),
        Some(Value::Array(values)) => {
            for value in values {
                push_unique_string(out, Some(value));
            }
        }
        _ => {}
    }
}

pub(crate) fn collect_generated_refs(result: &Value) -> (Vec<String>, Vec<String>) {
    let mut clips = Vec::new();
    let mut assets = Vec::new();
    for key in ["clip_id", "clip", "clips"] {
        push_unique_string(&mut clips, result.get(key));
    }
    for key in ["asset_id", "asset", "assets"] {
        push_unique_string(&mut assets, result.get(key));
    }
    if let Some(placed) = result.get("placed").and_then(|v| v.as_array()) {
        for item in placed {
            push_unique_string(&mut clips, item.get("clip_id"));
            push_unique_string(&mut assets, item.get("asset_id"));
        }
    }
    (clips, assets)
}

/// generate.list{} - discovery. Pure read (no project, no op, no checkpoint).
pub(crate) async fn generate_list(args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        source: Option<String>,
        #[serde(default)]
        query: Option<String>,
    }

    let a: Args = parse_args(args)?;
    let kind = a.kind.as_deref().unwrap_or("all");
    let source = a.source.as_deref().unwrap_or("all");
    validate_generate_filter(
        "kind",
        kind,
        &[
            "title", "caption", "shape", "motion", "social", "batch", "all",
        ],
    )?;
    validate_generate_filter("source", source, &["builtin", "project", "user", "all"])?;
    let query = a.query.unwrap_or_default().trim().to_lowercase();
    let motion_ok = crate::motion_bridge::motion_available();
    let templates: Vec<Value> = generate::registry()
        .templates
        .iter()
        .filter(|t| kind == "all" || t.kind == kind)
        .filter(|t| source == "all" || t.source == source)
        .filter(|t| {
            query.is_empty()
                || t.id.to_lowercase().contains(&query)
                || t.title.to_lowercase().contains(&query)
                || t.summary.to_lowercase().contains(&query)
                || t.tags.iter().any(|tag| tag.to_lowercase().contains(&query))
        })
        .map(|t| generate_summary_json(t, motion_ok))
        .collect();
    Ok(VerbResult::ok(json!({ "templates": templates })))
}

/// generate.describe{id} - full manifest for inspection before preview/insert.
/// Pure read; `NOT_FOUND` for an unknown id.
pub(crate) async fn generate_describe(args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        id: String,
    }
    let a: Args = parse_args(args)?;
    let t = generate::registry()
        .get(&a.id)
        .ok_or_else(|| generate_not_found(&a.id))?;
    Ok(VerbResult::ok(generate_template_json(t)))
}

fn schema_accepts_arg(state: &AppState, verb: &str, key: &str) -> bool {
    state
        .registry
        .get(verb)
        .and_then(|spec| spec.args.get("properties"))
        .and_then(|props| props.as_object())
        .map(|props| props.contains_key(key))
        .unwrap_or(false)
}

fn insert_lowering_arg_if_accepted(
    state: &AppState,
    verb: &str,
    args: &mut Value,
    key: &str,
    value: Option<Value>,
) {
    if value.is_none() || !schema_accepts_arg(state, verb, key) {
        return;
    }
    if let Some(obj) = args.as_object_mut() {
        obj.insert(key.to_string(), value.unwrap());
    }
}

fn is_motion_generate_lowering(verb: &str) -> bool {
    matches!(verb, "motion.template_to_cut" | "motion.script_to_cut")
}

/// generate.preview{id, params?, width?, height?, frame_ms?} — render one
/// non-mutating PNG evidence frame for title/shape-backed Generate templates.
/// No project is required; when a project is open the preview is served through
/// the existing `/frames/{file}` route.
pub(crate) async fn generate_preview(
    state: &AppState,
    args: Value,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        id: String,
        #[serde(default)]
        params: Map<String, Value>,
        width: Option<u32>,
        height: Option<u32>,
        frame_ms: Option<u64>,
    }

    let a: Args = parse_args(args)?;
    if a.width.is_some() != a.height.is_some() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "generate.preview width and height must be supplied together",
            "only one of width and height was supplied",
        )
        .with_suggested_action(
            "pass both width and height to generate.preview, or omit both to use the project size",
        ));
    }

    let project_info = {
        let guard = state.project.read().await;
        guard.as_ref().map(|store| {
            let s = &store.project.settings;
            (store.dir.clone(), s.width, s.height, s.fps)
        })
    };
    let (width, height, fps) = match (a.width, a.height) {
        (Some(w), Some(h)) => (
            validate_preview_dimension("width", w, 7_680)?,
            validate_preview_dimension("height", h, 4_320)?,
            project_info
                .as_ref()
                .map(|(_, _, _, fps)| *fps)
                .unwrap_or(30.0)
                .max(1.0),
        ),
        _ => project_info
            .as_ref()
            .map(|(_, w, h, fps)| ((*w).max(64), (*h).max(64), (*fps).max(1.0)))
            .unwrap_or((1_280, 720, 30.0)),
    };

    let template = generate::registry()
        .get(&a.id)
        .ok_or_else(|| generate_not_found(&a.id))?;
    let resolved = generate::resolve_params(template, &a.params)?;
    let duration_ms = generate::resolve_duration_ms(template, &resolved);
    let frame_ms = a
        .frame_ms
        .unwrap_or(duration_ms.saturating_mul(6) / 10)
        .min(duration_ms.saturating_sub(1));
    let lowering_args = generate::interpolate_args(template, &resolved, [0, duration_ms])?;

    if is_motion_generate_lowering(&template.lowering.verb) {
        return generate_motion_preview(
            state,
            project_info.as_ref().map(|(dir, _, _, _)| dir.as_path()),
            template,
            resolved,
            lowering_args,
            width,
            height,
            frame_ms,
        )
        .await;
    }

    let spec = match template.lowering.verb.as_str() {
        "title.add" => {
            let title_args: TitleArgs =
                serde_json::from_value(lowering_args.clone()).map_err(|_| {
                    CutError::new(
                        error_codes::INVALID_ARGS,
                        "Could not prepare the title preview",
                        "The title preview arguments could not be applied.",
                    )
                    .with_suggested_action(format!(
                        "Report the failure with template id {}.",
                        template.id
                    ))
                })?;
            build_title_spec(&title_args, width, height, fps)?
        }
        "edit.add_shape" => {
            let shape_args: ShapeArgs =
                serde_json::from_value(lowering_args.clone()).map_err(|_| {
                    CutError::new(
                        error_codes::INVALID_ARGS,
                        "Could not prepare the shape preview",
                        "The shape preview arguments could not be applied.",
                    )
                    .with_suggested_action(format!(
                        "Report the failure with template id {}.",
                        template.id
                    ))
                })?;
            build_shape_spec(&shape_args, width, height, fps)?
        }
        other => {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                format!(
                    "generate.preview does not support template '{}'",
                    template.id
                ),
                format!("the template uses an unsupported preview type: {other}"),
            )
            .with_suggested_action(
                "Call generate.list and choose a template that supports preview.",
            ))
        }
    };

    let frame_idx = ((frame_ms as f64 / 1_000.0) * fps).round().max(0.0) as u32;
    let preview_id = generate_preview_id(&template.id, &lowering_args, width, height, frame_ms);
    let file_name = format!("{preview_id}.png");
    let (path, url) = if let Some((project_dir, _, _, _)) = project_info {
        (
            preview_output::project_preview_path(&project_dir, &file_name)?,
            Some(format!("/frames/{file_name}")),
        )
    } else {
        let out_dir = std::env::temp_dir()
            .join("shellx-cut")
            .join("generate-preview");
        std::fs::create_dir_all(&out_dir).map_err(|_| {
            CutError::new(
                error_codes::IO,
                "Could not create the preview folder",
                "Cut could not create the temporary preview folder.",
            )
            .with_suggested_action(
                "Check disk space and access to the temporary folder, then try the preview again.",
            )
        })?;
        (out_dir.join(&file_name), None)
    };
    let spec_for_render = spec.clone();
    let path_for_render = path.clone();
    tokio::task::spawn_blocking(move || {
        cut_media::title::render_frame_png(&spec_for_render, frame_idx, &path_for_render)
    })
    .await
    .map_err(|_| {
        CutError::new(
            error_codes::FFMPEG,
            "Could not render the preview",
            "The preview renderer stopped before completing the frame.",
        )
        .with_suggested_action(format!(
            "Try the preview again; report template {} if it continues.",
            template.id
        ))
    })?
    .map_err(|err| match err {
        cut_media::title::TitleError::SvgParse(_)
        | cut_media::title::TitleError::PngWrite(_)
        | cut_media::title::TitleError::PixmapAlloc(_, _) => CutError::new(
            error_codes::FFMPEG,
            "Could not render the preview",
            "The preview renderer could not write the preview frame.",
        )
        .with_suggested_action(format!(
            "Check the template settings and try again; report template {} if it continues.",
            template.id
        )),
        other => cut_media::title::title_error_to_cut_error(other),
    })?;

    let mut result = json!({
        "id": template.id,
        "preview_id": preview_id,
        "path": path,
        "mime": "image/png",
        "width": width,
        "height": height,
        "frame_ms": frame_ms,
        "params": resolved,
        "lowering": {
            "verb": template.lowering.verb,
            "args": lowering_args,
        },
        "supported": true,
        "warnings": [],
    });
    if let Some(url) = url {
        result["url"] = json!(url);
    }
    Ok(VerbResult::ok(result))
}

pub(crate) fn map_motion_cut_code(code: &str) -> CutError {
    let (message, cause, action) = match code {
        error_codes::RENDER_CANCELLED => (
            "ShellX Motion render was canceled",
            "The Motion render stopped before finishing.",
            "Start the Motion operation again if it is still needed.",
        ),
        error_codes::JOB_QUEUE_TIMEOUT => (
            "ShellX Motion could not start because the machine is busy",
            "Another Motion render did not finish before the queue deadline.",
            "Wait for another Motion render to finish, then try again.",
        ),
        error_codes::JOB_UNKNOWN | error_codes::JOB_EXPIRED | error_codes::JOB_NOT_VISIBLE => (
            "ShellX Motion could not find the requested job",
            "The Motion job is missing, expired, or belongs to another workspace.",
            "Try the Motion operation again in the current workspace.",
        ),
        error_codes::NOT_FOUND => (
            "ShellX Motion output was not found",
            "The Motion preview or rendered media could not be found.",
            "Check the Motion template and try again.",
        ),
        error_codes::INVALID_ARGS => (
            "ShellX Motion could not use these template settings",
            "The Motion template or arguments were rejected.",
            "Adjust the template settings and try again.",
        ),
        error_codes::NO_PROJECT => (
            "no project is open",
            "This operation requires an open project.",
            "Open or create a project, then try again.",
        ),
        error_codes::CONFLICT => (
            "The project changed before Motion could finish",
            "The active project or target changed while Motion was running.",
            "Review the open project and try again.",
        ),
        error_codes::IO => (
            "ShellX Motion could not read or write files",
            "A file access failure stopped the Motion operation.",
            "Check access and disk space in the project folder, then try again.",
        ),
        error_codes::FFMPEG => (
            "ShellX Motion could not finish rendering",
            "The media tool stopped with an error while rendering the Motion item.",
            "Check the video tool in Settings and try again.",
        ),
        _ => (
            "ShellX Motion could not complete the request",
            "The ShellX Motion CLI failed or returned an unreadable reply.",
            "Check the ShellX Motion installation and try again.",
        ),
    };
    CutError::new(code, message, cause).with_suggested_action(action)
}

pub(crate) fn map_motion_cut_error(error: CutError) -> CutError {
    map_motion_cut_code(&error.code)
}

fn has_outside_or_path_detail(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let has_win_drive = text
        .as_bytes()
        .windows(3)
        .any(|w| w[0].is_ascii_alphabetic() && w[1] == b':' && (w[2] == b'\\' || w[2] == b'/'));
    lower.contains("(os error ")
        || lower.contains("no such file or directory")
        || has_win_drive
        || text.contains('\\')
        || text.starts_with('/')
        || text.contains(" /")
        || text.contains("'/")
        || text.contains("\"/")
        || text.contains('<')
        || text.contains('\n')
        || text.contains('\r')
}

/// `error` is `missing_tool_error`'s refusal and `action` is its own fixed setup
/// step, word for word.
fn is_media_tool_setup_action(error: &CutError, action: &str) -> bool {
    error.code == error_codes::TOOL_MISSING
        && !error.carries_outside_text()
        && error.io_diagnostic.is_none()
        && action == cut_media::tool_setup::ffmpeg_setup_action()
}

pub(crate) fn sanitize_delegated_generate_error(error: CutError) -> CutError {
    if matches!(
        error.code.as_str(),
        error_codes::SIDECAR
            | error_codes::RENDER_CANCELLED
            | error_codes::JOB_QUEUE_TIMEOUT
            | error_codes::JOB_UNKNOWN
            | error_codes::JOB_EXPIRED
            | error_codes::JOB_NOT_VISIBLE
    ) {
        return map_motion_cut_error(error);
    }
    // An error that came from a file operation or external tool output carries
    // provenance, so its text is replaced whatever it looks like. The text
    // screen below only covers Cut-written errors that interpolated a path.
    let dirty = error.io_diagnostic.is_some()
        || error.carries_outside_text()
        || has_outside_or_path_detail(&error.message)
        || has_outside_or_path_detail(&error.cause)
        || error.suggested_action.as_deref().is_some_and(|action| {
            // The setup step of a missing ffmpeg/ffprobe is fixed text of
            // Cut's (it has `<ffmpeg>` / `<folder>` placeholders, no path
            // of the person's): the screen must not replace it.
            has_outside_or_path_detail(action) && !is_media_tool_setup_action(&error, action)
        });
    if !dirty {
        return error;
    }
    let code = error.code;
    let (message, cause, action) = match code.as_str() {
        error_codes::INVALID_ARGS => (
            "The generated item settings could not be used",
            "The requested parameters or output settings were rejected.",
            "Adjust the prompt or template settings and try again.",
        ),
        error_codes::NOT_FOUND => (
            "A required project or template resource was not found",
            "A needed asset, template, or project folder could not be found.",
            "Check the open project and template settings, then try again.",
        ),
        error_codes::NO_PROJECT => (
            "no project is open",
            "This operation requires an open project.",
            "Open or create a project, then try again.",
        ),
        error_codes::CONFLICT => (
            "The project state conflicted with the generated action",
            "The target track or project state prevented applying the item.",
            "Check the project tracks and state, then try again.",
        ),
        error_codes::FFMPEG => (
            "The preview or media renderer could not finish",
            "The media renderer stopped with an error.",
            "Check the video tool in Settings and try again.",
        ),
        _ => (
            "The project folder could not be accessed",
            "A file access check prevented writing or reading the generated output.",
            "Check access and disk space in the project folder, then try again.",
        ),
    };
    CutError::new(&code, message, cause).with_suggested_action(action)
}

async fn generate_motion_preview(
    state: &AppState,
    project_dir: Option<&Path>,
    template: &generate::GenerateTemplate,
    resolved: std::collections::BTreeMap<String, Value>,
    mut lowering_args: Value,
    width: u32,
    height: u32,
    frame_ms: u64,
) -> Result<VerbResult, CutError> {
    if !lowering_args.is_object() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!(
                "generate template '{}' lowered to non-object args",
                template.id
            ),
            "the template did not produce valid Motion settings",
        )
        .with_suggested_action(format!(
            "Report the failure with template id {}.",
            template.id
        )));
    }
    let preview_id = generate_preview_id(&template.id, &lowering_args, width, height, frame_ms);
    let out_dir = project_dir
        .map(|dir| {
            dir.join("motion")
                .join("generate-preview")
                .join(&preview_id)
        })
        .unwrap_or_else(|| {
            std::env::temp_dir()
                .join("shellx-cut")
                .join("motion")
                .join("generate-preview")
                .join(&preview_id)
        });
    if let Some(obj) = lowering_args.as_object_mut() {
        obj.insert("policy".to_string(), json!("preview"));
        obj.insert("out_dir".to_string(), json!(out_dir));
    }
    let motion = dispatch_send(
        state,
        template.lowering.verb.as_str(),
        lowering_args.clone(),
        Actor::system(),
    )
    .await;
    if !motion.ok {
        return Err(match motion.error {
            Some(err) => map_motion_cut_error(err),
            None => map_motion_cut_code(error_codes::SIDECAR),
        });
    }
    let mut motion_result = motion.result.clone().unwrap_or(Value::Null);
    let roots = MotionPathRoots::new(project_dir, Some(&out_dir));
    let warnings =
        sanitize_motion_generate_result_with_roots(&mut motion_result, MOTION_PREVIEW_WARN, &roots);
    let source_path = motion_result
        .get("preview")
        .and_then(|v| v.get("outputPath"))
        .and_then(|v| v.as_str())
        .or_else(|| {
            motion_result
                .get("connector")
                .and_then(|v| v.get("preview"))
                .and_then(|v| v.get("outputPath"))
                .and_then(|v| v.as_str())
        })
        .ok_or_else(|| {
            CutError::new(
                error_codes::SIDECAR,
                "Motion preview returned no PNG path",
                "Motion returned no path for the preview image",
            )
            .with_suggested_action(format!(
                "Try the preview again; report template {} if it continues.",
                template.id
            ))
        })?
        .to_string();
    let file_name = format!("{preview_id}.png");
    let (path, url) = if let Some(project_dir) = project_dir {
        let target =
            preview_output::copy_motion_preview(project_dir, Path::new(&source_path), &file_name)?;
        (target, Some(format!("/frames/{file_name}")))
    } else {
        (PathBuf::from(&source_path), None)
    };
    let mut result = json!({
        "id": template.id,
        "preview_id": preview_id,
        "path": path,
        "mime": "image/png",
        "width": width,
        "height": height,
        "frame_ms": frame_ms,
        "params": resolved,
        "lowering": {
            "verb": template.lowering.verb,
            "args": lowering_args,
        },
        "supported": true,
        "warnings": warnings,
        "motion": motion_result,
    });
    if let Some(url) = url {
        result["url"] = json!(url);
    }
    Ok(VerbResult::ok(result))
}

/// generate.insert{id, params?, at_ms?, track?, rationale?} — materialize a
/// Generate template through the normal native verb path. The Generate layer
/// records no custom op; replay remains owned by the checkpoint and lowered
/// native verbs (`title.add`, `edit.add_shape`, `captions.kinetic`).
pub(crate) async fn generate_insert(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    generate_insert_materialized(state, args, actor, None).await
}

async fn generate_insert_under_materialization(
    state: &AppState,
    args: Value,
    actor: Actor,
    materialization: &ProjectMaterialization<'_>,
) -> Result<VerbResult, CutError> {
    generate_insert_materialized(state, args, actor, Some(materialization)).await
}

async fn generate_insert_materialized(
    state: &AppState,
    args: Value,
    actor: Actor,
    materialization: Option<&ProjectMaterialization<'_>>,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        id: String,
        #[serde(default)]
        params: Map<String, Value>,
        #[serde(default)]
        at_ms: Option<u64>,
        #[serde(default)]
        track: Option<String>,
        #[serde(default)]
        rationale: Option<String>,
    }

    let a: Args = parse_args(args)?;
    let template = generate::registry()
        .get(&a.id)
        .ok_or_else(|| generate_not_found(&a.id))?;
    let resolved = generate::resolve_params(template, &a.params)?;
    let at_ms = a.at_ms.unwrap_or(0);
    let duration_ms = generate::resolve_duration_ms(template, &resolved);
    let mut lowering_args = generate::interpolate_args(
        template,
        &resolved,
        [at_ms, at_ms.saturating_add(duration_ms)],
    )?;
    if !lowering_args.is_object() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!(
                "generate template '{}' lowered to non-object args",
                template.id
            ),
            "the template did not produce valid insert settings",
        )
        .with_suggested_action(format!(
            "Report the failure with template id {}.",
            template.id
        )));
    }
    let lowering_verb = template.lowering.verb.as_str();
    if !matches!(
        lowering_verb,
        "title.add"
            | "edit.add_shape"
            | "captions.kinetic"
            | "motion.template_to_cut"
            | "motion.script_to_cut"
    ) {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!(
                "generate.insert does not support template '{}'",
                template.id
            ),
            format!("the template uses an unsupported insert type: {lowering_verb}"),
        )
        .with_suggested_action(
            "Call generate.list and choose a template that supports insertion.",
        ));
    }

    {
        let guard = state.project.read().await;
        crate::request_control::origin::ensure_current_origin(guard.as_ref())?;
        guard.as_ref().ok_or_else(no_project)?;
    }

    let direct_materialization = if materialization.is_none() {
        Some(
            ProjectMaterializationPin::capture(state, "Generate")
                .await?
                .lock_verified(state)
                .await?,
        )
    } else {
        None
    };
    let materialization = materialization
        .or(direct_materialization.as_ref())
        .expect("direct or caller-owned Generate materialization is present");

    let rationale = a
        .rationale
        .clone()
        .unwrap_or_else(|| format!("generate.insert {}", template.id));
    insert_lowering_arg_if_accepted(
        state,
        lowering_verb,
        &mut lowering_args,
        "rationale",
        Some(json!(rationale.clone())),
    );
    insert_lowering_arg_if_accepted(
        state,
        lowering_verb,
        &mut lowering_args,
        "track",
        a.track.clone().map(Value::String),
    );
    if is_motion_generate_lowering(lowering_verb) {
        insert_lowering_arg_if_accepted(
            state,
            lowering_verb,
            &mut lowering_args,
            "policy",
            Some(json!("insert")),
        );
        insert_lowering_arg_if_accepted(
            state,
            lowering_verb,
            &mut lowering_args,
            "checkpoint",
            Some(json!(false)),
        );
    }

    let checkpoint_name = format!("generate-{}-start", generate_safe_id_fragment(&template.id));
    let mut cp = dispatch_send(
        state,
        "project.checkpoint",
        json!({"name": checkpoint_name, "rationale": rationale}),
        actor.clone(),
    )
    .await;
    if !cp.ok {
        cp.error = cp.error.map(sanitize_delegated_generate_error);
        return Ok(cp);
    }
    let mut op_ids = cp.op_ids.clone().unwrap_or_default();
    let checkpoint = cp
        .result
        .as_ref()
        .and_then(|r| r.get("checkpoint"))
        .cloned()
        .unwrap_or(Value::Null);
    let checkpoint_id = checkpoint
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let native = match lowering_verb {
        "motion.template_to_cut" => {
            crate::motion_bridge::motion_template_to_cut_under_materialization(
                state,
                lowering_args.clone(),
                actor.clone(),
                materialization,
            )
            .await
            .unwrap_or_else(VerbResult::err)
        }
        "motion.script_to_cut" => crate::motion_bridge::motion_script_to_cut_under_materialization(
            state,
            lowering_args.clone(),
            actor.clone(),
            materialization,
        )
        .await
        .unwrap_or_else(VerbResult::err),
        _ => dispatch_send(state, lowering_verb, lowering_args.clone(), actor.clone()).await,
    };
    if !native.ok {
        if let Some(mut err) = native.error {
            if is_motion_generate_lowering(lowering_verb) {
                err = map_motion_cut_error(err);
                if !checkpoint_id.is_empty() {
                    err.suggested_action = Some(format!(
                        "project.revert{{to:\"{checkpoint_id}\"}} removes the checkpoint from this failed generate.insert attempt"
                    ));
                }
                return Err(err);
            }
            err = sanitize_delegated_generate_error(err);
            if !checkpoint_id.is_empty() && err.suggested_action.is_none() {
                err.suggested_action = Some(format!(
                    "project.revert{{to:\"{checkpoint_id}\"}} removes the checkpoint from this failed generate.insert attempt"
                ));
            }
            return Err(err);
        }
        if is_motion_generate_lowering(lowering_verb) {
            return Err(map_motion_cut_code(error_codes::SIDECAR));
        }
        return Ok(native);
    }
    op_ids.extend(native.op_ids.clone().unwrap_or_default());
    let mut native_result = native.result.clone().unwrap_or(Value::Null);
    if is_motion_generate_lowering(lowering_verb) {
        let project_dir = {
            let guard = state.project.read().await;
            guard.as_ref().map(|store| store.dir.clone())
        };
        let out_dir = lowering_args
            .get("out_dir")
            .and_then(Value::as_str)
            .map(PathBuf::from);
        let roots = MotionPathRoots::new(project_dir.as_deref(), out_dir.as_deref());
        sanitize_motion_generate_result_with_roots(
            &mut native_result,
            MOTION_WARNING_INSERT,
            &roots,
        );
    }
    let (clips, assets) = collect_generated_refs(&native_result);
    let instance_id = generate_instance_id(&template.id, &lowering_args, &op_ids);
    let restore_hint = if checkpoint_id.is_empty() {
        "project.undo reverts the generated native op".to_string()
    } else {
        format!("project.revert{{to:\"{checkpoint_id}\"}} undoes this generated insert")
    };

    Ok(VerbResult::ok_with_ops(
        json!({
            "id": template.id,
            "instance_id": instance_id,
            "checkpoint": checkpoint,
            "op_ids": op_ids.clone(),
            "clips": clips,
            "assets": assets,
            "params": resolved,
            "lowering": {
                "verb": template.lowering.verb,
                "args": lowering_args,
            },
            "result": native_result,
            "restore_hint": restore_hint,
        }),
        op_ids,
    ))
}

const GENERATE_PROMPT_TIMEOUT_MS_DEFAULT: u64 = 120_000;

/// Resolved local CLI agent paths ({"claude": path|null, ...}) handed to the
/// Generate planner adapters in their request JSON. Resolution stays in ONE
/// place (gen.rs ladder: PATH first, then known install dirs) so the Python
/// shims never guess platform layouts; a null for every agent lets the shim
/// return an honest not_run.
fn generate_agent_paths(agent: &str) -> Result<Value, String> {
    let launches = crate::provider_runtime::provider_launches_from_process_environment()?;
    let Some(launches) = launches else {
        let mut map = Map::new();
        for name in ["claude", "codex", "grok"] {
            let path = crate::gen::resolve_agent(name)
                .map(|p| Value::String(p.to_string_lossy().into_owned()))
                .unwrap_or(Value::Null);
            map.insert(name.to_string(), path);
        }
        return Ok(Value::Object(map));
    };

    let handoff = crate::provider_runtime::python_child_launches_value(
        &launches,
        &["claude", "codex", "grok"],
    );
    if agent != "auto" && handoff["launches"].get(agent).is_none() {
        return Err(format!(
            "selected Generate planner provider '{agent}' is absent from the admitted provider runtime context"
        ));
    }
    Ok(handoff)
}

fn find_generate_prompt_adapter() -> Option<PathBuf> {
    // The explicit override or the copy bundled beside the perception
    // entrypoint; never the current folder or a folder above it, which may
    // be a project from someone else.
    crate::dispatch::adapter_location::configured_or_bundled_adapter(
        "CUTD_GENERATE_PROMPT_ADAPTER",
        "generate_prompt_adapter.py",
    )
}

async fn run_generate_prompt_adapter_outcome(
    runtime: AdapterRuntime,
    context: &Value,
    timeout_ms: u64,
    run_id: &str,
) -> AdapterOutcome {
    run_adapter_process_outcome(
        &PROMPT_ADAPTER_PROFILE,
        runtime,
        context,
        timeout_ms,
        run_id,
    )
    .await
}

#[cfg(test)]
async fn run_generate_prompt_adapter(
    runtime: AdapterRuntime,
    context: &Value,
    timeout_ms: u64,
) -> Value {
    let run_id = next_prompt_run_id();
    run_generate_prompt_adapter_outcome(runtime, context, timeout_ms, &run_id)
        .await
        .into_value()
}

#[cfg(all(test, unix))]
fn generate_prompt_warnings(envelope: &Value) -> Vec<String> {
    map_adapter_warnings(&PROMPT_ADAPTER_PROFILE, "error", envelope, None)
}

fn generate_prompt_result(
    status: &str,
    request: Value,
    backend: Value,
    plan: Value,
    validation: Value,
    reason: Value,
    warnings: Vec<String>,
    next_actions: Vec<&str>,
) -> Value {
    json!({
        "status": status,
        "request": request,
        "backend": backend,
        "plan": plan,
        "validation": validation,
        "preview": Value::Null,
        "insert": Value::Null,
        "reason": reason,
        "warnings": warnings,
        "next_actions": next_actions,
    })
}

fn validate_generate_prompt_plan(plan: &Value, template_hint: Option<&str>) -> Value {
    let mut errors: Vec<String> = Vec::new();
    let Some(obj) = plan.as_object() else {
        return json!({
            "ok": false,
            "template_id": Value::Null,
            "resolved_params": Value::Null,
            "errors": ["plan must be an object"],
        });
    };
    let template_id = obj
        .get("template_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if template_id.is_empty() {
        errors.push("plan.template_id is required".to_string());
    }
    let template = if template_id.is_empty() {
        None
    } else {
        generate::registry().get(template_id)
    };
    if let Some(hint) = template_hint.map(str::trim).filter(|h| !h.is_empty()) {
        if hint != template_id {
            match (template, generate::registry().get(hint)) {
                (Some(actual), Some(expected)) => errors.push(format!(
                    "plan.template_id '{}' does not match requested template_id '{}'",
                    actual.id, expected.id
                )),
                (Some(actual), None) => errors.push(format!(
                    "plan.template_id '{}' does not match requested template_id",
                    actual.id
                )),
                (None, Some(expected)) => errors.push(format!(
                    "plan.template_id does not match requested template_id '{}'",
                    expected.id
                )),
                (None, None) => {
                    errors.push("plan.template_id does not match requested template_id".to_string())
                }
            }
        }
    }
    if template.is_none() && !template_id.is_empty() {
        errors.push("plan.template_id is not a known generate template".to_string());
    }
    if obj.get("params").is_some_and(|v| !v.is_object()) {
        errors.push("plan.params must be an object".to_string());
    }
    if obj
        .get("at_ms")
        .is_some_and(|v| !v.is_u64() && !v.is_null())
    {
        errors.push("plan.at_ms must be a non-negative integer".to_string());
    }

    let mut resolved_params = Value::Null;
    if let Some(template) = template {
        let empty = Map::new();
        let params = obj
            .get("params")
            .and_then(|v| v.as_object())
            .unwrap_or(&empty);
        match generate::resolve_adapter_params(template, params) {
            Ok(resolved) => {
                resolved_params = json!(resolved);
            }
            Err(e) => {
                errors.push(e.message);
            }
        }
    }
    json!({
        "ok": errors.is_empty(),
        "template_id": template.map(|t| json!(t.id)).unwrap_or(Value::Null),
        "resolved_params": resolved_params,
        "errors": errors,
    })
}

/// generate.from_prompt{prompt, policy?} — ask the configured Generate prompt
/// adapter for a typed template plan, then validate it against the local
/// catalog. The adapter is optional and honest: no backend means status:not_run,
/// never a fabricated plan.
pub(crate) async fn generate_from_prompt(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        prompt: String,
        #[serde(default)]
        policy: Option<String>,
        #[serde(default)]
        agent: Option<String>,
        #[serde(default)]
        template_id: Option<String>,
        #[serde(default)]
        at_ms: Option<u64>,
        #[serde(default)]
        width: Option<u32>,
        #[serde(default)]
        height: Option<u32>,
        #[serde(default)]
        timeout_ms: Option<u64>,
        #[serde(default)]
        context: Option<Value>,
        #[serde(default)]
        rationale: Option<String>,
    }

    let a: Args = parse_args(args)?;
    let prompt = a.prompt.trim().to_string();
    if prompt.is_empty() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "generate.from_prompt prompt is required",
            "prompt is empty",
        )
        .with_suggested_action("pass a non-empty prompt to generate.from_prompt"));
    }
    if a.width.is_some() != a.height.is_some() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "generate.from_prompt width and height must be supplied together",
            "only one of width and height was supplied",
        ).with_suggested_action("pass both width and height to generate.from_prompt, or omit both to use the project size"));
    }
    let policy = a.policy.unwrap_or_else(|| "plan".to_string());
    if !["plan", "preview", "insert"].contains(&policy.as_str()) {
        return Err(invalid_choice_error(
            "generate.from_prompt",
            "policy",
            &["plan", "preview", "insert"],
        ));
    }
    let agent = a.agent.unwrap_or_else(|| "auto".to_string());
    if !["auto", "claude", "codex", "grok"].contains(&agent.as_str()) {
        return Err(invalid_choice_error(
            "generate.from_prompt",
            "agent",
            &["auto", "claude", "codex", "grok"],
        ));
    }
    let project_pin = if policy == "insert" {
        let project = state.project.read().await;
        crate::request_control::origin::ensure_current_origin(project.as_ref())?;
        drop(project);
        Some(ProjectMaterializationPin::capture(state, "Generate").await?)
    } else {
        None
    };

    let project_geometry = {
        let guard = state.project.read().await;
        guard.as_ref().map(|store| {
            (
                store.project.settings.width,
                store.project.settings.height,
                store.project.settings.fps,
            )
        })
    };
    let width = a
        .width
        .or_else(|| project_geometry.as_ref().map(|(w, _, _)| *w))
        .unwrap_or(1_280);
    let height = a
        .height
        .or_else(|| project_geometry.as_ref().map(|(_, h, _)| *h))
        .unwrap_or(720);
    let timeout_ms = a
        .timeout_ms
        .unwrap_or(GENERATE_PROMPT_TIMEOUT_MS_DEFAULT)
        .clamp(1_000, 300_000);
    let motion_ok = crate::motion_bridge::motion_available();
    // `reason` is Cut-authored by provenance: provider_runtime maps every parser
    // and I/O error to fixed text at its origin, and the absent-provider
    // sentence is built in generate_agent_paths from the validated agent name.
    let agents = generate_agent_paths(&agent).map_err(|reason| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "Generate planner provider is unavailable",
            reason,
        )
        .with_suggested_action("Choose an available provider and try generate.from_prompt again.")
    })?;
    let request = json!({
        "schema": "shellx-cut/generate-prompt-request/1",
        "prompt": prompt,
        "policy": policy,
        "agent": agent,
        "agents": agents,
        "timeout_ms": timeout_ms,
        "template_id": a.template_id,
        "at_ms": a.at_ms,
        "geometry": {"width": width, "height": height},
        "templates": generate::registry()
            .templates
            .iter()
            .map(|t| generate_summary_json(t, motion_ok))
            .collect::<Vec<_>>(),
        "context": a.context.unwrap_or_else(|| json!({})),
        "rationale": a.rationale,
    });
    let runtime =
        resolve_adapter_runtime("generate_prompt_adapter.py", find_generate_prompt_adapter)?;
    let run_id = next_prompt_run_id();
    let (envelope, from_external) =
        match run_generate_prompt_adapter_outcome(runtime, &request, timeout_ms, &run_id).await {
            AdapterOutcome::Local(value) => (value, false),
            AdapterOutcome::External(value) => (value, true),
        };
    let raw_status = envelope
        .get("status")
        .and_then(|s| s.as_str())
        .unwrap_or("error");
    let status = match raw_status {
        "completed" | "not_run" | "error" => raw_status,
        _ => "error",
    };
    let backend = project_adapter_backend(envelope.get("backend"));
    let warnings = if from_external {
        map_adapter_warnings(&PROMPT_ADAPTER_PROFILE, status, &envelope, Some(&run_id))
    } else {
        Vec::new()
    };
    if status != "completed" {
        let reason = if from_external {
            adapter_status_reason(
                &PROMPT_ADAPTER_PROFILE,
                status,
                envelope.get("reason"),
                &run_id,
            )
        } else {
            envelope.get("reason").cloned().unwrap_or(Value::Null)
        };
        return Ok(VerbResult::ok(generate_prompt_result(
            status,
            request,
            backend,
            Value::Null,
            Value::Null,
            reason,
            warnings,
            vec![
                "configure CUTD_GENERATE_PROMPT_ADAPTER",
                "retry generate.from_prompt",
            ],
        )));
    }
    if envelope.get("schema").and_then(|v| v.as_str()) != Some("shellx-cut/generate-plan/1") {
        return Ok(VerbResult::ok(generate_prompt_result(
            "error",
            request,
            backend,
            Value::Null,
            Value::Null,
            json!("generate prompt adapter returned an invalid schema"),
            warnings,
            vec![
                "fix the Generate prompt adapter schema",
                "retry generate.from_prompt",
            ],
        )));
    }

    let raw_plan = envelope.get("plan").cloned().unwrap_or(Value::Null);
    let validation = validate_generate_prompt_plan(
        &raw_plan,
        request.get("template_id").and_then(|v| v.as_str()),
    );
    if !validation["ok"].as_bool().unwrap_or(false) {
        return Ok(VerbResult::ok(generate_prompt_result(
            "error",
            request,
            backend,
            Value::Null,
            validation,
            json!("generate prompt plan failed validation"),
            warnings,
            vec![
                "adjust prompt or template hint",
                "retry generate.from_prompt",
            ],
        )));
    }

    let plan = project_generate_prompt_plan(&raw_plan, &validation, &request);

    let template_id = validation["template_id"].as_str().unwrap_or("").to_string();
    let params = validation["resolved_params"].clone();
    let at_ms = request
        .get("at_ms")
        .and_then(|v| v.as_u64())
        .or_else(|| plan.get("at_ms").and_then(|v| v.as_u64()))
        .unwrap_or(0);

    match policy.as_str() {
        "preview" => {
            let preview = dispatch_send(
                state,
                "generate.preview",
                json!({
                    "id": template_id,
                    "params": params,
                    "width": width,
                    "height": height,
                    "frame_ms": at_ms,
                }),
                actor,
            )
            .await;
            if !preview.ok {
                let error = preview.error.map(sanitize_delegated_generate_error);
                let reason = error
                    .as_ref()
                    .map(|e| json!(e.message))
                    .unwrap_or_else(|| json!("generate.preview failed"));
                let mut result = generate_prompt_result(
                    "error",
                    request,
                    backend,
                    plan,
                    validation,
                    reason,
                    warnings,
                    vec!["adjust prompt or template", "retry policy:preview"],
                );
                if let Some(error) = error {
                    result["code"] = json!(error.code);
                    result["cause"] = json!(error.cause);
                    result["suggested_action"] = json!(error.suggested_action);
                }
                return Ok(VerbResult::ok(result));
            }
            let mut result = generate_prompt_result(
                "completed",
                request,
                backend,
                plan,
                validation,
                Value::Null,
                warnings,
                vec!["review preview", "run policy:insert"],
            );
            result["preview"] = preview.result.unwrap_or(Value::Null);
            return Ok(VerbResult::ok(result));
        }
        "insert" => {
            let _project_transition = project_pin
                .as_ref()
                .expect("insert policy captures a Generate project pin")
                .lock_verified(state)
                .await?;
            let rationale = request
                .get("rationale")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(String::from)
                .or_else(|| {
                    plan.get("rationale")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(String::from)
                })
                .unwrap_or_else(|| format!("generate.from_prompt {template_id}"));
            let insert = generate_insert_under_materialization(
                state,
                json!({
                    "id": template_id,
                    "params": params,
                    "at_ms": at_ms,
                    "rationale": rationale,
                }),
                actor,
                &_project_transition,
            )
            .await
            .unwrap_or_else(VerbResult::err);
            if !insert.ok {
                let error = insert.error.map(sanitize_delegated_generate_error);
                let reason = error
                    .as_ref()
                    .map(|e| json!(e.message))
                    .unwrap_or_else(|| json!("generate.insert failed"));
                let mut result = generate_prompt_result(
                    "error",
                    request,
                    backend,
                    plan,
                    validation,
                    reason,
                    warnings,
                    vec!["open a project or adjust prompt", "retry policy:insert"],
                );
                if let Some(error) = error {
                    result["code"] = json!(error.code);
                    result["cause"] = json!(error.cause);
                    result["suggested_action"] = json!(error.suggested_action);
                }
                return Ok(VerbResult::ok(result));
            }
            let op_ids = insert.op_ids.clone().unwrap_or_default();
            let mut result = generate_prompt_result(
                "completed",
                request,
                backend,
                plan,
                validation,
                Value::Null,
                warnings,
                vec!["review generated timeline instance"],
            );
            result["insert"] = insert.result.unwrap_or(Value::Null);
            return Ok(VerbResult::ok_with_ops(result, op_ids));
        }
        _ => {}
    }

    Ok(VerbResult::ok(generate_prompt_result(
        "completed",
        request,
        backend,
        plan,
        validation,
        Value::Null,
        warnings,
        vec!["review plan", "run policy:preview", "run policy:insert"],
    )))
}

const GENERATE_STORYBOARD_TIMEOUT_MS_DEFAULT: u64 = 120_000;
const GENERATE_STORYBOARD_SKILL_PATH: [&str; 2] = [
    "skill/shellx-cut/craft/generate-director-questioning.md",
    "skill/shellx-cut/craft/generate-storyboard-planning.md",
];
const STORYBOARD_ADAPTER_START_ERROR: &str = "The storyboard assistant could not be started.";
const STORYBOARD_ADAPTER_FAILED: &str = "The storyboard assistant failed before finishing.";
const STORYBOARD_ADAPTER_TIMED_OUT: &str = "The storyboard assistant timed out before finishing.";
const STORYBOARD_ADAPTER_CANCELED: &str = "The storyboard assistant was canceled before finishing.";
const STORYBOARD_ADAPTER_UNREADABLE: &str =
    "The storyboard assistant returned an unreadable reply.";
const STORYBOARD_ASSISTANT_UNAVAILABLE: &str = "No storyboard assistant is available.";
const STORYBOARD_WARNING_PROVIDER_FALLBACK: &str =
    "A storyboard provider failed and another was used.";
const STORYBOARD_WARNING_PROVIDER_FAILED: &str =
    "A storyboard provider failed while trying available providers.";
const STORYBOARD_WARNING_PROVIDER_UNAVAILABLE: &str = "A storyboard provider is not available.";
const STORYBOARD_WARNING_VALIDATION_RETRY: &str =
    "The storyboard plan required a retry before passing validation.";
const STORYBOARD_WARNING_ADAPTER: &str = "The storyboard assistant reported a warning.";
static STORYBOARD_RUN_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static PROMPT_RUN_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

struct AdapterProfile {
    schema: &'static str,
    script_name: &'static str,
    env_override: &'static str,
    kind_label: &'static str,
    start_error: &'static str,
    failed: &'static str,
    timed_out: &'static str,
    canceled: &'static str,
    unreadable: &'static str,
    unavailable: &'static str,
    warning_provider_fallback: &'static str,
    warning_provider_failed: &'static str,
    warning_provider_unavailable: &'static str,
    warning_validation_retry: &'static str,
    warning_adapter: &'static str,
    validation_retry_raw: &'static str,
    is_storyboard: bool,
    log_failed: &'static str,
    log_error_status: &'static str,
    log_unavailable: &'static str,
    log_warning: &'static str,
}

const PROMPT_ADAPTER_PROFILE: AdapterProfile = AdapterProfile {
    schema: "shellx-cut/generate-plan/1",
    script_name: "generate_prompt_adapter.py",
    env_override: "CUTD_GENERATE_PROMPT_ADAPTER",
    kind_label: "prompt",
    start_error: "The prompt assistant could not be started.",
    failed: "The prompt assistant failed before finishing.",
    timed_out: "The prompt assistant timed out before finishing.",
    canceled: "The prompt assistant was canceled before finishing.",
    unreadable: "The prompt assistant returned an unreadable reply.",
    unavailable: "No prompt assistant is available.",
    warning_provider_fallback: "A prompt provider failed and another was used.",
    warning_provider_failed: "A prompt provider failed while trying available providers.",
    warning_provider_unavailable: "A prompt provider is not available.",
    warning_validation_retry: "The prompt plan required a retry before passing validation.",
    warning_adapter: "The prompt assistant reported a warning.",
    validation_retry_raw: "plan accepted on retry after validation feedback",
    is_storyboard: false,
    log_failed: "Generate prompt adapter failed",
    log_error_status: "Generate prompt adapter returned an error",
    log_unavailable: "No prompt assistant is available",
    log_warning: "Generate prompt adapter emitted a warning",
};

const STORYBOARD_ADAPTER_PROFILE: AdapterProfile = AdapterProfile {
    schema: "shellx-cut/generate-storyboard-result/1",
    script_name: "generate_storyboard_adapter.py",
    env_override: "CUTD_GENERATE_STORYBOARD_ADAPTER",
    kind_label: "storyboard",
    start_error: STORYBOARD_ADAPTER_START_ERROR,
    failed: STORYBOARD_ADAPTER_FAILED,
    timed_out: STORYBOARD_ADAPTER_TIMED_OUT,
    canceled: STORYBOARD_ADAPTER_CANCELED,
    unreadable: STORYBOARD_ADAPTER_UNREADABLE,
    unavailable: STORYBOARD_ASSISTANT_UNAVAILABLE,
    warning_provider_fallback: STORYBOARD_WARNING_PROVIDER_FALLBACK,
    warning_provider_failed: STORYBOARD_WARNING_PROVIDER_FAILED,
    warning_provider_unavailable: STORYBOARD_WARNING_PROVIDER_UNAVAILABLE,
    warning_validation_retry: STORYBOARD_WARNING_VALIDATION_RETRY,
    warning_adapter: STORYBOARD_WARNING_ADAPTER,
    validation_retry_raw: "storyboard accepted on retry after validation feedback",
    is_storyboard: true,
    log_failed: "Generate storyboard adapter failed",
    log_error_status: "Generate storyboard adapter returned an error",
    log_unavailable: "No storyboard assistant is available",
    log_warning: "Generate storyboard adapter emitted a warning",
};

enum AdapterOutcome {
    Local(Value),
    External(Value),
}

impl AdapterOutcome {
    #[cfg(test)]
    fn into_value(self) -> Value {
        match self {
            Self::Local(value) | Self::External(value) => value,
        }
    }
}

fn next_storyboard_run_id() -> String {
    format!(
        "storyboard-{}",
        STORYBOARD_RUN_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

fn next_prompt_run_id() -> String {
    format!(
        "prompt-{}",
        PROMPT_RUN_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

fn log_adapter_io_failure(
    profile: &AdapterProfile,
    run_id: &str,
    kind: Option<std::io::ErrorKind>,
) {
    if profile.is_storyboard {
        tracing::warn!(storyboard_run_id = %run_id, kind = ?kind, "{}", profile.log_failed);
    } else {
        tracing::warn!(prompt_run_id = %run_id, kind = ?kind, "{}", profile.log_failed);
    }
}

fn log_adapter_kind(profile: &AdapterProfile, run_id: &str, kind: &'static str, msg: &'static str) {
    if profile.is_storyboard {
        tracing::warn!(storyboard_run_id = %run_id, kind, "{msg}");
    } else {
        tracing::warn!(prompt_run_id = %run_id, kind, "{msg}");
    }
}

fn adapter_local_envelope(profile: &AdapterProfile, status: &str, reason: Value) -> AdapterOutcome {
    if profile.is_storyboard {
        AdapterOutcome::Local(json!({
            "schema": profile.schema,
            "status": status,
            "reason": reason,
            "storyboard": Value::Null,
            "questions": [],
            "warnings": [],
        }))
    } else {
        AdapterOutcome::Local(json!({
            "schema": profile.schema,
            "status": status,
            "reason": reason,
            "plan": Value::Null,
            "warnings": [],
        }))
    }
}

fn adapter_status_reason(
    profile: &AdapterProfile,
    status: &str,
    raw: Option<&Value>,
    run_id: &str,
) -> Value {
    let text = raw.and_then(Value::as_str).map(str::trim).unwrap_or("");
    if status == "not_run" {
        log_adapter_kind(profile, run_id, "adapter_not_run", profile.log_unavailable);
        return json!(profile.unavailable);
    }
    let lower = text.to_ascii_lowercase();
    let (kind, fixed) = if lower.contains("canceled") || lower.contains("cancelled") {
        ("adapter_canceled", profile.canceled)
    } else if lower.contains("timed out")
        || lower.contains("exceeded its storyboard time share")
        || lower.contains("exceeded its time share")
        || lower.contains("time budget")
        || lower.contains("no time remains")
    {
        ("adapter_timeout", profile.timed_out)
    } else {
        ("adapter_error", profile.failed)
    };
    log_adapter_kind(profile, run_id, kind, profile.log_error_status);
    json!(fixed)
}

fn map_adapter_warnings(
    profile: &AdapterProfile,
    status: &str,
    envelope: &Value,
    run_id: Option<&str>,
) -> Vec<String> {
    let mut out = Vec::new();
    let succeeded = status == "completed" || status == "needs_input";
    for raw in envelope
        .get("warnings")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let (kind, fixed) = if lower.contains("unavailable, trying next")
            || lower.contains("not available")
            || lower.contains("unavailable")
        {
            ("provider_unavailable", profile.warning_provider_unavailable)
        } else if lower.contains("failed, trying next") || lower.contains("provider failed") {
            (
                "provider_fallback",
                if succeeded {
                    profile.warning_provider_fallback
                } else {
                    profile.warning_provider_failed
                },
            )
        } else if trimmed == profile.validation_retry_raw {
            ("validation_retry", profile.warning_validation_retry)
        } else {
            ("adapter_warning", profile.warning_adapter)
        };
        if let Some(run_id) = run_id {
            log_adapter_kind(profile, run_id, kind, profile.log_warning);
        }
        if !out.iter().any(|existing: &String| existing == fixed) {
            out.push(fixed.to_string());
        }
    }
    out
}

fn storyboard_status_reason(status: &str, raw: Option<&Value>, run_id: &str) -> Value {
    adapter_status_reason(&STORYBOARD_ADAPTER_PROFILE, status, raw, run_id)
}

fn storyboard_warnings(status: &str, envelope: &Value, run_id: &str) -> Vec<String> {
    map_adapter_warnings(&STORYBOARD_ADAPTER_PROFILE, status, envelope, Some(run_id))
}

fn find_generate_storyboard_adapter() -> Option<PathBuf> {
    // The explicit override or the copy bundled beside the perception
    // entrypoint; never the current folder or a folder above it, which may
    // be a project from someone else.
    crate::dispatch::adapter_location::configured_or_bundled_adapter(
        "CUTD_GENERATE_STORYBOARD_ADAPTER",
        "generate_storyboard_adapter.py",
    )
}

#[cfg(test)]
async fn run_generate_storyboard_adapter(
    runtime: AdapterRuntime,
    context: &Value,
    timeout_ms: u64,
) -> Value {
    let run_id = next_storyboard_run_id();
    run_generate_storyboard_adapter_outcome(runtime, context, timeout_ms, &run_id)
        .await
        .into_value()
}

async fn run_generate_storyboard_adapter_outcome(
    runtime: AdapterRuntime,
    context: &Value,
    timeout_ms: u64,
    run_id: &str,
) -> AdapterOutcome {
    run_adapter_process_outcome(
        &STORYBOARD_ADAPTER_PROFILE,
        runtime,
        context,
        timeout_ms,
        run_id,
    )
    .await
}

async fn run_adapter_process_outcome(
    profile: &AdapterProfile,
    runtime: AdapterRuntime,
    context: &Value,
    timeout_ms: u64,
    run_id: &str,
) -> AdapterOutcome {
    let AdapterRuntime {
        python,
        script: adapter,
        native_context,
    } = runtime;
    let adapter = adapter.as_deref();
    let Some(adapter) = adapter else {
        return adapter_local_envelope(
            profile,
            "not_run",
            json!(format!(
                "generate {} adapter not found ({} beside the installed perception files; override: {} as an absolute path) - honest not_run, no Generate {} backend",
                profile.kind_label, profile.script_name, profile.env_override, profile.kind_label
            )),
        );
    };

    let Some(python) = python else {
        return adapter_local_envelope(
            profile,
            "not_run",
            json!(format!(
                "no adapter Python configured (set {ENV_ADAPTER_PYTHON} or install the ShellX Cut perception runtime) - honest not_run, no Generate {} backend",
                profile.kind_label
            )),
        );
    };

    let input = context.to_string();
    let mut cmd = tokio::process::Command::new(python);
    apply_adapter_python_policy(&mut cmd, native_context);
    cmd.arg(adapter).arg("plan");
    let control = ProcessControl::for_operation(std::time::Duration::from_millis(timeout_ms));
    let out = match run_owned(&mut cmd, Some(input.as_bytes()), &control).await {
        Ok(output) => output,
        Err(error) => match error.termination() {
            Some(ProcessTermination::DeadlineExceeded) => {
                return adapter_local_envelope(
                    profile,
                    "error",
                    json!(format!(
                        "generate {} adapter exceeded {timeout_ms}ms timeout",
                        profile.kind_label
                    )),
                );
            }
            Some(ProcessTermination::Cancelled(reason)) => {
                return adapter_local_envelope(
                    profile,
                    "error",
                    json!(format!(
                        "generate {} adapter canceled ({})",
                        profile.kind_label,
                        reason.label()
                    )),
                );
            }
            None => {
                log_adapter_io_failure(profile, run_id, error.io_kind());
                return adapter_local_envelope(profile, "error", json!(profile.start_error));
            }
        },
    };
    if !out.status.success() {
        log_adapter_kind(profile, run_id, "exit", profile.log_failed);
        return adapter_local_envelope(profile, "error", json!(profile.failed));
    }
    match serde_json::from_slice::<Value>(&out.stdout) {
        Ok(v) => AdapterOutcome::External(v),
        Err(_) => {
            log_adapter_kind(profile, run_id, "non_json", profile.log_failed);
            adapter_local_envelope(profile, "error", json!(profile.unreadable))
        }
    }
}

fn generate_storyboard_brief_fields(storyboard: &Value) -> (Vec<String>, Vec<String>, Vec<String>) {
    let stated =
        project_storyboard_brief_fields(storyboard.get("brief_meta").and_then(|v| v.get("stated")));
    let inferred = project_storyboard_brief_fields(
        storyboard.get("brief_meta").and_then(|v| v.get("inferred")),
    );
    let mut missing = project_storyboard_brief_fields(
        storyboard.get("brief_meta").and_then(|v| v.get("missing")),
    );
    if missing.is_empty() {
        missing = project_storyboard_brief_fields(
            storyboard
                .get("validation")
                .and_then(|v| v.get("missing_inputs")),
        );
    }
    (stated, inferred, missing)
}

fn generate_storyboard_evidence(
    scene_count: u64,
    duration_ms: u64,
    template_ids: Vec<String>,
    brief_fields: (Vec<String>, Vec<String>, Vec<String>),
) -> Value {
    json!({
        "policy": "plan",
        "mutated": false,
        "skill_path": GENERATE_STORYBOARD_SKILL_PATH,
        "scene_count": scene_count,
        "duration_ms": duration_ms,
        "template_ids": template_ids,
        "brief_fields": {
            "stated": brief_fields.0,
            "inferred": brief_fields.1,
            "missing": brief_fields.2,
        },
    })
}

fn generate_storyboard_empty_evidence() -> Value {
    generate_storyboard_evidence(0, 0, Vec::new(), (Vec::new(), Vec::new(), Vec::new()))
}

fn validate_generate_storyboard(storyboard: &Value) -> (Value, Value) {
    let mut errors: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut scene_count = 0u64;
    let mut duration_ms = 0u64;
    let mut template_ids: Vec<String> = Vec::new();
    let mut missing_inputs = project_storyboard_brief_fields(
        storyboard
            .get("validation")
            .and_then(|v| v.get("missing_inputs")),
    );
    let mut brief_fields = generate_storyboard_brief_fields(storyboard);

    let Some(obj) = storyboard.as_object() else {
        let validation = json!({
            "ok": false,
            "result": "fail",
            "errors": ["storyboard must be an object"],
            "warnings": warnings,
            "missing_inputs": [],
            "scene_count": scene_count,
            "duration_ms": duration_ms,
            "template_ids": template_ids,
        });
        return (
            validation,
            generate_storyboard_evidence(
                scene_count,
                duration_ms,
                template_ids,
                (Vec::new(), Vec::new(), Vec::new()),
            ),
        );
    };

    if obj.get("schema").and_then(|v| v.as_str()) != Some("shellx-cut/generate-storyboard/1") {
        errors.push("storyboard.schema must be shellx-cut/generate-storyboard/1".to_string());
    }

    let mode = obj
        .get("mode")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if !["quick_prompt", "director_brief", "script", "existing_media"].contains(&mode) {
        errors.push(
            "storyboard.mode must be quick_prompt, director_brief, script, or existing_media"
                .to_string(),
        );
    }

    let status = obj
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if !["draft", "needs_input", "valid", "previewed", "inserted"].contains(&status) {
        errors.push(
            "storyboard.status must be draft, needs_input, valid, previewed, or inserted"
                .to_string(),
        );
    }

    match obj.get("scenes").and_then(|v| v.as_array()) {
        Some(scenes) => {
            scene_count = scenes.len() as u64;
            if scenes.is_empty() {
                warnings.push("storyboard.scenes is empty".to_string());
            }
            for (idx, scene) in scenes.iter().enumerate() {
                let label = format!("scene[{idx}]");
                let Some(scene_obj) = scene.as_object() else {
                    errors.push(format!("{label} must be an object"));
                    continue;
                };

                let scene_id = scene_obj
                    .get("scene_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                if scene_id.is_empty() {
                    errors.push(format!("{label}.scene_id is required"));
                }

                match scene_obj.get("index").and_then(|v| v.as_u64()) {
                    Some(index) if index > 0 => {}
                    _ => errors.push(format!("{label}.index must be a positive integer")),
                }

                let role = scene_obj
                    .get("role")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                if role.is_empty() {
                    errors.push(format!("{label}.role is required"));
                }

                let source = scene_obj
                    .get("source")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                if ![
                    "generate_template",
                    "existing_media",
                    "assemble_slot",
                    "generated_asset",
                    "caption",
                    "audio",
                ]
                .contains(&source)
                {
                    errors.push(format!("{label}.source is unsupported"));
                }

                match scene_obj.get("range_ms").and_then(|v| v.as_array()) {
                    Some(range) if range.len() == 2 => {
                        let start = range[0].as_u64();
                        let end = range[1].as_u64();
                        match (start, end) {
                            (Some(start), Some(end)) if end > start => {
                                duration_ms = duration_ms.saturating_add(end - start);
                            }
                            _ => errors.push(format!(
                                "{label}.range_ms must be [start,end] with end > start"
                            )),
                        }
                    }
                    _ => errors.push(format!("{label}.range_ms must be a two-item array")),
                }

                match source {
                    "generate_template" => {
                        let template_id = scene_obj
                            .get("template_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim();
                        if template_id.is_empty() {
                            errors.push(format!(
                                "{label}.template_id is required for generate_template scenes"
                            ));
                        } else if generate::registry().get(template_id).is_none() {
                            errors.push(format!(
                                "{label}.template_id is not a known generate template"
                            ));
                        } else if !template_ids.iter().any(|id| id == template_id) {
                            template_ids.push(template_id.to_string());
                        }
                    }
                    "assemble_slot" => {
                        let query = scene_obj
                            .get("query")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim();
                        if query.is_empty() {
                            errors.push(format!(
                                "{label}.query is required for assemble_slot scenes"
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }
        None => errors.push("storyboard.scenes must be an array".to_string()),
    }

    let ok = errors.is_empty();
    if !ok {
        missing_inputs.clear();
        brief_fields = (Vec::new(), Vec::new(), Vec::new());
    }
    let result = if !ok {
        "fail"
    } else if !warnings.is_empty() || !missing_inputs.is_empty() {
        "warn"
    } else {
        "pass"
    };
    let validation = json!({
        "ok": ok,
        "result": result,
        "errors": errors,
        "warnings": warnings,
        "missing_inputs": missing_inputs,
        "scene_count": scene_count,
        "duration_ms": duration_ms,
        "template_ids": template_ids,
    });
    let evidence =
        generate_storyboard_evidence(scene_count, duration_ms, template_ids, brief_fields);
    (validation, evidence)
}

fn generate_storyboard_questions(envelope: &Value) -> (Value, Vec<String>) {
    let mut warnings = Vec::new();
    let mut questions = envelope
        .get("questions")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if questions.len() > 1 {
        warnings.push(
            "adapter returned multiple questions; ShellX Cut surfaces one question at a time"
                .to_string(),
        );
        questions.truncate(1);
    }
    let normalized = questions
        .into_iter()
        .filter_map(|question| {
            let field = question
                .get("field")
                .or_else(|| question.get("id"))
                .and_then(Value::as_str)
                .and_then(canonical_storyboard_brief_field);
            let prompt = question
                .get("prompt")
                .or_else(|| question.get("question"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty() && is_clean_content_str(value));
            let (Some(field), Some(prompt)) = (field, prompt) else {
                warnings.push("adapter returned a question without a field and prompt".to_string());
                return None;
            };
            let choices = question
                .get("choices")
                .and_then(Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty() && is_clean_content_str(value))
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                });
            let mut result = json!({ "id": field, "field": field, "prompt": prompt });
            if let Some(choices) = choices {
                result["choices"] = json!(choices);
            }
            Some(result)
        })
        .collect();
    (Value::Array(normalized), warnings)
}

fn generate_storyboard_result(
    status: &str,
    request: Value,
    backend: Value,
    storyboard: Value,
    questions: Value,
    validation: Value,
    evidence: Value,
    reason: Value,
    warnings: Vec<String>,
    next_actions: Vec<&str>,
) -> Value {
    json!({
        "status": status,
        "request": request,
        "backend": backend,
        "storyboard": storyboard,
        "questions": questions,
        "validation": validation,
        "evidence": evidence,
        "preview": Value::Null,
        "insert": Value::Null,
        "reason": reason,
        "warnings": warnings,
        "next_actions": next_actions,
    })
}

fn generate_storyboard_next_actions(status: &str) -> Vec<&'static str> {
    match status {
        "not_run" => vec![
            "configure CUTD_GENERATE_STORYBOARD_ADAPTER",
            "retry generate.storyboard",
        ],
        "needs_input" => vec![
            "answer the director question",
            "retry generate.storyboard with answers",
        ],
        "completed" => vec![
            "review storyboard",
            "run policy:preview after generation completes",
        ],
        _ => vec![
            "adjust storyboard input or adapter output",
            "retry generate.storyboard",
        ],
    }
}

fn generate_storyboard_scene_id(scene: &Value, fallback_index: usize) -> String {
    scene
        .get("scene_id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("scene-{:03}", fallback_index + 1))
}

fn generate_storyboard_scene_index(scene: &Value, fallback_index: usize) -> u64 {
    scene
        .get("index")
        .and_then(|v| v.as_u64())
        .filter(|i| *i > 0)
        .unwrap_or((fallback_index + 1) as u64)
}

fn generate_storyboard_scene_range(scene: &Value) -> Value {
    scene
        .get("range_ms")
        .cloned()
        .unwrap_or_else(|| json!([0, 0]))
}

fn generate_storyboard_scene_start_ms(scene: &Value) -> u64 {
    scene
        .get("range_ms")
        .and_then(|v| v.as_array())
        .and_then(|range| range.first())
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
}

fn generate_storyboard_scene_params(scene: &Value) -> Value {
    scene
        .get("params")
        .and_then(|v| v.as_object())
        .cloned()
        .map(Value::Object)
        .unwrap_or_else(|| json!({}))
}

fn generate_storyboard_template_lowering(template_id: &str) -> Option<&'static str> {
    generate::registry()
        .get(template_id)
        .map(|template| template.lowering.verb.as_str())
}

fn generate_storyboard_set_policy_evidence(evidence: &Value, policy: &str, mutated: bool) -> Value {
    let mut evidence = evidence.clone();
    if let Some(obj) = evidence.as_object_mut() {
        obj.insert("policy".to_string(), json!(policy));
        obj.insert("mutated".to_string(), json!(mutated));
    }
    evidence
}

fn generate_storyboard_string_values(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

struct GenerateStoryboardInsertError {
    reason: String,
    insert: Value,
    op_ids: Vec<String>,
    error: Option<CutError>,
}

impl GenerateStoryboardInsertError {
    fn plain(reason: String) -> Self {
        Self {
            reason,
            insert: Value::Null,
            op_ids: Vec::new(),
            error: None,
        }
    }
}

/// Extract and validate the template ID for a storyboard preview or insert scene.
/// Uses the validated 1-based scene position in failure reasons rather than
/// interpolating adapter-supplied IDs or template names.
fn storyboard_scene_template_id<'a>(
    scene: &'a Value,
    idx: usize,
    action: &str,
) -> Result<(u64, &'a str), GenerateStoryboardInsertError> {
    let scene_pos = generate_storyboard_scene_index(scene, idx);
    let source = scene.get("source").and_then(|v| v.as_str()).unwrap_or("");
    if source != "generate_template" {
        return Err(GenerateStoryboardInsertError::plain(format!(
            "scene {scene_pos} source is not {action}-supported yet"
        )));
    }
    let template_id = scene
        .get("template_id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            GenerateStoryboardInsertError::plain(format!(
                "scene {scene_pos} is missing template_id"
            ))
        })?;
    match generate_storyboard_template_lowering(template_id) {
        Some("title.add" | "edit.add_shape") => {}
        Some(verb) if is_motion_generate_lowering(verb) => {}
        Some(_) => {
            return Err(GenerateStoryboardInsertError::plain(format!(
                "scene {scene_pos} template cannot run in storyboard {action}"
            )));
        }
        None => {
            return Err(GenerateStoryboardInsertError::plain(format!(
                "scene {scene_pos} uses an unknown template"
            )));
        }
    }
    Ok((scene_pos, template_id))
}

async fn generate_storyboard_preview_scenes(
    state: &AppState,
    storyboard: &Value,
    raw_storyboard: &Value,
    actor: Actor,
) -> Result<Value, GenerateStoryboardInsertError> {
    let scenes = storyboard
        .get("scenes")
        .and_then(|v| v.as_array())
        .ok_or_else(|| {
            GenerateStoryboardInsertError::plain(
                "storyboard.scenes must be an array before preview".to_string(),
            )
        })?;
    let raw_scenes = raw_storyboard.get("scenes").and_then(|v| v.as_array());
    let mut preview_scenes: Vec<Value> = Vec::new();

    for (idx, scene) in scenes.iter().enumerate() {
        let scene_id = generate_storyboard_scene_id(scene, idx);
        let (scene_pos, template_id) = storyboard_scene_template_id(scene, idx, "preview")?;
        let raw_scene = raw_scenes.and_then(|list| list.get(idx)).unwrap_or(scene);
        let scene_params = generate_storyboard_scene_params(raw_scene);
        if let Some(template) = generate::registry().get(template_id) {
            if let Some(params_obj) = scene_params.as_object() {
                if let Err(err) = generate::resolve_adapter_params(template, params_obj) {
                    let error = sanitize_delegated_generate_error(err);
                    let reason = format!("scene {scene_pos} preview failed: {}", error.message);
                    return Err(GenerateStoryboardInsertError {
                        reason,
                        insert: Value::Null,
                        op_ids: Vec::new(),
                        error: Some(error),
                    });
                }
            }
        }
        let preview = dispatch_send(
            state,
            "generate.preview",
            json!({
                "id": template_id,
                "params": scene_params,
                "frame_ms": generate_storyboard_scene_start_ms(scene),
            }),
            actor.clone(),
        )
        .await;
        if !preview.ok {
            let error = preview.error.map(sanitize_delegated_generate_error);
            let reason = error
                .as_ref()
                .map(|e| format!("scene {scene_pos} preview failed: {}", e.message))
                .unwrap_or_else(|| format!("scene {scene_pos} preview failed"));
            return Err(GenerateStoryboardInsertError {
                reason,
                insert: Value::Null,
                op_ids: Vec::new(),
                error,
            });
        }
        let out = preview.result.unwrap_or(Value::Null);
        preview_scenes.push(json!({
            "scene_id": scene_id,
            "index": scene_pos,
            "status": "previewed",
            "source": "generate_template",
            "template_id": template_id,
            "range_ms": generate_storyboard_scene_range(scene),
            "preview_id": out.get("preview_id").cloned().unwrap_or(Value::Null),
            "path": out.get("path").cloned().unwrap_or(Value::Null),
            "url": out.get("url").cloned().unwrap_or(Value::Null),
            "mime": out.get("mime").cloned().unwrap_or(Value::Null),
            "width": out.get("width").cloned().unwrap_or(Value::Null),
            "height": out.get("height").cloned().unwrap_or(Value::Null),
            "frame_ms": out.get("frame_ms").cloned().unwrap_or(Value::Null),
            "params": out.get("params").cloned().unwrap_or(Value::Null),
            "lowering": out.get("lowering").cloned().unwrap_or(Value::Null),
        }));
    }

    Ok(json!({
        "policy": "preview",
        "mutated": false,
        "scenes": preview_scenes,
        "unsupported": [],
        "warnings": [],
    }))
}

async fn generate_storyboard_insert_scenes(
    state: &AppState,
    storyboard: &Value,
    raw_storyboard: &Value,
    actor: Actor,
    rationale: Option<String>,
    materialization: &ProjectMaterialization<'_>,
) -> Result<(Value, Vec<String>), GenerateStoryboardInsertError> {
    let scenes = storyboard
        .get("scenes")
        .and_then(|v| v.as_array())
        .ok_or_else(|| {
            GenerateStoryboardInsertError::plain(
                "storyboard.scenes must be an array before insert".to_string(),
            )
        })?;
    let raw_scenes = raw_storyboard.get("scenes").and_then(|v| v.as_array());

    for (idx, scene) in scenes.iter().enumerate() {
        let _ = storyboard_scene_template_id(scene, idx, "insert")?;
    }

    let mut insert_scenes: Vec<Value> = Vec::new();
    let mut all_op_ids: Vec<String> = Vec::new();
    let mut checkpoints: Vec<String> = Vec::new();
    let mut clips: Vec<String> = Vec::new();
    let mut assets: Vec<String> = Vec::new();

    for (idx, scene) in scenes.iter().enumerate() {
        let scene_id = generate_storyboard_scene_id(scene, idx);
        let scene_pos = generate_storyboard_scene_index(scene, idx);
        let template_id = scene
            .get("template_id")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let scene_rationale = rationale
            .clone()
            .unwrap_or_else(|| format!("generate.storyboard scene {scene_pos}"));
        let raw_scene = raw_scenes.and_then(|list| list.get(idx)).unwrap_or(scene);
        let scene_params = generate_storyboard_scene_params(raw_scene);
        let preflight_err = generate::registry().get(template_id).and_then(|template| {
            scene_params
                .as_object()
                .and_then(|obj| generate::resolve_adapter_params(template, obj).err())
        });
        let insert = if let Some(err) = preflight_err {
            VerbResult::err(err)
        } else {
            generate_insert_under_materialization(
                state,
                json!({
                    "id": template_id,
                    "params": scene_params,
                    "at_ms": generate_storyboard_scene_start_ms(scene),
                    "rationale": scene_rationale,
                }),
                actor.clone(),
                materialization,
            )
            .await
            .unwrap_or_else(VerbResult::err)
        };
        if !insert.ok {
            let error = insert.error.map(sanitize_delegated_generate_error);
            let reason = error
                .as_ref()
                .map(|e| format!("scene {scene_pos} insert failed: {}", e.message))
                .unwrap_or_else(|| format!("scene {scene_pos} insert failed"));
            let restore_hint = checkpoints
                .first()
                .map(|id| {
                    format!(
                        "project.revert{{to:\"{id}\"}} returns to before this storyboard insert"
                    )
                })
                .unwrap_or_else(|| "project.undo reverts the generated storyboard ops".to_string());
            return Err(GenerateStoryboardInsertError {
                reason: reason.clone(),
                insert: json!({
                    "policy": "insert",
                    "mutated": !all_op_ids.is_empty(),
                    "status": "failed",
                    "failed_scene": scene_id,
                    "failed_index": scene_pos,
                    "reason": reason,
                    "scenes": insert_scenes,
                    "checkpoints": checkpoints,
                    "op_ids": all_op_ids,
                    "clips": clips,
                    "assets": assets,
                    "restore_hint": restore_hint,
                    "unsupported": [],
                    "warnings": [],
                }),
                op_ids: all_op_ids,
                error,
            });
        }
        let out = insert.result.unwrap_or(Value::Null);
        let scene_op_ids = generate_storyboard_string_values(out.get("op_ids"));
        let scene_clips = generate_storyboard_string_values(out.get("clips"));
        let scene_assets = generate_storyboard_string_values(out.get("assets"));
        all_op_ids.extend(scene_op_ids.clone());
        for clip in &scene_clips {
            if !clips.contains(clip) {
                clips.push(clip.clone());
            }
        }
        for asset in &scene_assets {
            if !assets.contains(asset) {
                assets.push(asset.clone());
            }
        }
        let checkpoint = out.get("checkpoint").cloned().unwrap_or(Value::Null);
        if let Some(id) = checkpoint.get("id").and_then(|v| v.as_str()) {
            checkpoints.push(id.to_string());
        }
        insert_scenes.push(json!({
            "scene_id": scene_id,
            "index": generate_storyboard_scene_index(scene, idx),
            "status": "inserted",
            "source": "generate_template",
            "template_id": template_id,
            "range_ms": generate_storyboard_scene_range(scene),
            "checkpoint": checkpoint,
            "op_ids": scene_op_ids,
            "clips": scene_clips,
            "assets": scene_assets,
            "params": out.get("params").cloned().unwrap_or(Value::Null),
            "lowering": out.get("lowering").cloned().unwrap_or(Value::Null),
            "restore_hint": out.get("restore_hint").cloned().unwrap_or(Value::Null),
            "result": out.get("result").cloned().unwrap_or(Value::Null),
        }));
    }

    let restore_hint = checkpoints
        .first()
        .map(|id| format!("project.revert{{to:\"{id}\"}} returns to before this storyboard insert"))
        .unwrap_or_else(|| "project.undo reverts the generated storyboard ops".to_string());
    Ok((
        json!({
            "policy": "insert",
            "mutated": true,
            "scenes": insert_scenes,
            "checkpoints": checkpoints,
            "op_ids": all_op_ids,
            "clips": clips,
            "assets": assets,
            "restore_hint": restore_hint,
            "unsupported": [],
            "warnings": [],
        }),
        all_op_ids,
    ))
}

/// generate.storyboard{input, mode?, policy?} — create a validated multi-scene
/// Generate Storyboard IR. Preview is non-mutating per-scene PNG evidence;
/// insert materializes supported Generate template scenes through native verbs.
pub(crate) async fn generate_storyboard(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        input: String,
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        policy: Option<String>,
        #[serde(default)]
        answers: Option<Value>,
        #[serde(default)]
        context: Option<Value>,
        #[serde(default)]
        agent: Option<String>,
        #[serde(default)]
        timeout_ms: Option<u64>,
        #[serde(default)]
        rationale: Option<String>,
    }

    let a: Args = parse_args(args)?;
    let input = a.input.trim().to_string();
    if input.is_empty() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "generate.storyboard input is required",
            "input is empty",
        ).with_suggested_action("pass a non-empty prompt, brief, script, outline, or media request as generate.storyboard input"));
    }
    let mode = a.mode.unwrap_or_else(|| "auto".to_string());
    if ![
        "auto",
        "quick_prompt",
        "director_brief",
        "script",
        "existing_media",
    ]
    .contains(&mode.as_str())
    {
        return Err(invalid_choice_error(
            "generate.storyboard",
            "mode",
            &[
                "auto",
                "quick_prompt",
                "director_brief",
                "script",
                "existing_media",
            ],
        ));
    }
    let policy = a.policy.unwrap_or_else(|| "plan".to_string());
    if !["plan", "preview", "insert"].contains(&policy.as_str()) {
        return Err(invalid_choice_error(
            "generate.storyboard",
            "policy",
            &["plan", "preview", "insert"],
        ));
    }
    let agent = a.agent.unwrap_or_else(|| "auto".to_string());
    if !["auto", "claude", "codex", "grok"].contains(&agent.as_str()) {
        return Err(invalid_choice_error(
            "generate.storyboard",
            "agent",
            &["auto", "claude", "codex", "grok"],
        ));
    }
    let answers = a.answers.unwrap_or_else(|| json!({}));
    if !answers.is_object() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "generate.storyboard answers must be an object",
            "answers is not an object",
        )
        .with_suggested_action(
            "pass generate.storyboard answers as an object keyed by director question",
        ));
    }
    let context = a.context.unwrap_or_else(|| json!({}));
    if !context.is_object() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "generate.storyboard context must be an object",
            "context is not an object",
        ).with_suggested_action("pass generate.storyboard context as an object with selected media, transcript, brand, or platform details"));
    }
    let project_pin = if policy == "insert" {
        let project = state.project.read().await;
        crate::request_control::origin::ensure_current_origin(project.as_ref())?;
        drop(project);
        Some(ProjectMaterializationPin::capture(state, "Generate").await?)
    } else {
        None
    };

    let timeout_ms = a
        .timeout_ms
        .unwrap_or(GENERATE_STORYBOARD_TIMEOUT_MS_DEFAULT)
        .clamp(1_000, 300_000);
    let motion_ok = crate::motion_bridge::motion_available();
    // `reason` is Cut-authored by provenance: provider_runtime maps every parser
    // and I/O error to fixed text at its origin, and the absent-provider
    // sentence is built in generate_agent_paths from the validated agent name.
    let agents = generate_agent_paths(&agent).map_err(|reason| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "Generate storyboard provider is unavailable",
            reason,
        )
        .with_suggested_action("Choose an available provider and try generate.storyboard again.")
    })?;
    let request = json!({
        "schema": "shellx-cut/generate-storyboard-request/1",
        "input": input,
        "mode": mode,
        "policy": policy,
        "agent": agent,
        "agents": agents,
        "timeout_ms": timeout_ms,
        "answers": answers,
        "context": context,
        "templates": generate::registry()
            .templates
            .iter()
            .map(|t| generate_summary_json(t, motion_ok))
            .collect::<Vec<_>>(),
        "skill_path": GENERATE_STORYBOARD_SKILL_PATH,
        "rationale": a.rationale,
    });
    let runtime = resolve_adapter_runtime(
        "generate_storyboard_adapter.py",
        find_generate_storyboard_adapter,
    )?;
    let run_id = next_storyboard_run_id();
    let (envelope, from_external) =
        match run_generate_storyboard_adapter_outcome(runtime, &request, timeout_ms, &run_id).await
        {
            AdapterOutcome::Local(value) => (value, false),
            AdapterOutcome::External(value) => (value, true),
        };
    let raw_status = envelope
        .get("status")
        .and_then(|s| s.as_str())
        .unwrap_or("error");
    let status = match raw_status {
        "completed" | "needs_input" | "not_run" | "error" => raw_status,
        _ => "error",
    };
    let backend = project_adapter_backend(envelope.get("backend"));
    let mut warnings = if from_external {
        storyboard_warnings(status, &envelope, &run_id)
    } else {
        Vec::new()
    };

    if status != "completed" && status != "needs_input" {
        let reason = if from_external {
            storyboard_status_reason(status, envelope.get("reason"), &run_id)
        } else {
            envelope.get("reason").cloned().unwrap_or(Value::Null)
        };
        return Ok(VerbResult::ok(generate_storyboard_result(
            status,
            request,
            backend,
            Value::Null,
            json!([]),
            Value::Null,
            generate_storyboard_empty_evidence(),
            reason,
            warnings,
            generate_storyboard_next_actions(status),
        )));
    }
    if envelope.get("schema").and_then(|v| v.as_str())
        != Some("shellx-cut/generate-storyboard-result/1")
    {
        return Ok(VerbResult::ok(generate_storyboard_result(
            "error",
            request,
            backend,
            Value::Null,
            json!([]),
            Value::Null,
            generate_storyboard_empty_evidence(),
            json!("generate storyboard adapter returned an invalid schema"),
            warnings,
            generate_storyboard_next_actions("error"),
        )));
    }

    let raw_storyboard = envelope.get("storyboard").cloned().unwrap_or(Value::Null);
    let (validation, evidence) = validate_generate_storyboard(&raw_storyboard);
    if !validation["ok"].as_bool().unwrap_or(false) {
        return Ok(VerbResult::ok(generate_storyboard_result(
            "error",
            request,
            backend,
            Value::Null,
            json!([]),
            validation,
            evidence,
            json!("generate storyboard failed validation"),
            warnings,
            generate_storyboard_next_actions("error"),
        )));
    }

    let (questions, question_warnings) = generate_storyboard_questions(&envelope);
    warnings.extend(question_warnings);

    if status == "needs_input" && questions.as_array().is_none_or(Vec::is_empty) {
        return Ok(VerbResult::ok(generate_storyboard_result(
            "error",
            request,
            backend,
            Value::Null,
            questions,
            validation,
            evidence,
            json!("generate storyboard adapter returned no answerable director question"),
            warnings,
            generate_storyboard_next_actions("error"),
        )));
    }

    let storyboard = project_generate_storyboard(&raw_storyboard);

    let final_status = if status == "needs_input"
        || storyboard.get("status").and_then(|v| v.as_str()) == Some("needs_input")
    {
        "needs_input"
    } else {
        "completed"
    };
    if final_status == "completed" && policy == "preview" {
        let evidence = generate_storyboard_set_policy_evidence(&evidence, "preview", false);
        return match generate_storyboard_preview_scenes(state, &storyboard, &raw_storyboard, actor)
            .await
        {
            Ok(preview) => {
                let mut result = generate_storyboard_result(
                    final_status,
                    request,
                    backend,
                    storyboard,
                    questions,
                    validation,
                    evidence,
                    Value::Null,
                    warnings,
                    vec!["review storyboard previews", "run policy:insert"],
                );
                result["preview"] = preview;
                Ok(VerbResult::ok(result))
            }
            Err(failure) => {
                let mut result = generate_storyboard_result(
                    "error",
                    request,
                    backend,
                    storyboard,
                    questions,
                    validation,
                    evidence,
                    json!(failure.reason),
                    warnings,
                    vec!["adjust storyboard scenes", "retry policy:preview"],
                );
                if let Some(error) = failure.error {
                    result["code"] = json!(error.code);
                    result["cause"] = json!(error.cause);
                    result["suggested_action"] = json!(error.suggested_action);
                }
                Ok(VerbResult::ok(result))
            }
        };
    }
    if final_status == "completed" && policy == "insert" {
        let _project_transition = project_pin
            .as_ref()
            .expect("insert policy captures a Generate project pin")
            .lock_verified(state)
            .await?;
        let evidence = generate_storyboard_set_policy_evidence(&evidence, "insert", true);
        return match generate_storyboard_insert_scenes(
            state,
            &storyboard,
            &raw_storyboard,
            actor,
            a.rationale,
            &_project_transition,
        )
        .await
        {
            Ok((insert, op_ids)) => {
                let mut result = generate_storyboard_result(
                    final_status,
                    request,
                    backend,
                    storyboard,
                    questions,
                    validation,
                    evidence,
                    Value::Null,
                    warnings,
                    vec!["review generated storyboard timeline"],
                );
                result["insert"] = insert;
                Ok(VerbResult::ok_with_ops(result, op_ids))
            }
            Err(failure) => {
                let mut result = generate_storyboard_result(
                    "error",
                    request,
                    backend,
                    storyboard,
                    questions,
                    validation,
                    evidence,
                    json!(failure.reason),
                    warnings,
                    vec![
                        "open a project or adjust storyboard scenes",
                        "retry policy:insert",
                    ],
                );
                if let Some(error) = failure.error {
                    result["code"] = json!(error.code);
                    result["cause"] = json!(error.cause);
                    result["suggested_action"] = json!(error.suggested_action);
                }
                if !failure.insert.is_null() {
                    result["insert"] = failure.insert;
                }
                if failure.op_ids.is_empty() {
                    Ok(VerbResult::ok(result))
                } else {
                    Ok(VerbResult::ok_with_ops(result, failure.op_ids))
                }
            }
        };
    }
    Ok(VerbResult::ok(generate_storyboard_result(
        final_status,
        request,
        backend,
        storyboard,
        questions,
        validation,
        evidence,
        Value::Null,
        warnings,
        generate_storyboard_next_actions(final_status),
    )))
}

#[cfg(test)]
mod storyboard_question_tests {
    use super::*;

    #[test]
    fn director_adapter_question_is_answerable_in_the_ui() {
        let envelope = json!({"questions": [{
            "field": "audience",
            "question": "Who is this for?",
            "choices": ["customers", "team"]
        }]});
        let (questions, warnings) = generate_storyboard_questions(&envelope);
        assert!(warnings.is_empty());
        assert_eq!(
            questions,
            json!([{
                "id": "audience", "field": "audience", "prompt": "Who is this for?",
                "choices": ["customers", "team"]
            }])
        );
    }

    #[test]
    fn unanswerable_question_is_not_reported_as_renderable() {
        let (questions, warnings) = generate_storyboard_questions(&json!({
            "questions": [{"question": "Who is this for?"}]
        }));
        assert_eq!(questions, json!([]));
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn unknown_question_field_markers_and_rejected_metadata_are_dropped() {
        let (questions, warnings) = generate_storyboard_questions(&json!({
            "questions": [{
                "id": "STDERR_MARKER /private/motion/secret",
                "field": "STDERR_MARKER /private/motion/secret",
                "prompt": "Who is this for?",
            }]
        }));
        assert_eq!(questions, json!([]));
        assert_eq!(warnings.len(), 1);

        let (validation, evidence) = validate_generate_storyboard(&json!({
            "schema": "bad-schema",
            "brief_meta": {
                "stated": ["STDERR_MARKER"],
                "inferred": ["/private/sb/secret"],
                "missing": ["OS error secret"],
            },
            "validation": {
                "missing_inputs": ["STDERR_MARKER /private/sb/secret"],
            },
            "scenes": [],
        }));
        assert_eq!(validation["ok"], json!(false));
        assert_eq!(validation["missing_inputs"], json!([]));
        assert_eq!(
            evidence["brief_fields"],
            json!({"stated": [], "inferred": [], "missing": []})
        );
    }

    #[tokio::test]
    async fn storyboard_adapter_io_error_uses_fixed_status_text() {
        let dir = tempfile::tempdir().unwrap();
        let marker_dir = dir.path().join("fx204-storyboard-io-marker");
        std::fs::create_dir_all(&marker_dir).unwrap();
        let missing_python = marker_dir.join("missing-python");
        let adapter = marker_dir.join("adapter.py");
        std::fs::write(&adapter, b"print('hi')").unwrap();
        let envelope = run_generate_storyboard_adapter(
            AdapterRuntime {
                python: Some(missing_python),
                script: Some(adapter),
                native_context: false,
            },
            &json!({}),
            5_000,
        )
        .await;
        assert_eq!(envelope["status"], "error");
        let reason = envelope["reason"].as_str().unwrap_or_default();
        assert!(
            !reason.contains("io error:")
                && !reason.contains("fx204-storyboard-io-marker")
                && !reason.contains("os error"),
            "storyboard adapter I/O failure leaked raw detail: {reason}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn storyboard_adapter_stderr_and_non_json_use_fixed_status_text() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let marker_dir = dir.path().join("fx204-storyboard-marker-dir");
        std::fs::create_dir_all(&marker_dir).unwrap();
        let adapter = marker_dir.join("adapter.py");
        std::fs::write(&adapter, b"# placeholder").unwrap();

        let py_exit = marker_dir.join("python-exit");
        std::fs::write(
            &py_exit,
            "#!/bin/sh\nprintf '%s\\n' 'FX204_SB_STDERR /private/sb/secret.py' >&2\nexit 17\n",
        )
        .unwrap();
        std::fs::set_permissions(&py_exit, std::fs::Permissions::from_mode(0o700)).unwrap();

        let exit_env = run_generate_storyboard_adapter(
            AdapterRuntime {
                python: Some(py_exit),
                script: Some(adapter.clone()),
                native_context: false,
            },
            &json!({}),
            5_000,
        )
        .await;
        assert_eq!(exit_env["status"], "error");
        let exit_reason = exit_env["reason"].as_str().unwrap_or_default();
        assert!(
            !exit_reason.contains("FX204_SB_STDERR")
                && !exit_reason.contains("/private/sb/secret.py")
                && !exit_reason.contains("exit Some("),
            "storyboard adapter stderr leaked into reason: {exit_reason}"
        );

        let py_bad_json = marker_dir.join("python-bad-json");
        std::fs::write(
            &py_bad_json,
            "#!/bin/sh\nprintf '%s\\n' 'FX204_SB_STDOUT <img src=x> /private/sb/out.txt'\n",
        )
        .unwrap();
        std::fs::set_permissions(&py_bad_json, std::fs::Permissions::from_mode(0o700)).unwrap();

        let json_env = run_generate_storyboard_adapter(
            AdapterRuntime {
                python: Some(py_bad_json),
                script: Some(adapter),
                native_context: false,
            },
            &json!({}),
            5_000,
        )
        .await;
        assert_eq!(json_env["status"], "error");
        let json_reason = json_env["reason"].as_str().unwrap_or_default();
        assert!(
            !json_reason.contains("FX204_SB_STDOUT")
                && !json_reason.contains("/private/sb/out.txt")
                && !json_reason.contains("non-JSON ("),
            "storyboard adapter stdout/parser error leaked into reason: {json_reason}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn generate_storyboard_handler_replaces_external_adapter_error_reason() {
        use std::os::unix::fs::PermissionsExt;

        const CHILD: &str = "CUT_STORYBOARD_HANDLER_ERR_CHILD";
        const MARKER_ERR: &str = "FX204_ADAPTER_JSON_ERR_MARKER";
        const MARKER_PATH: &str = "/private/storyboard/adapter-secret";

        if std::env::var_os(CHILD).is_some() {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let state = AppState::new();
                let reply = generate_storyboard(
                    &state,
                    json!({"input": "Plan a 10s intro", "mode": "quick_prompt", "policy": "plan"}),
                    Actor::system(),
                )
                .await
                .unwrap();
                assert!(reply.ok, "{:?}", reply.error);
                let result = reply.result.unwrap();
                assert_eq!(result["status"], "error", "{result}");
                let reason = result["reason"].as_str().unwrap_or_default();
                assert!(
                    !reason.contains(MARKER_ERR) && !reason.contains(MARKER_PATH),
                    "generate.storyboard leaked adapter JSON error reason: {reason}"
                );
            });
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let adapter = dir.path().join("generate_storyboard_adapter.py");
        std::fs::write(&adapter, b"# placeholder").unwrap();
        let py = dir.path().join("fake-python");
        let payload = json!({
            "schema": "shellx-cut/generate-storyboard-result/1",
            "status": "error",
            "backend": null,
            "storyboard": null,
            "questions": [],
            "reason": format!("claude exited 1: {MARKER_ERR} {MARKER_PATH} <img src=x>"),
            "warnings": [],
        });
        std::fs::write(&py, format!("#!/bin/sh\nprintf '%s\\n' '{}'\n", payload)).unwrap();
        std::fs::set_permissions(&py, std::fs::Permissions::from_mode(0o700)).unwrap();

        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "generate_handlers::storyboard_question_tests::generate_storyboard_handler_replaces_external_adapter_error_reason",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("SHELLX_CUT_HOME", &home)
            .env("CUTD_ADAPTER_PYTHON", &py)
            .env("CUTD_GENERATE_STORYBOARD_ADAPTER", &adapter)
            .env_remove("RELEASE_RUNNER_NATIVE_RUNTIME_CONTEXT")
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "child failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn storyboard_status_reason_clamps_all_adapter_error_and_not_run_reasons() {
        let cases = [
            (
                "error",
                "generate storyboard adapter exceeded /private/storyboard/spoof STDERR_MARKER <img src=x>",
            ),
            (
                "error",
                "generate storyboard adapter canceled (/private/storyboard/spoof STDERR_MARKER <img src=x>)",
            ),
            (
                "error",
                r"claude exited 1: C:\private\storyboard\secret.py STDERR_MARKER <img src=x>",
            ),
            (
                "not_run",
                "STDERR_MARKER /private/storyboard/not-run <img src=x>",
            ),
            (
                "not_run",
                r"C:\private\storyboard\missing.exe STDERR_MARKER",
            ),
        ];
        for (status, raw) in cases {
            let mapped = storyboard_status_reason(status, Some(&json!(raw)), "run-unit");
            let text = mapped.as_str().expect("fixed sentence string");
            for marker in [
                "/private/storyboard",
                r"C:\private\storyboard",
                "STDERR_MARKER",
                "<img",
                "claude exited",
            ] {
                assert!(
                    !text.contains(marker),
                    "status={status} leaked marker {marker} in: {text}"
                );
            }
            if status == "not_run" {
                assert_eq!(text, "No storyboard assistant is available.");
            }
        }
    }

    #[test]
    fn storyboard_warnings_maps_external_warnings_to_fixed_cut_sentences() {
        let envelope = json!({
            "warnings": [
                r"agent claude failed, trying next: C:\private\storyboard\secret.py STDERR_MARKER <img src=x>",
                "agent grok unavailable, trying next: /private/storyboard/grok.py STDERR_MARKER",
                "storyboard accepted on retry after validation feedback",
                "unexpected warning /private/storyboard/raw STDERR_MARKER <img src=x>"
            ]
        });
        let completed = storyboard_warnings("completed", &envelope, "run-unit-warn");
        assert_eq!(
            completed,
            vec![
                STORYBOARD_WARNING_PROVIDER_FALLBACK,
                STORYBOARD_WARNING_PROVIDER_UNAVAILABLE,
                STORYBOARD_WARNING_VALIDATION_RETRY,
                STORYBOARD_WARNING_ADAPTER,
            ]
        );
        let serialized = serde_json::to_string(&completed).unwrap();
        for marker in [
            "/private/storyboard",
            r"C:\private\storyboard",
            "STDERR_MARKER",
            "<img",
            "claude",
            "grok",
        ] {
            assert!(
                !serialized.contains(marker),
                "leaked marker {marker} in warnings: {serialized}"
            );
        }
        let failed = storyboard_warnings("error", &envelope, "run-unit-warn-err");
        assert_eq!(failed[0], STORYBOARD_WARNING_PROVIDER_FAILED);
    }

    #[cfg(unix)]
    #[test]
    fn generate_storyboard_handler_clamps_spoofed_error_reason_and_warnings() {
        run_storyboard_handler_marker_case("error_exceeded");
        run_storyboard_handler_marker_case("error_canceled");
    }

    #[cfg(unix)]
    #[test]
    fn generate_storyboard_handler_clamps_arbitrary_not_run_reason_and_warnings() {
        run_storyboard_handler_marker_case("not_run_raw");
    }

    #[cfg(unix)]
    #[test]
    fn generate_storyboard_handler_clamps_fallback_provider_warnings() {
        run_storyboard_handler_marker_case("fallback_completed");
    }

    #[cfg(unix)]
    fn run_storyboard_handler_marker_case(mode: &str) {
        use std::os::unix::fs::PermissionsExt;

        const CHILD: &str = "CUT_STORYBOARD_HANDLER_MODES_CHILD";
        const MARKER_ERR: &str = "FX204_SB_MARKER_TEXT";
        const MARKER_PATH: &str = "/private/storyboard/secret-path";
        const MARKER_HTML: &str = "<img src=x onerror=alert(1)>";

        if let Ok(child_mode) = std::env::var(CHILD) {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let state = AppState::new();
                let reply = generate_storyboard(
                    &state,
                    json!({"input": "Plan a 10s intro", "mode": "quick_prompt", "policy": "plan"}),
                    Actor::system(),
                )
                .await
                .unwrap();
                assert!(reply.ok, "{:?}", reply.error);
                let result = reply.result.unwrap();
                let expected_status = match child_mode.as_str() {
                    "error_exceeded" | "error_canceled" => "error",
                    "not_run_raw" => "not_run",
                    "fallback_completed" => "completed",
                    other => panic!("unexpected mode {other}"),
                };
                assert_eq!(result["status"], expected_status, "{result}");
                let serialized = serde_json::to_string(&json!({
                    "reason": result["reason"],
                    "warnings": result["warnings"],
                }))
                .unwrap();
                for marker in [
                    MARKER_ERR,
                    MARKER_PATH,
                    MARKER_HTML,
                    "<img",
                    "onerror",
                    "os error",
                ] {
                    assert!(
                        !serialized.contains(marker),
                        "mode={child_mode} leaked marker {marker}: {serialized}"
                    );
                }
                if child_mode == "not_run_raw" {
                    assert_eq!(result["reason"], "No storyboard assistant is available.");
                }
                if child_mode == "fallback_completed" {
                    let warnings = result["warnings"].as_array().unwrap();
                    assert!(
                        !warnings.is_empty(),
                        "expected fixed fallback warnings: {result}"
                    );
                }
            });
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let adapter = dir.path().join("generate_storyboard_adapter.py");
        std::fs::write(&adapter, b"# placeholder").unwrap();

        let dirty_warnings = vec![
            format!("agent claude failed, trying next: {MARKER_ERR} {MARKER_PATH} {MARKER_HTML}"),
            format!(
                "agent grok unavailable, trying next: {MARKER_ERR} {MARKER_PATH} {MARKER_HTML}"
            ),
            format!("raw adapter warning: {MARKER_ERR} {MARKER_PATH} {MARKER_HTML}"),
        ];

        let payload = match mode {
            "error_exceeded" => json!({
                "schema": "shellx-cut/generate-storyboard-result/1",
                "status": "error",
                "backend": null,
                "storyboard": null,
                "questions": [],
                "reason": format!("generate storyboard adapter exceeded {MARKER_PATH} {MARKER_ERR} {MARKER_HTML}"),
                "warnings": dirty_warnings,
            }),
            "error_canceled" => json!({
                "schema": "shellx-cut/generate-storyboard-result/1",
                "status": "error",
                "backend": null,
                "storyboard": null,
                "questions": [],
                "reason": format!("generate storyboard adapter canceled ({MARKER_PATH} {MARKER_ERR} {MARKER_HTML})"),
                "warnings": dirty_warnings,
            }),
            "not_run_raw" => json!({
                "schema": "shellx-cut/generate-storyboard-result/1",
                "status": "not_run",
                "backend": null,
                "storyboard": null,
                "questions": [],
                "reason": format!("{MARKER_ERR} {MARKER_PATH} {MARKER_HTML}"),
                "warnings": dirty_warnings,
            }),
            "fallback_completed" => json!({
                "schema": "shellx-cut/generate-storyboard-result/1",
                "status": "completed",
                "backend": {"provider": "codex", "model": null},
                "storyboard": {
                    "schema": "shellx-cut/generate-storyboard/1",
                    "storyboard_id": "fallback-plan",
                    "mode": "quick_prompt",
                    "status": "valid",
                    "scenes": [{
                        "scene_id": "s1",
                        "index": 1,
                        "role": "hook",
                        "source": "generate_template",
                        "template_id": "builtin.title-card.episode",
                        "range_ms": [0, 2000],
                        "params": {"title": "Intro"}
                    }],
                    "brief_meta": {"stated": [], "inferred": [], "missing": []},
                    "missing_assets": [],
                    "validation": {"missing_inputs": []}
                },
                "questions": [],
                "warnings": dirty_warnings,
            }),
            other => panic!("unexpected mode {other}"),
        };

        let test_name = match mode {
            "error_exceeded" | "error_canceled" => {
                "generate_handlers::storyboard_question_tests::generate_storyboard_handler_clamps_spoofed_error_reason_and_warnings"
            }
            "not_run_raw" => {
                "generate_handlers::storyboard_question_tests::generate_storyboard_handler_clamps_arbitrary_not_run_reason_and_warnings"
            }
            "fallback_completed" => {
                "generate_handlers::storyboard_question_tests::generate_storyboard_handler_clamps_fallback_provider_warnings"
            }
            _ => unreachable!(),
        };

        let py = dir.path().join(format!("fake-python-{mode}"));
        std::fs::write(&py, format!("#!/bin/sh\nprintf '%s\\n' '{}'\n", payload)).unwrap();
        std::fs::set_permissions(&py, std::fs::Permissions::from_mode(0o700)).unwrap();

        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test_name, "--nocapture"])
            .env(CHILD, mode)
            .env("SHELLX_CUT_HOME", &home)
            .env("CUTD_ADAPTER_PYTHON", &py)
            .env("CUTD_GENERATE_STORYBOARD_ADAPTER", &adapter)
            .env_remove("RELEASE_RUNNER_NATIVE_RUNTIME_CONTEXT")
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "mode={mode} child failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn capture_tracing_fields<F, R>(run: F) -> (R, Vec<Vec<String>>)
    where
        F: FnOnce() -> R,
    {
        use std::sync::{Arc, Mutex};
        use tracing::field::{Field, Visit};
        use tracing::span::{Attributes, Id, Record};
        use tracing::{Event, Metadata, Subscriber};

        #[derive(Clone, Default)]
        struct Capture(Arc<Mutex<Vec<Vec<String>>>>);

        struct FieldCollector(Vec<String>);
        impl Visit for FieldCollector {
            fn record_debug(&mut self, field: &Field, _value: &dyn std::fmt::Debug) {
                self.0.push(field.name().to_string());
            }
        }

        impl Subscriber for Capture {
            fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
                true
            }
            fn new_span(&self, _span: &Attributes<'_>) -> Id {
                Id::from_u64(1)
            }
            fn record(&self, _span: &Id, _values: &Record<'_>) {}
            fn record_follows_from(&self, _span: &Id, _follows: &Id) {}
            fn event(&self, event: &Event<'_>) {
                let mut collector = FieldCollector(Vec::new());
                event.record(&mut collector);
                self.0.lock().unwrap().push(collector.0);
            }
            fn enter(&self, _span: &Id) {}
            fn exit(&self, _span: &Id) {}
        }

        // While only one dispatcher exists, tracing decides a new call site's
        // interest from the registering thread's own dispatcher alone. A sibling
        // test that logs from the same call site without a capture would then
        // switch the site off for this capture. Two permanent dispatchers force
        // the path that asks every dispatcher.
        static ANCHORS: std::sync::OnceLock<[tracing::Dispatch; 2]> = std::sync::OnceLock::new();
        ANCHORS.get_or_init(|| {
            [
                tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()),
                tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()),
            ]
        });

        let capture = Capture::default();
        let result = tracing::subscriber::with_default(capture.clone(), run);
        let events = capture.0.lock().unwrap().clone();
        (result, events)
    }

    fn assert_single_run_diagnostic_log(events: &[Vec<String>], id_field: &str) {
        let matching: Vec<&Vec<String>> = events
            .iter()
            .filter(|fields| fields.iter().any(|f| f == id_field))
            .collect();
        assert_eq!(
            matching.len(),
            1,
            "expected 1 {id_field} log event: {events:?}"
        );
        let fields = matching[0];
        assert!(
            !fields.iter().any(|f| f == "exit_code"),
            "log must not include exit_code: {fields:?}"
        );
        let non_id: Vec<&String> = fields
            .iter()
            .filter(|f| *f != id_field && *f != "message")
            .collect();
        assert_eq!(
            non_id.len(),
            1,
            "log must include only {id_field} and one kind/code field: {fields:?}"
        );
        assert!(
            non_id[0] == "kind" || non_id[0] == "code",
            "unexpected field besides {id_field}: {fields:?}"
        );
    }

    #[test]
    fn storyboard_adapter_io_and_exit_failures_log_only_run_id_and_one_kind_or_code() {
        let dir = tempfile::tempdir().unwrap();
        let adapter = dir.path().join("adapter.py");
        std::fs::write(&adapter, b"# placeholder").unwrap();
        let missing_python = dir.path().join("missing-python");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (io_env, io_events) = capture_tracing_fields(|| {
            runtime.block_on(run_generate_storyboard_adapter(
                AdapterRuntime {
                    python: Some(missing_python),
                    script: Some(adapter.clone()),
                    native_context: false,
                },
                &json!({}),
                5_000,
            ))
        });
        assert_eq!(io_env["status"], "error");
        assert_single_run_diagnostic_log(&io_events, "storyboard_run_id");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let py_exit = dir.path().join("python-exit");
            std::fs::write(&py_exit, "#!/bin/sh\necho 'STDERR_MARKER' >&2\nexit 17\n").unwrap();
            std::fs::set_permissions(&py_exit, std::fs::Permissions::from_mode(0o700)).unwrap();
            let (exit_env, exit_events) = capture_tracing_fields(|| {
                runtime.block_on(run_generate_storyboard_adapter(
                    AdapterRuntime {
                        python: Some(py_exit),
                        script: Some(adapter),
                        native_context: false,
                    },
                    &json!({}),
                    5_000,
                ))
            });
            assert_eq!(exit_env["status"], "error");
            assert_single_run_diagnostic_log(&exit_events, "storyboard_run_id");
        }
    }

    #[cfg(unix)]
    #[test]
    fn generate_storyboard_preview_and_insert_refusals_keep_scene_id_markers_out_of_reason() {
        run_storyboard_scene_id_refusal_case("preview_assemble_slot");
        run_storyboard_scene_id_refusal_case("insert_assemble_slot");
        run_storyboard_scene_id_refusal_case("insert_template_fail");
    }

    #[cfg(unix)]
    fn run_storyboard_scene_id_refusal_case(mode: &str) {
        use std::os::unix::fs::PermissionsExt;

        const CHILD: &str = "CUT_STORYBOARD_SCENE_ID_REFUSAL_CHILD";
        const MARKER_ERR: &str = "STDERR_MARKER";
        const MARKER_UNIX_PATH: &str = "/private/storyboard/scene-id";
        const MARKER_WIN_PATH: &str = r"C:\private\storyboard\scene-id";
        const MARKER_HTML: &str = "<img src=x onerror=alert(1)>";

        if let Ok(child_mode) = std::env::var(CHILD) {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let state = AppState::new();
                let dir = tempfile::tempdir().unwrap();
                let created = dispatch_send(
                    &state,
                    "project.create",
                    json!({"name": "sb-scene-id", "dir": dir.path().join("sb-scene-id.cutproj")}),
                    Actor::system(),
                )
                .await;
                assert!(created.ok, "{:?}", created.error);
                let policy = if child_mode == "preview_assemble_slot" {
                    "preview"
                } else {
                    "insert"
                };
                let reply = generate_storyboard(
                    &state,
                    json!({"input": "Plan a launch video", "mode": "quick_prompt", "policy": policy}),
                    Actor::system(),
                )
                .await
                .unwrap();
                assert!(reply.ok, "{:?}", reply.error);
                let result = reply.result.unwrap();
                assert_eq!(result["status"], "error", "{result}");
                let reason = result["reason"].as_str().unwrap_or_default();
                assert!(!reason.is_empty(), "expected refusal reason: {result}");
                assert!(
                    reason.contains("scene 1 "),
                    "expected scene position in refusal reason: {reason}"
                );
                let mut check_json = json!({
                    "reason": result["reason"],
                    "warnings": result["warnings"],
                });
                if child_mode == "insert_template_fail" {
                    check_json["insert_reason"] = result["insert"]["reason"].clone();
                }
                let serialized = serde_json::to_string(&check_json).unwrap();
                for marker in [
                    MARKER_ERR,
                    MARKER_UNIX_PATH,
                    MARKER_WIN_PATH,
                    MARKER_HTML,
                    "<img",
                    "onerror",
                ] {
                    assert!(
                        !serialized.contains(marker),
                        "mode={child_mode} leaked scene_id marker {marker}: {serialized}"
                    );
                }
            });
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let adapter = dir.path().join("generate_storyboard_adapter.py");
        std::fs::write(&adapter, b"# placeholder").unwrap();
        let dirty_scene_id =
            format!("{MARKER_UNIX_PATH} {MARKER_WIN_PATH} {MARKER_ERR} {MARKER_HTML}");
        let scene = match mode {
            "preview_assemble_slot" | "insert_assemble_slot" => json!({
                "scene_id": dirty_scene_id,
                "index": 1,
                "role": "broll",
                "source": "assemble_slot",
                "query": "product demo",
                "range_ms": [0, 3000],
            }),
            "insert_template_fail" => json!({
                "scene_id": dirty_scene_id,
                "index": 1,
                "role": "lower-third",
                "source": "generate_template",
                "template_id": "builtin.lower-third.clean",
                "range_ms": [0, 3000],
                "params": {"accent": "#FFD24A"},
            }),
            other => panic!("unexpected mode {other}"),
        };
        let payload = json!({
            "schema": "shellx-cut/generate-storyboard-result/1",
            "status": "completed",
            "backend": {"provider": "codex", "model": null},
            "storyboard": {
                "schema": "shellx-cut/generate-storyboard/1",
                "storyboard_id": format!("sb-{MARKER_ERR}"),
                "mode": "quick_prompt",
                "status": "valid",
                "scenes": [scene],
                "brief_meta": {"stated": [], "inferred": [], "missing": []},
                "missing_assets": [],
                "validation": {"missing_inputs": []}
            },
            "questions": [],
            "warnings": [],
        });
        let py = dir.path().join(format!("fake-python-scene-{mode}"));
        std::fs::write(&py, format!("#!/bin/sh\nprintf '%s\\n' '{}'\n", payload)).unwrap();
        std::fs::set_permissions(&py, std::fs::Permissions::from_mode(0o700)).unwrap();

        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "generate_handlers::storyboard_question_tests::generate_storyboard_preview_and_insert_refusals_keep_scene_id_markers_out_of_reason",
                "--nocapture",
            ])
            .env(CHILD, mode)
            .env("SHELLX_CUT_HOME", &home)
            .env("CUTD_ADAPTER_PYTHON", &py)
            .env("CUTD_GENERATE_STORYBOARD_ADAPTER", &adapter)
            .env_remove("RELEASE_RUNNER_NATIVE_RUNTIME_CONTEXT")
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "mode={mode} child failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn generate_prompt_failures_and_warnings_keep_markers_out_of_reason_and_warnings() {
        let dir = tempfile::tempdir().unwrap();
        let marker_dir = dir.path().join("fx204-prompt-io-marker");
        std::fs::create_dir_all(&marker_dir).unwrap();
        let adapter = marker_dir.join("adapter.py");
        std::fs::write(&adapter, b"# placeholder").unwrap();
        let missing_python = marker_dir.join("missing-python");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (io_env, io_events) = capture_tracing_fields(|| {
            runtime.block_on(run_generate_prompt_adapter(
                AdapterRuntime {
                    python: Some(missing_python),
                    script: Some(adapter.clone()),
                    native_context: false,
                },
                &json!({}),
                5_000,
            ))
        });
        assert_eq!(io_env["status"], "error");
        let io_reason = io_env["reason"].as_str().unwrap_or_default();
        assert!(
            !io_reason.contains("io error:")
                && !io_reason.contains("fx204-prompt-io-marker")
                && !io_reason.contains("os error"),
            "prompt adapter I/O failure leaked raw detail: {io_reason}"
        );
        assert_single_run_diagnostic_log(&io_events, "prompt_run_id");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let py_exit = marker_dir.join("python-exit");
            std::fs::write(
                &py_exit,
                "#!/bin/sh\nprintf '%s\\n' 'FX204_PR_STDERR /private/pr/secret.py' >&2\nexit 17\n",
            )
            .unwrap();
            std::fs::set_permissions(&py_exit, std::fs::Permissions::from_mode(0o700)).unwrap();
            let (exit_env, exit_events) = capture_tracing_fields(|| {
                runtime.block_on(run_generate_prompt_adapter(
                    AdapterRuntime {
                        python: Some(py_exit),
                        script: Some(adapter.clone()),
                        native_context: false,
                    },
                    &json!({}),
                    5_000,
                ))
            });
            let exit_reason = exit_env["reason"].as_str().unwrap_or_default();
            assert!(
                !exit_reason.contains("FX204_PR_STDERR")
                    && !exit_reason.contains("/private/pr/secret.py")
                    && !exit_reason.contains("exit Some("),
                "prompt adapter stderr leaked into reason: {exit_reason}"
            );
            assert_single_run_diagnostic_log(&exit_events, "prompt_run_id");

            let py_bad_json = marker_dir.join("python-bad-json");
            std::fs::write(
                &py_bad_json,
                "#!/bin/sh\nprintf '%s\\n' 'FX204_PR_STDOUT <img src=x> /private/pr/out.txt'\n",
            )
            .unwrap();
            std::fs::set_permissions(&py_bad_json, std::fs::Permissions::from_mode(0o700)).unwrap();
            let (json_env, json_events) = capture_tracing_fields(|| {
                runtime.block_on(run_generate_prompt_adapter(
                    AdapterRuntime {
                        python: Some(py_bad_json),
                        script: Some(adapter),
                        native_context: false,
                    },
                    &json!({}),
                    5_000,
                ))
            });
            let json_reason = json_env["reason"].as_str().unwrap_or_default();
            assert!(
                !json_reason.contains("FX204_PR_STDOUT")
                    && !json_reason.contains("/private/pr/out.txt")
                    && !json_reason.contains("non-JSON ("),
                "prompt adapter stdout leaked into reason: {json_reason}"
            );
            assert_single_run_diagnostic_log(&json_events, "prompt_run_id");

            let warnings = generate_prompt_warnings(&json!({
                "warnings": [
                    "agent claude failed, trying next: /private/pr/secret STDERR_MARKER <img src=x>"
                ]
            }));
            let serialized_warnings = serde_json::to_string(&warnings).unwrap();
            assert!(
                !serialized_warnings.contains("STDERR_MARKER")
                    && !serialized_warnings.contains("/private/pr/secret")
                    && !serialized_warnings.contains("<img"),
                "prompt warnings leaked raw detail: {serialized_warnings}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn generate_motion_preview_maps_connector_warnings_to_fixed_cut_text() {
        run_motion_generate_marker_case("preview_warn");
    }

    #[cfg(unix)]
    #[test]
    fn generate_motion_insert_maps_nested_connector_warnings_to_fixed_cut_text() {
        run_motion_generate_marker_case("insert_warn");
    }

    #[test]
    fn generate_prompt_validation_errors_never_include_raw_adapter_values() {
        let markers = [
            "/private/prompt/secret",
            r"C:\private\prompt\secret",
            "STDERR_MARKER",
            "<img src=x onerror=alert(1)>",
            "relative/notes.txt",
            "unknown.adapter.template",
        ];
        let unknown_tpl = format!(
            "unknown.adapter.template {} {} {} {} {}",
            markers[0], markers[1], markers[2], markers[3], markers[4]
        );
        let validation = validate_generate_prompt_plan(
            &json!({
                "template_id": unknown_tpl,
                "params": {}
            }),
            Some("builtin.lower-third.clean"),
        );
        assert_eq!(validation["ok"], json!(false));
        let errors = validation["errors"].as_array().unwrap();
        assert!(!errors.is_empty());
        let serialized = serde_json::to_string(&validation).unwrap();
        for marker in markers {
            assert!(
                !serialized.contains(marker),
                "prompt validation leaked {marker}: {serialized}"
            );
        }

        let unknown_param = format!(
            "secret_notes.txt {} {} {} {}",
            markers[0], markers[1], markers[2], markers[3]
        );
        let param_validation = validate_generate_prompt_plan(
            &json!({
                "template_id": "builtin.lower-third.clean",
                "params": {
                    "name": "Ada",
                    unknown_param: "value"
                }
            }),
            None,
        );
        assert_eq!(param_validation["ok"], json!(false));
        let param_serialized = serde_json::to_string(&param_validation).unwrap();
        for marker in [
            "secret_notes.txt",
            markers[0],
            markers[1],
            markers[2],
            markers[3],
        ] {
            assert!(
                !param_serialized.contains(marker),
                "prompt param validation leaked {marker}: {param_serialized}"
            );
        }

        let missing_required = validate_generate_prompt_plan(
            &json!({
                "template_id": "builtin.lower-third.clean",
                "params": {}
            }),
            None,
        );
        assert_eq!(missing_required["ok"], json!(false));
        assert!(serde_json::to_string(&missing_required["errors"])
            .unwrap()
            .contains("name"));
    }

    #[test]
    fn generate_storyboard_validation_errors_never_include_raw_adapter_values() {
        let markers = [
            "/private/sb/secret",
            r"C:\private\sb\secret",
            "STDERR_MARKER",
            "<img src=x onerror=alert(1)>",
            "relative/sb-notes.txt",
            "unknown.sb.template",
        ];
        let bad_source = format!(
            "bad-src {} {} {} {} {}",
            markers[0], markers[1], markers[2], markers[3], markers[4]
        );
        let bad_tpl = format!(
            "unknown.sb.template {} {} {} {} {}",
            markers[0], markers[1], markers[2], markers[3], markers[4]
        );
        let (validation, _) = validate_generate_storyboard(&json!({
            "schema": "shellx-cut/generate-storyboard/1",
            "mode": "quick_prompt",
            "status": "valid",
            "scenes": [
                {
                    "scene_id": "s1",
                    "index": 1,
                    "role": "title",
                    "source": bad_source,
                    "range_ms": [0, 2000]
                },
                {
                    "scene_id": "s2",
                    "index": 2,
                    "role": "lower-third",
                    "source": "generate_template",
                    "template_id": bad_tpl,
                    "range_ms": [2000, 4000]
                }
            ]
        }));
        assert_eq!(validation["ok"], json!(false));
        let errors = serde_json::to_string(&validation["errors"]).unwrap();
        assert!(errors.contains("scene[0]"), "expected position: {errors}");
        assert!(errors.contains("scene[1]"), "expected position: {errors}");
        let serialized = serde_json::to_string(&validation).unwrap();
        for marker in markers {
            assert!(
                !serialized.contains(marker),
                "storyboard validation leaked {marker}: {serialized}"
            );
        }
    }

    #[test]
    fn motion_sanitizer_and_validation_edge_cases_hold() {
        let mut motion_result = json!({
            "warnings": ["   ", "Target cannot lower shader layers: /private/x STDERR_MARKER"],
            "connector": {
                "warnings": ["", "connector warn C:\\private\\y <img src=x>"],
                "receipt": {
                    "warnings": ["receipt warn notes.txt"]
                },
                "unsupported": [{
                    "layerId": "fx1",
                    "reason": "cannot lower shader layers at /private/z"
                }]
            }
        });
        let top = sanitize_motion_generate_result(&mut motion_result, MOTION_WARNING_PREVIEW);
        assert_eq!(
            top,
            vec![
                MOTION_WARNING_UNSUPPORTED.to_string(),
                MOTION_WARNING_PREVIEW.to_string(),
            ]
        );
        let serialized = serde_json::to_string(&motion_result).unwrap();
        for marker in [
            "/private/x",
            r"C:\private\y",
            "/private/z",
            "STDERR_MARKER",
            "<img",
            "notes.txt",
        ] {
            assert!(
                !serialized.contains(marker),
                "sanitized motion result leaked {marker}: {serialized}"
            );
        }

        let mut empty_warn = json!({
            "warnings": ["", "   "],
            "connector": {"warnings": ["  "]}
        });
        let empty_top = sanitize_motion_generate_result(&mut empty_warn, MOTION_WARNING_PREVIEW);
        assert!(empty_top.is_empty());
        assert_eq!(empty_warn["warnings"], json!([]));
        assert_eq!(empty_warn["connector"]["warnings"], json!([]));

        let dirty_hint_validation = validate_generate_prompt_plan(
            &json!({"template_id": "unknown.plan.tpl", "params": {}}),
            Some("unknown.hint.tpl /private/hint STDERR_MARKER <img src=x>"),
        );
        let hint_serialized = serde_json::to_string(&dirty_hint_validation).unwrap();
        for marker in [
            "unknown.plan.tpl",
            "unknown.hint.tpl",
            "/private/hint",
            "STDERR_MARKER",
            "<img",
        ] {
            assert!(
                !hint_serialized.contains(marker),
                "dirty hint validation leaked {marker}: {hint_serialized}"
            );
        }

        let (non_obj_sb, _) = validate_generate_storyboard(&json!("not-an-object"));
        assert_eq!(non_obj_sb["ok"], json!(false));
        let non_obj_plan = validate_generate_prompt_plan(&json!(null), None);
        assert_eq!(non_obj_plan["ok"], json!(false));
    }

    #[test]
    fn motion_connector_allowlist_strips_extra_fields_and_non_string_reasons() {
        let dir = tempfile::tempdir().unwrap();
        let preview_png = dir.path().join("preview.png");
        let render_mp4 = dir.path().join("render.mp4");
        let plan_json = dir.path().join("plan.json");
        let pkg_dir = dir.path().join("package");
        let receipt_json = dir.path().join("receipt.json");
        std::fs::write(&preview_png, b"png").unwrap();
        std::fs::write(&render_mp4, b"mp4").unwrap();
        std::fs::write(&plan_json, b"{}").unwrap();
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(&receipt_json, b"{}").unwrap();

        let dirty = "STDERR_MARKER /private/motion/secret <img src=x onerror=alert(1)>";
        let mut motion_result = json!({
            "policy": "preview",
            "template": "editable-lower-third",
            "params": {"title": "Hi"},
            "motion_job_id": "cut:job-1",
            "warnings": ["raw preview warn", {"nested": dirty}],
            "preview": {
                "outputPath": preview_png,
                "plannedPath": "/tmp/outside-cut-root/planned.png",
                "width": 1280,
                "height": 720,
                "diagnostic": dirty
            },
            "render": {
                "outputPath": render_mp4,
                "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "byteLength": 1024,
                "durationMs": 1500,
                "preset": "mp4-h264",
                "diagnostic": dirty
            },
            "artifacts": [
                {
                    "id": "art-1",
                    "role": "preview",
                    "schema": "shellx-motion/artifact-handle@1",
                    "mediaType": "image/png",
                    "path": preview_png,
                    "diagnostic": dirty
                },
                "raw-prose-artifact STDERR_MARKER"
            ],
            "receiptPath": receipt_json,
            "connector": {
                "ok": true,
                "schema": "shellx-motion/connector-result@1",
                "jobId": "cut:job-1",
                "packageId": "pkg-lower-third",
                "motionId": "motion-lower-third",
                "mode": "rendered_media",
                "targetId": "shellx-cut",
                "cutPlanPath": plan_json,
                "packageDir": pkg_dir,
                "receiptPath": receipt_json,
                "diagnostic": dirty,
                "stderrTail": dirty,
                "preview": {
                    "outputPath": preview_png,
                    "width": 1280,
                    "height": 720,
                    "diagnostic": dirty
                },
                "render": {
                    "outputPath": render_mp4,
                    "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                    "byteLength": 1024,
                    "durationMs": 1500,
                    "preset": "mp4-h264",
                    "diagnostic": dirty
                },
                "receipt": {
                    "schema": "shellx-motion/receipt@1",
                    "id": "rcpt-1",
                    "operation": "connector.template-to-cut",
                    "status": "warning",
                    "packageId": "pkg-lower-third",
                    "lane": "connector",
                    "createdAt": "2026-12-06T00:00:00Z",
                    "inputHashes": {
                        "motion": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                        "badKey": dirty
                    },
                    "output": {
                        "mode": "rendered_media",
                        "targetId": "shellx-cut",
                        "operationCount": 1,
                        "unsupportedCount": 4,
                        "extraNote": dirty
                    },
                    "warnings": ["receipt warn", 123],
                    "debugLog": dirty
                },
                "unsupported": [
                    {
                        "id": "u-obj",
                        "layerId": "fx-shader",
                        "kind": "shader",
                        "feature": "layer.type:shader",
                        "reason": {"detail": dirty},
                        "diagnostic": dirty
                    },
                    {
                        "id": "u-num",
                        "layerId": "fx-num",
                        "kind": "filter",
                        "reason": 42
                    },
                    {
                        "id": "u-arr",
                        "layerId": "fx-arr",
                        "kind": "particle",
                        "reason": [dirty]
                    },
                    {
                        "id": "u-bool",
                        "layerId": "fx-bool",
                        "kind": "3d",
                        "reason": true
                    }
                ],
                "artifacts": [
                    {
                        "id": "art-1",
                        "role": "preview",
                        "schema": "shellx-motion/artifact-handle@1",
                        "mediaType": "image/png",
                        "path": preview_png,
                        "diagnostic": dirty
                    }
                ],
                "warnings": ["connector warn", {"raw": dirty}]
            }
        });

        let roots = MotionPathRoots::new(Some(dir.path()), None);
        let warnings = sanitize_motion_generate_result_with_roots(
            &mut motion_result,
            MOTION_WARNING_PREVIEW,
            &roots,
        );
        assert_eq!(warnings, vec![MOTION_WARNING_PREVIEW.to_string()]);

        let serialized = serde_json::to_string(&motion_result).unwrap();
        for marker in [
            "STDERR_MARKER",
            "/private/motion/secret",
            "<img",
            "onerror",
            "diagnostic",
            "stderrTail",
            "debugLog",
            "extraNote",
            "raw-prose-artifact",
            "badKey",
            "outside-cut-root",
        ] {
            assert!(
                !serialized.contains(marker),
                "sanitized motion result leaked {marker}: {serialized}"
            );
        }

        let connector = &motion_result["connector"];
        assert_eq!(connector["ok"], json!(true));
        assert_eq!(connector["jobId"], json!("cut:job-1"));
        assert_eq!(connector["packageId"], json!("pkg-lower-third"));
        assert_eq!(connector["motionId"], json!("motion-lower-third"));
        assert_eq!(connector["preview"]["outputPath"], json!(preview_png));
        assert_eq!(connector["preview"]["width"], json!(1280));
        assert_eq!(motion_result["preview"]["outputPath"], json!(preview_png));
        assert!(motion_result["preview"].get("plannedPath").is_none());
        assert!(motion_result["preview"].get("diagnostic").is_none());
        assert_eq!(connector["render"]["outputPath"], json!(render_mp4));
        assert_eq!(connector["cutPlanPath"], json!(plan_json));
        assert_eq!(connector["packageDir"], json!(pkg_dir));
        assert_eq!(connector["receiptPath"], json!(receipt_json));
        assert_eq!(connector["receipt"]["id"], json!("rcpt-1"));
        assert_eq!(connector["receipt"]["output"]["operationCount"], json!(1));
        assert_eq!(connector["receipt"]["output"]["unsupportedCount"], json!(4));
        assert_eq!(
            connector["receipt"]["inputHashes"]
                .as_object()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(connector["artifacts"].as_array().unwrap().len(), 1);
        assert_eq!(motion_result["artifacts"].as_array().unwrap().len(), 1);
        assert_eq!(connector["unsupported"].as_array().unwrap().len(), 4);
        for idx in 0..4 {
            assert_eq!(
                connector["unsupported"][idx]["reason"],
                json!(MOTION_WARNING_UNSUPPORTED)
            );
        }
        assert_eq!(connector["unsupported"][0]["id"], json!("u-obj"));
        assert_eq!(connector["unsupported"][0]["layerId"], json!("fx-shader"));
        assert_eq!(connector["unsupported"][0]["kind"], json!("shader"));
        assert_eq!(
            connector["unsupported"][0]["feature"],
            json!("layer.type:shader")
        );

        let mut empty_case = json!({"warnings": [], "connector": {}});
        assert!(
            sanitize_motion_generate_result(&mut empty_case, MOTION_WARNING_PREVIEW).is_empty()
        );
        assert_eq!(empty_case["connector"], json!({}));

        let mut null_case = Value::Null;
        assert!(sanitize_motion_generate_result(&mut null_case, MOTION_WARNING_PREVIEW).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn generate_motion_preview_allowlists_connector_fields_and_drops_extra_prose() {
        run_motion_generate_marker_case("preview_connector_allowlist");
    }

    #[cfg(unix)]
    #[test]
    fn generate_motion_insert_allowlists_connector_fields_and_drops_extra_prose() {
        run_motion_generate_marker_case("insert_connector_allowlist");
    }

    #[cfg(unix)]
    #[test]
    fn generate_motion_preview_maps_connector_errors_to_fixed_cut_text() {
        run_motion_generate_marker_case("preview_stderr_err");
        run_motion_generate_marker_case("preview_json_err");
    }

    #[cfg(unix)]
    #[test]
    fn generate_storyboard_and_prompt_map_delegated_motion_causes_keeping_code() {
        run_motion_generate_marker_case("storyboard_preview_json_err");
        run_motion_generate_marker_case("storyboard_preview_missing_cli");
        run_motion_generate_marker_case("storyboard_preview_cancel");
        run_motion_generate_marker_case("storyboard_insert_json_err");
        run_motion_generate_marker_case("prompt_preview_json_err");
    }

    #[test]
    fn delegated_generate_error_sanitizer_keeps_code_and_drops_paths_while_keeping_cut_conflicts() {
        let dirty = sanitize_delegated_generate_error(
            CutError::new(
                error_codes::IO,
                r"output path C:\private\secret\frame.png is a link",
                "the chosen output is not a regular unlinked file: /private/secret/target",
            )
            .with_suggested_action("inspect /private/secret/target"),
        );
        assert_eq!(dirty.code, error_codes::IO);
        assert!(!dirty.message.contains(r"C:\private"));
        assert!(!dirty.cause.contains("/private/secret"));
        assert!(!dirty
            .suggested_action
            .as_deref()
            .unwrap()
            .contains("/private/secret"));

        let locked = sanitize_delegated_generate_error(
            CutError::new(
                error_codes::CONFLICT,
                "Track is locked",
                "track 'title1' is locked",
            )
            .with_suggested_action("Unlock with edit.track_lock before editing."),
        );
        assert_eq!(locked.code, error_codes::CONFLICT);
        assert_eq!(locked.message, "Track is locked");
        assert_eq!(locked.cause, "track 'title1' is locked");
    }

    #[cfg(unix)]
    fn run_motion_generate_marker_case(mode: &str) {
        use std::os::unix::fs::PermissionsExt;

        const CHILD: &str = "CUT_MOTION_GENERATE_MARKER_CHILD";
        const MARKER_ERR: &str = "STDERR_MARKER";
        const MARKER_UNIX_PATH: &str = "/private/motion/secret";
        const MARKER_WIN_PATH: &str = r"C:\private\motion\secret";
        const MARKER_REL_FILE: &str = "relative-motion-secret.log";
        const MARKER_HTML: &str = "<img src=x onerror=alert(1)>";

        if let Ok(child_mode) = std::env::var(CHILD) {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let state = AppState::new();
                let dir = tempfile::tempdir().unwrap();
                let created = dispatch_send(
                    &state,
                    "project.create",
                    json!({"name": "motion-sb", "dir": dir.path().join("motion-sb.cutproj")}),
                    Actor::system(),
                )
                .await;
                assert!(created.ok, "{:?}", created.error);

                let assert_clean = |label: &str, value: &Value| {
                    let text = serde_json::to_string(value).unwrap();
                    for forbidden in [
                        MARKER_ERR,
                        MARKER_UNIX_PATH,
                        MARKER_WIN_PATH,
                        MARKER_REL_FILE,
                        MARKER_HTML,
                        "<img",
                        "onerror",
                        "os error",
                        "No such file",
                    ] {
                        assert!(
                            !text.contains(forbidden),
                            "{label} leaked {forbidden}: {text}"
                        );
                    }
                };

                match child_mode.as_str() {
                    "preview_warn" => {
                        let reply = generate_preview(
                            &state,
                            json!({"id": "builtin.motion.lower-third", "params": {"title": "Hi"}}),
                        )
                        .await
                        .unwrap();
                        assert!(reply.ok, "{:?}", reply.error);
                        let result = reply.result.unwrap();
                        let warnings = result["warnings"].as_array().unwrap();
                        assert!(!warnings.is_empty(), "expected mapped warning: {result}");
                        assert_clean("preview_warn", &result["warnings"]);
                        let motion_warnings = result["motion"]["warnings"].as_array().unwrap();
                        assert!(
                            !motion_warnings.is_empty(),
                            "expected mapped nested motion warnings: {result}"
                        );
                        assert_clean("preview_warn_motion", &result["motion"]["warnings"]);
                        let connector_warnings =
                            result["motion"]["connector"]["warnings"].as_array().unwrap();
                        assert!(
                            !connector_warnings.is_empty(),
                            "expected mapped nested connector warnings: {result}"
                        );
                        assert_clean(
                            "preview_warn_connector",
                            &result["motion"]["connector"]["warnings"],
                        );
                    }
                    "insert_warn" => {
                        let reply = generate_insert(
                            &state,
                            json!({"id": "builtin.motion.lower-third", "params": {"title": "Hi"}}),
                            Actor::system(),
                        )
                        .await
                        .unwrap();
                        assert!(reply.ok, "{:?}", reply.error);
                        let result = reply.result.unwrap();
                        let nested_warnings = result["result"]["warnings"].as_array().unwrap();
                        assert!(
                            !nested_warnings.is_empty(),
                            "expected mapped nested insert warnings: {result}"
                        );
                        assert_clean("insert_warn_result", &result["result"]["warnings"]);
                        let connector_warnings = result["result"]["connector"]["warnings"]
                            .as_array()
                            .unwrap();
                        assert!(
                            !connector_warnings.is_empty(),
                            "expected mapped nested insert connector warnings: {result}"
                        );
                        assert_clean(
                            "insert_warn_connector",
                            &result["result"]["connector"]["warnings"],
                        );
                    }
                    "preview_connector_allowlist" => {
                        let reply = dispatch_send(
                            &state,
                            "generate.preview",
                            json!({"id": "builtin.motion.lower-third", "params": {"title": "Hi"}}),
                            Actor::system(),
                        )
                        .await;
                        assert!(reply.ok, "{:?}", reply.error);
                        let result = reply.result.unwrap();
                        assert_clean("preview_connector_allowlist", &result);
                        let serialized = serde_json::to_string(&result).unwrap();
                        for forbidden_key in ["diagnostic", "debugLog", "extraNote"] {
                            assert!(
                                !serialized.contains(forbidden_key),
                                "preview reply retained unallowlisted key {forbidden_key}: {serialized}"
                            );
                        }
                        let connector = &result["motion"]["connector"];
                        assert_eq!(connector["ok"], json!(true));
                        assert_eq!(connector["jobId"], json!("cut:preview-1"));
                        assert_eq!(result["motion"]["motion_job_id"], json!("cut:preview-1"));
                        assert_eq!(connector["packageId"], json!("pkg-lower-third"));
                        assert_eq!(connector["motionId"], json!("motion-lower-third"));
                        assert!(
                            connector["preview"]["outputPath"]
                                .as_str()
                                .is_some_and(|p| p.ends_with("motion-preview.png")),
                            "{result}"
                        );
                        assert_eq!(
                            result["motion"]["preview"]["outputPath"],
                            connector["preview"]["outputPath"]
                        );
                        assert_eq!(connector["preview"]["width"], json!(1280));
                        assert!(
                            connector["receiptPath"]
                                .as_str()
                                .is_some_and(|p| p.ends_with("motion-receipt.json")),
                            "{result}"
                        );
                        assert_eq!(result["motion"]["receiptPath"], connector["receiptPath"]);
                        assert_eq!(connector["receipt"]["id"], json!("rcpt-preview-1"));
                        assert_eq!(
                            connector["receipt"]["output"]["unsupportedCount"],
                            json!(1)
                        );
                        assert_eq!(connector["unsupported"][0]["id"], json!("u1"));
                        assert_eq!(connector["unsupported"][0]["layerId"], json!("fx-shader"));
                        assert_eq!(connector["unsupported"][0]["kind"], json!("shader"));
                        assert_eq!(
                            connector["unsupported"][0]["feature"],
                            json!("layer.type:shader")
                        );
                        assert_eq!(
                            connector["unsupported"][0]["reason"],
                            json!(MOTION_WARNING_UNSUPPORTED)
                        );
                        assert_eq!(connector["artifacts"][0]["id"], json!("art-1"));
                        assert_eq!(connector["artifacts"][0]["role"], json!("preview"));
                    }
                    "insert_connector_allowlist" => {
                        let reply = dispatch_send(
                            &state,
                            "generate.insert",
                            json!({"id": "builtin.motion.lower-third", "params": {"title": "Hi"}}),
                            Actor::system(),
                        )
                        .await;
                        assert!(reply.ok, "{:?}", reply.error);
                        let result = reply.result.unwrap();
                        assert_clean("insert_connector_allowlist", &result);
                        let serialized = serde_json::to_string(&result).unwrap();
                        for forbidden_key in ["diagnostic", "debugLog", "extraNote"] {
                            assert!(
                                !serialized.contains(forbidden_key),
                                "insert reply retained unallowlisted key {forbidden_key}: {serialized}"
                            );
                        }
                        assert!(
                            !result["clips"].as_array().unwrap().is_empty(),
                            "{result}"
                        );
                        let connector = &result["result"]["connector"];
                        assert_eq!(connector["ok"], json!(true));
                        assert_eq!(connector["jobId"], json!("cut:insert-1"));
                        assert_eq!(result["result"]["motion_job_id"], json!("cut:insert-1"));
                        assert_eq!(connector["packageId"], json!("pkg-lower-third"));
                        assert_eq!(connector["motionId"], json!("motion-lower-third"));
                        assert!(
                            connector["render"]["outputPath"]
                                .as_str()
                                .is_some_and(|p| p.ends_with("motion-render.mp4")),
                            "{result}"
                        );
                        assert_eq!(
                            result["result"]["render"]["outputPath"],
                            connector["render"]["outputPath"]
                        );
                        assert!(
                            connector["cutPlanPath"]
                                .as_str()
                                .is_some_and(|p| p.ends_with("motion-plan.json")),
                            "{result}"
                        );
                        assert!(
                            connector["packageDir"]
                                .as_str()
                                .is_some_and(|p| p.ends_with("editable-lower-third")),
                            "{result}"
                        );
                        assert_eq!(connector["receipt"]["id"], json!("rcpt-insert-1"));
                        assert_eq!(
                            connector["receipt"]["output"]["operationCount"],
                            json!(1)
                        );
                        assert_eq!(
                            connector["receipt"]["output"]["unsupportedCount"],
                            json!(1)
                        );
                        assert_eq!(connector["unsupported"][0]["id"], json!("u1"));
                        assert_eq!(connector["unsupported"][0]["layerId"], json!("fx-shader"));
                        assert_eq!(connector["unsupported"][0]["kind"], json!("shader"));
                        assert_eq!(
                            connector["unsupported"][0]["reason"],
                            json!(MOTION_WARNING_UNSUPPORTED)
                        );
                        assert_eq!(connector["artifacts"][0]["id"], json!("art-1"));
                        assert_eq!(connector["artifacts"][0]["role"], json!("render"));
                    }
                    "preview_stderr_err" | "preview_json_err" => {
                        let err = generate_preview(
                            &state,
                            json!({"id": "builtin.motion.lower-third", "params": {"title": "Hi"}}),
                        )
                        .await
                        .unwrap_err();
                        let expected_code = if child_mode == "preview_json_err" {
                            error_codes::JOB_NOT_VISIBLE
                        } else {
                            error_codes::SIDECAR
                        };
                        assert_eq!(err.code, expected_code);
                        assert_clean(
                            &child_mode,
                            &json!({
                                "message": err.message,
                                "cause": err.cause,
                                "suggested_action": err.suggested_action,
                            }),
                        );
                    }
                    "storyboard_preview_json_err"
                    | "storyboard_preview_missing_cli"
                    | "storyboard_preview_cancel"
                    | "storyboard_insert_json_err" => {
                        let policy = if child_mode == "storyboard_insert_json_err" {
                            "insert"
                        } else {
                            "preview"
                        };
                        let reply = generate_storyboard(
                            &state,
                            json!({"input": "Motion intro", "mode": "quick_prompt", "policy": policy}),
                            Actor::system(),
                        )
                        .await
                        .unwrap();
                        assert!(reply.ok, "{:?}", reply.error);
                        let result = reply.result.unwrap();
                        assert_eq!(result["status"], "error", "{result}");
                        let expected_code = match child_mode.as_str() {
                            "storyboard_preview_json_err" | "storyboard_insert_json_err" => {
                                error_codes::JOB_NOT_VISIBLE
                            }
                            "storyboard_preview_cancel" => error_codes::RENDER_CANCELLED,
                            _ => error_codes::SIDECAR,
                        };
                        assert_eq!(result["code"], expected_code, "{result}");
                        assert!(
                            result["reason"]
                                .as_str()
                                .unwrap_or("")
                                .contains("scene 1 "),
                            "{result}"
                        );
                        assert_clean(
                            &child_mode,
                            &json!({
                                "reason": result["reason"],
                                "cause": result["cause"],
                                "suggested_action": result["suggested_action"],
                                "insert_reason": result.pointer("/insert/reason"),
                            }),
                        );
                    }
                    "prompt_preview_json_err" => {
                        let reply = generate_from_prompt(
                            &state,
                            json!({"prompt": "Motion intro", "policy": "preview", "agent": "auto"}),
                            Actor::system(),
                        )
                        .await
                        .unwrap();
                        assert!(reply.ok, "{:?}", reply.error);
                        let result = reply.result.unwrap();
                        assert_eq!(result["status"], "error", "{result}");
                        assert_eq!(result["code"], error_codes::JOB_NOT_VISIBLE, "{result}");
                        assert_clean(
                            &child_mode,
                            &json!({
                                "reason": result["reason"],
                                "cause": result["cause"],
                                "suggested_action": result["suggested_action"],
                            }),
                        );
                    }
                    other => panic!("unexpected mode {other}"),
                }
            });
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let templates = dir.path().join("motion-templates");
        let pkg = templates.join("editable-lower-third");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("manifest.json"), b"{}\n").unwrap();

        let preview_png = dir.path().join("motion-preview.png");
        std::fs::write(&preview_png, b"\x89PNG\r\n\x1a\n").unwrap();

        let dirty = format!(
            "{MARKER_ERR} {MARKER_UNIX_PATH} {MARKER_WIN_PATH} {MARKER_REL_FILE} {MARKER_HTML}"
        );
        let motion_cli = dir.path().join("motion-cli.sh");
        match mode {
            "preview_warn" => {
                let payload = json!({
                    "ok": true,
                    "warnings": [format!("connector warning: {dirty}")],
                    "preview": {"outputPath": "__OUT__/motion-preview.png"},
                });
                let script = format!(
                    "#!/bin/sh\nout=\"\"; prev=\"\"\nfor a in \"$@\"; do if [ \"$prev\" = \"--out\" ]; then out=\"$a\"; fi; prev=\"$a\"; done\nmkdir -p \"$out\"\ncp '{}' \"$out/motion-preview.png\"\nprintf '%s\\n' '{}' | sed \"s|__OUT__|$out|g\"\n",
                    preview_png.display(),
                    payload
                );
                std::fs::write(&motion_cli, script).unwrap();
                std::fs::set_permissions(&motion_cli, std::fs::Permissions::from_mode(0o700))
                    .unwrap();
            }
            "preview_connector_allowlist" => {
                let payload = json!({
                    "ok": true,
                    "jobId": "cut:preview-1",
                    "packageId": "pkg-lower-third",
                    "motionId": "motion-lower-third",
                    "diagnostic": dirty,
                    "warnings": [format!("connector warning: {dirty}")],
                    "preview": {
                        "outputPath": "__OUT__/motion-preview.png",
                        "width": 1280,
                        "height": 720,
                        "diagnostic": dirty
                    },
                    "receiptPath": "__OUT__/motion-receipt.json",
                    "receipt": {
                        "schema": "shellx-motion/receipt@1",
                        "id": "rcpt-preview-1",
                        "operation": "connector.template-to-cut",
                        "status": "warning",
                        "packageId": "pkg-lower-third",
                        "lane": "connector",
                        "createdAt": "2026-12-06T00:00:00Z",
                        "output": {
                            "mode": "rendered_media",
                            "targetId": "shellx-cut",
                            "operationCount": 1,
                            "unsupportedCount": 1,
                            "extraNote": dirty
                        },
                        "warnings": [format!("receipt warn: {dirty}")],
                        "debugLog": dirty
                    },
                    "unsupported": [{
                        "id": "u1",
                        "layerId": "fx-shader",
                        "kind": "shader",
                        "feature": "layer.type:shader",
                        "reason": {"detail": dirty},
                        "diagnostic": dirty
                    }],
                    "artifacts": [{
                        "id": "art-1",
                        "role": "preview",
                        "mediaType": "image/png",
                        "path": "__OUT__/motion-preview.png",
                        "diagnostic": dirty
                    }]
                });
                let script = format!(
                    "#!/bin/sh\nout=\"\"; prev=\"\"\nfor a in \"$@\"; do if [ \"$prev\" = \"--out\" ]; then out=\"$a\"; fi; prev=\"$a\"; done\nmkdir -p \"$out\"\ncp '{}' \"$out/motion-preview.png\"\nprintf '{{}}\\n' > \"$out/motion-receipt.json\"\nprintf '%s\\n' '{}' | sed \"s|__OUT__|$out|g\"\n",
                    preview_png.display(),
                    payload
                );
                std::fs::write(&motion_cli, script).unwrap();
                std::fs::set_permissions(&motion_cli, std::fs::Permissions::from_mode(0o700))
                    .unwrap();
            }
            "insert_warn" | "insert_connector_allowlist" => {
                let render_mp4 = dir.path().join("motion-render.mp4");
                std::fs::write(&render_mp4, b"fixture Motion output").unwrap();
                let plan_path = dir.path().join("motion-plan.json");
                let plan_json = json!({
                    "schema": "shellx-motion/cut-import-plan@1",
                    "ok": true,
                    "packageId": "pkg-fixture",
                    "motionId": "motion-fixture",
                    "targetId": "shellx-cut",
                    "mode": "editable_lowering",
                    "unsupported": [],
                    "document": {"width": 1920, "height": 1080, "fps": 30, "durationMs": 200},
                    "operations": [{
                        "verb": "cut.shape.create",
                        "sourceLayerId": "panel",
                        "startMs": 0,
                        "durationMs": 200,
                        "payload": {
                            "shape": "rounded-rect",
                            "fill": "#112233",
                            "transform": {"x": 64, "y": 108, "width": 960, "height": 216}
                        }
                    }],
                    "warnings": [format!("plan warning: {dirty}")],
                    "receipt": {
                        "schema": "shellx-motion/receipt@1",
                        "id": "fixture",
                        "operation": "cut.import.plan",
                        "status": "passed",
                        "packageId": "pkg-fixture",
                        "inputHashes": {},
                        "createdAt": "2026-07-12T00:00:00Z",
                        "lane": "cut",
                        "output": {"mode": "editable_lowering"},
                        "warnings": []
                    }
                });
                std::fs::write(&plan_path, serde_json::to_vec(&plan_json).unwrap()).unwrap();
                let payload = if mode == "insert_connector_allowlist" {
                    json!({
                        "ok": true,
                        "jobId": "cut:insert-1",
                        "packageId": "pkg-lower-third",
                        "motionId": "motion-lower-third",
                        "diagnostic": dirty,
                        "warnings": [format!("connector warning: {dirty}")],
                        "render": {
                            "outputPath": "__OUT__/motion-render.mp4",
                            "preset": "mp4-h264",
                            "diagnostic": dirty
                        },
                        "cutPlanPath": "__OUT__/motion-plan.json",
                        "packageDir": "__OUT__/editable-lower-third",
                        "receiptPath": "__OUT__/motion-receipt.json",
                        "receipt": {
                            "schema": "shellx-motion/receipt@1",
                            "id": "rcpt-insert-1",
                            "operation": "connector.template-to-cut",
                            "status": "warning",
                            "packageId": "pkg-lower-third",
                            "lane": "connector",
                            "createdAt": "2026-12-06T00:00:00Z",
                            "output": {
                                "mode": "rendered_media",
                                "targetId": "shellx-cut",
                                "operationCount": 1,
                                "unsupportedCount": 1,
                                "extraNote": dirty
                            },
                            "warnings": [format!("receipt warn: {dirty}")],
                            "debugLog": dirty
                        },
                        "unsupported": [{
                            "id": "u1",
                            "layerId": "fx-shader",
                            "kind": "shader",
                            "feature": "layer.type:shader",
                            "reason": {"detail": dirty},
                            "diagnostic": dirty
                        }],
                        "artifacts": [{
                            "id": "art-1",
                            "role": "render",
                            "mediaType": "video/mp4",
                            "path": "__OUT__/motion-render.mp4",
                            "diagnostic": dirty
                        }]
                    })
                } else {
                    json!({
                        "ok": true,
                        "warnings": [format!("connector warning: {dirty}")],
                        "render": {"outputPath": "__OUT__/motion-render.mp4"},
                        "cutPlanPath": "__OUT__/motion-plan.json",
                    })
                };
                let script = format!(
                    "#!/bin/sh\nout=\"\"; prev=\"\"\nfor a in \"$@\"; do if [ \"$prev\" = \"--out\" ]; then out=\"$a\"; fi; prev=\"$a\"; done\nmkdir -p \"$out/editable-lower-third\"\ncp '{}' \"$out/motion-render.mp4\"\ncp '{}' \"$out/motion-plan.json\"\nprintf '{{}}\\n' > \"$out/motion-receipt.json\"\nprintf '%s\\n' '{}' | sed \"s|__OUT__|$out|g\"\n",
                    render_mp4.display(),
                    plan_path.display(),
                    payload
                );
                std::fs::write(&motion_cli, script).unwrap();
                std::fs::set_permissions(&motion_cli, std::fs::Permissions::from_mode(0o700))
                    .unwrap();
            }
            "preview_stderr_err" => {
                std::fs::write(
                    &motion_cli,
                    format!("#!/bin/sh\nprintf '%s\\n' '{dirty}' >&2\nexit 1\n"),
                )
                .unwrap();
                std::fs::set_permissions(&motion_cli, std::fs::Permissions::from_mode(0o700))
                    .unwrap();
            }
            "preview_json_err"
            | "storyboard_preview_json_err"
            | "storyboard_insert_json_err"
            | "prompt_preview_json_err" => {
                let payload = json!({
                    "ok": false,
                    "error": {
                        "code": error_codes::JOB_NOT_VISIBLE,
                        "message": format!("upstream job error: {dirty}"),
                        "suggestedAction": format!("open workspace at {dirty}"),
                    }
                });
                std::fs::write(
                    &motion_cli,
                    format!("#!/bin/sh\nprintf '%s\\n' '{}'\nexit 1\n", payload),
                )
                .unwrap();
                std::fs::set_permissions(&motion_cli, std::fs::Permissions::from_mode(0o700))
                    .unwrap();
            }
            "storyboard_preview_cancel" => {
                let payload = json!({
                    "ok": false,
                    "cancelled": true,
                    "error": {
                        "code": error_codes::RENDER_CANCELLED,
                        "message": format!("upstream cancel: {dirty}"),
                    }
                });
                std::fs::write(
                    &motion_cli,
                    format!("#!/bin/sh\nprintf '%s\\n' '{}'\nexit 1\n", payload),
                )
                .unwrap();
                std::fs::set_permissions(&motion_cli, std::fs::Permissions::from_mode(0o700))
                    .unwrap();
            }
            "storyboard_preview_missing_cli" => {
                // Intentionally leave motion_cli absent to trigger OS spawn error.
            }
            other => panic!("unexpected mode {other}"),
        }

        let sb_adapter = dir.path().join("generate_storyboard_adapter.py");
        std::fs::write(&sb_adapter, b"# placeholder").unwrap();
        let sb_payload = json!({
            "schema": "shellx-cut/generate-storyboard-result/1",
            "status": "completed",
            "backend": {"provider": "fixture"},
            "storyboard": {
                "schema": "shellx-cut/generate-storyboard/1",
                "storyboard_id": "sb-motion",
                "mode": "quick_prompt",
                "status": "valid",
                "scenes": [{
                    "scene_id": "s1",
                    "index": 1,
                    "role": "lower-third",
                    "source": "generate_template",
                    "template_id": "builtin.motion.lower-third",
                    "range_ms": [0, 3000],
                    "params": {"title": "Hi"}
                }],
                "brief_meta": {"stated": [], "inferred": [], "missing": []},
                "missing_assets": [],
                "validation": {"missing_inputs": []}
            },
            "questions": [],
            "warnings": [],
        });
        let sb_py = dir.path().join("fake-python-sb");
        std::fs::write(
            &sb_py,
            format!("#!/bin/sh\nprintf '%s\\n' '{}'\n", sb_payload),
        )
        .unwrap();
        std::fs::set_permissions(&sb_py, std::fs::Permissions::from_mode(0o700)).unwrap();

        let pr_adapter = dir.path().join("generate_prompt_adapter.py");
        std::fs::write(&pr_adapter, b"# placeholder").unwrap();
        let pr_payload = json!({
            "schema": "shellx-cut/generate-plan/1",
            "status": "completed",
            "backend": {"provider": "fixture"},
            "plan": {
                "template_id": "builtin.motion.lower-third",
                "params": {"title": "Hi"}
            },
            "warnings": [],
        });
        let pr_py = dir.path().join("fake-python-pr");
        std::fs::write(
            &pr_py,
            format!("#!/bin/sh\nprintf '%s\\n' '{}'\n", pr_payload),
        )
        .unwrap();
        std::fs::set_permissions(&pr_py, std::fs::Permissions::from_mode(0o700)).unwrap();

        let (test_name, py_override, adapter_env, adapter_path) = match mode {
            "preview_warn" => (
                "generate_handlers::storyboard_question_tests::generate_motion_preview_maps_connector_warnings_to_fixed_cut_text",
                pr_py,
                "CUTD_GENERATE_PROMPT_ADAPTER",
                pr_adapter,
            ),
            "insert_warn" => (
                "generate_handlers::storyboard_question_tests::generate_motion_insert_maps_nested_connector_warnings_to_fixed_cut_text",
                pr_py,
                "CUTD_GENERATE_PROMPT_ADAPTER",
                pr_adapter,
            ),
            "preview_connector_allowlist" => (
                "generate_handlers::storyboard_question_tests::generate_motion_preview_allowlists_connector_fields_and_drops_extra_prose",
                pr_py,
                "CUTD_GENERATE_PROMPT_ADAPTER",
                pr_adapter,
            ),
            "insert_connector_allowlist" => (
                "generate_handlers::storyboard_question_tests::generate_motion_insert_allowlists_connector_fields_and_drops_extra_prose",
                pr_py,
                "CUTD_GENERATE_PROMPT_ADAPTER",
                pr_adapter,
            ),
            "preview_stderr_err" | "preview_json_err" => (
                "generate_handlers::storyboard_question_tests::generate_motion_preview_maps_connector_errors_to_fixed_cut_text",
                pr_py,
                "CUTD_GENERATE_PROMPT_ADAPTER",
                pr_adapter,
            ),
            "prompt_preview_json_err" => (
                "generate_handlers::storyboard_question_tests::generate_storyboard_and_prompt_map_delegated_motion_causes_keeping_code",
                pr_py,
                "CUTD_GENERATE_PROMPT_ADAPTER",
                pr_adapter,
            ),
            _ => (
                "generate_handlers::storyboard_question_tests::generate_storyboard_and_prompt_map_delegated_motion_causes_keeping_code",
                sb_py,
                "CUTD_GENERATE_STORYBOARD_ADAPTER",
                sb_adapter,
            ),
        };

        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test_name, "--nocapture"])
            .env(CHILD, mode)
            .env("SHELLX_CUT_HOME", &home)
            .env("SHELLX_MOTION_CLI", &motion_cli)
            .env("SHELLX_MOTION_TEMPLATE_ROOT", &templates)
            .env_remove("SHELLX_MOTION_BIN")
            .env_remove("SHELLX_MOTION_ROOT")
            .env("CUTD_ADAPTER_PYTHON", &py_override)
            .env(adapter_env, &adapter_path)
            .env_remove("RELEASE_RUNNER_NATIVE_RUNTIME_CONTEXT")
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "mode={mode} child failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
