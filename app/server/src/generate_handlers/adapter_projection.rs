//! Allowlist projection for external Generate prompt and storyboard adapter envelopes.
//!
//! External adapters return `backend`, `plan`, and `storyboard` JSON objects.
//! Cut projects `backend` to validated token fields and `plan` / `storyboard`
//! to Cut's own schema keys (preserving intended generated titles, rationale,
//! screen text, narration, and scene queries while dropping arbitrary extra
//! keys such as `diagnostic` or `extra_diag`). On validation failure, no raw
//! plan or storyboard is returned (`Value::Null`).

use crate::generate;
use serde_json::{json, Map, Value};

fn is_safe_backend_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.starts_with('.')
        && !value.starts_with('/')
        && !value.contains("..")
        && !value.contains("//")
        && !(value.len() >= 2
            && value.as_bytes()[0].is_ascii_alphabetic()
            && value.as_bytes()[1] == b':')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':' | b'/'))
}

fn is_safe_slug(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && !value.starts_with('.')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
}

const KNOWN_STORYBOARD_BRIEF_FIELDS: &[&str] = &[
    "purpose",
    "audience",
    "platform",
    "duration",
    "duration_ms",
    "core_message",
    "core message",
    "asset_strategy",
    "asset strategy",
    "tone",
    "constraints",
    "aspect",
    "fps",
];

pub(super) fn canonical_storyboard_brief_field(value: &str) -> Option<&'static str> {
    let trimmed = value.trim();
    KNOWN_STORYBOARD_BRIEF_FIELDS
        .iter()
        .copied()
        .find(|known| trimmed.eq_ignore_ascii_case(known))
}

pub(super) fn project_storyboard_brief_fields(value: Option<&Value>) -> Vec<String> {
    let mut out = Vec::new();
    for raw in value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if let Some(canonical) = canonical_storyboard_brief_field(raw) {
            if !out.iter().any(|existing| existing == canonical) {
                out.push(canonical.to_string());
            }
        }
    }
    out
}

pub(super) fn is_clean_content_str(value: &str) -> bool {
    !value
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
}

fn copy_clean_content_str(src: &Map<String, Value>, dst: &mut Map<String, Value>, key: &str) {
    if let Some(s) = src
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| is_clean_content_str(s))
    {
        dst.insert(key.to_string(), json!(s));
    }
}

fn clean_string_array(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && is_clean_content_str(s))
        .map(str::to_string)
        .collect()
}

pub(super) fn project_adapter_backend(raw: Option<&Value>) -> Value {
    let Some(src) = raw.and_then(Value::as_object) else {
        return Value::Null;
    };
    let mut dst = Map::new();
    for key in [
        "provider", "name", "id", "version", "model", "adapter", "kind", "lane", "mode",
    ] {
        match src.get(key) {
            Some(Value::Null) if key == "model" => {
                dst.insert(key.to_string(), Value::Null);
            }
            Some(Value::String(s)) if is_safe_backend_token(s) => {
                dst.insert(key.to_string(), json!(s));
            }
            _ => {}
        }
    }
    if dst.is_empty() {
        Value::Null
    } else {
        Value::Object(dst)
    }
}

pub(super) fn project_generate_prompt_plan(
    raw_plan: &Value,
    validation: &Value,
    request: &Value,
) -> Value {
    let Some(src) = raw_plan.as_object() else {
        return Value::Null;
    };
    let mut dst = Map::new();
    dst.insert("template_id".to_string(), validation["template_id"].clone());
    dst.insert("params".to_string(), validation["resolved_params"].clone());
    if let Some(at_ms) = request.get("at_ms").and_then(Value::as_u64) {
        dst.insert("at_ms".to_string(), json!(at_ms));
    } else if let Some(at_ms) = src.get("at_ms") {
        if at_ms.is_u64() || at_ms.is_null() {
            dst.insert("at_ms".to_string(), at_ms.clone());
        }
    }
    copy_clean_content_str(src, &mut dst, "rationale");
    if let Some(confidence) = src
        .get("confidence")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
    {
        dst.insert("confidence".to_string(), json!(confidence));
    }
    Value::Object(dst)
}

fn project_storyboard_scene(scene: &Value, idx: usize) -> Option<Value> {
    let src = scene.as_object()?;
    let mut dst = Map::new();
    let scene_id = src
        .get("scene_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| is_safe_slug(s, 128))
        .map(str::to_string)
        .unwrap_or_else(|| format!("scene-{:03}", idx + 1));
    dst.insert("scene_id".to_string(), json!(scene_id));
    if let Some(index) = src.get("index").and_then(Value::as_u64).filter(|i| *i > 0) {
        dst.insert("index".to_string(), json!(index));
    }
    if let Some(role) = src
        .get("role")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && !s.chars().any(char::is_control)
                && !s.contains('/')
                && !s.contains('\\')
                && !s.contains('<')
                && !s.contains('>')
        })
    {
        dst.insert("role".to_string(), json!(role));
    }
    let source = src
        .get("source")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !source.is_empty() {
        dst.insert("source".to_string(), json!(source));
    }
    if let Some(range) = src.get("range_ms").and_then(Value::as_array) {
        if range.len() == 2 {
            if let (Some(start), Some(end)) = (range[0].as_u64(), range[1].as_u64()) {
                dst.insert("range_ms".to_string(), json!([start, end]));
            }
        }
    }
    if source == "generate_template" {
        if let Some(template_id) = src
            .get("template_id")
            .and_then(Value::as_str)
            .map(str::trim)
        {
            if let Some(template) = generate::registry().get(template_id) {
                dst.insert("template_id".to_string(), json!(template.id));
                if let Some(params_obj) = src.get("params").and_then(Value::as_object) {
                    let mut clean_params = Map::new();
                    for (k, v) in params_obj {
                        if template.params.contains_key(k)
                            && (v.as_str().is_some_and(is_clean_content_str)
                                || v.is_number()
                                || v.is_boolean()
                                || v.is_null())
                        {
                            clean_params.insert(k.clone(), v.clone());
                        }
                    }
                    dst.insert("params".to_string(), Value::Object(clean_params));
                }
            }
        }
    }
    for content_key in [
        "query",
        "screen_text",
        "narration",
        "caption",
        "text",
        "title",
        "audio_cue",
    ] {
        copy_clean_content_str(src, &mut dst, content_key);
    }
    Some(Value::Object(dst))
}

pub(super) fn project_generate_storyboard(raw_storyboard: &Value) -> Value {
    let Some(src) = raw_storyboard.as_object() else {
        return Value::Null;
    };
    let mut dst = Map::new();
    if let Some(schema) = src.get("schema").and_then(Value::as_str) {
        dst.insert("schema".to_string(), json!(schema));
    }
    if let Some(id) = src
        .get("storyboard_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| is_safe_slug(s, 128))
    {
        dst.insert("storyboard_id".to_string(), json!(id));
    }
    for key in ["mode", "status"] {
        if let Some(v) = src.get(key).and_then(Value::as_str).map(str::trim) {
            dst.insert(key.to_string(), json!(v));
        }
    }
    for content_key in ["title", "summary"] {
        copy_clean_content_str(src, &mut dst, content_key);
    }
    if let Some(brief_meta) = src.get("brief_meta").and_then(Value::as_object) {
        let mut clean_meta = Map::new();
        for key in ["stated", "inferred", "missing"] {
            if brief_meta.contains_key(key) {
                clean_meta.insert(
                    key.to_string(),
                    json!(project_storyboard_brief_fields(brief_meta.get(key))),
                );
            }
        }
        dst.insert("brief_meta".to_string(), Value::Object(clean_meta));
    }
    if src.contains_key("missing_assets") {
        dst.insert(
            "missing_assets".to_string(),
            json!(clean_string_array(src.get("missing_assets"))),
        );
    }
    if let Some(val_obj) = src.get("validation").and_then(Value::as_object) {
        let mut clean_val = Map::new();
        if val_obj.contains_key("missing_inputs") {
            clean_val.insert(
                "missing_inputs".to_string(),
                json!(project_storyboard_brief_fields(
                    val_obj.get("missing_inputs")
                )),
            );
        }
        dst.insert("validation".to_string(), Value::Object(clean_val));
    }
    if let Some(scenes) = src.get("scenes").and_then(Value::as_array) {
        let projected: Vec<Value> = scenes
            .iter()
            .enumerate()
            .filter_map(|(idx, scene)| project_storyboard_scene(scene, idx))
            .collect();
        dst.insert("scenes".to_string(), Value::Array(projected));
    }
    Value::Object(dst)
}
