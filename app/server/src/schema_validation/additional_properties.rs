use crate::registry::VerbSpec;
use cut_core::{error_codes, CutError};
use serde_json::Value;

pub(super) fn additional_properties_error(
    spec: &VerbSpec,
    error: &jsonschema::ValidationError<'_>,
    unexpected: &[String],
) -> CutError {
    let base = error.instance_path().to_string();
    let allowed = allowed_properties_at(&spec.args, &base);
    let allowed_hint = if allowed.is_empty() {
        String::new()
    } else {
        format!(
            " (allowed: {})",
            super::bounded_text(&allowed.join(", "), 210)
        )
    };
    let plain = unexpected
        .first()
        .map(String::as_str)
        .filter(|name| is_plain_field_identifier(name));
    if let Some(name) = plain {
        let pointer = format!(
            "{}/{}",
            base.trim_end_matches('/'),
            super::escape_pointer(name)
        );
        let human_path = super::pointer_to_human_path(&pointer);
        return CutError::new(
            error_codes::INVALID_ARGS,
            format!(
                "invalid args for verb '{}' at '{pointer}' ({human_path}): additionalProperties",
                spec.name
            ),
            "schema keyword 'additionalProperties' failed: use only declared properties; remove the property at this path",
        )
        .with_suggested_action(format!(
            "correct '{pointer}' to use only declared properties{allowed_hint}; remove the property at this path; GET /api/verbs shows the exact input schema"
        ));
    }
    let (location, human_location) = if base.is_empty() {
        ("$".to_string(), "an unknown field".to_string())
    } else {
        (
            base.clone(),
            format!("{}, an unknown field", super::pointer_to_human_path(&base)),
        )
    };
    CutError::new(
        error_codes::INVALID_ARGS,
        format!(
            "invalid args for verb '{}' at '{location}' ({human_location}): additionalProperties",
            spec.name
        ),
        "schema keyword 'additionalProperties' failed: use only declared properties; remove an unknown field",
    )
    .with_suggested_action(format!(
        "remove an unknown field and use only declared properties{allowed_hint}; GET /api/verbs shows the exact input schema"
    ))
}

fn is_plain_field_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && name.len() <= 41
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn allowed_properties_at(args_schema: &Value, instance_path: &str) -> Vec<String> {
    let mut current = args_schema;
    if !instance_path.is_empty() {
        for raw in instance_path.trim_start_matches('/').split('/') {
            let part = raw.replace("~1", "/").replace("~0", "~");
            if part.chars().all(|c| c.is_ascii_digit()) {
                if let Some(items) = current.get("items") {
                    current = items;
                    continue;
                }
            }
            let Some(next) = current.get("properties").and_then(|p| p.get(&part)) else {
                return Vec::new();
            };
            current = next;
        }
    }
    current
        .get("properties")
        .and_then(Value::as_object)
        .map(|props| props.keys().cloned().collect())
        .unwrap_or_default()
}
