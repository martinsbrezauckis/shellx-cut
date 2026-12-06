//! Allowlist projection for Motion connector payloads in Generate and direct
//! `motion.template_to_cut` / `motion.script_to_cut` replies.
//!
//! Rebuilds `connector` and its mirrored top-level fields from validated
//! structured keys only, dropping unknown fields, enforcing canonical path
//! containment inside the project folder or Motion output root, enforcing
//! strict lowercase 64-hex `sha256` digests, and mapping all warning and
//! unsupported prose to fixed Cut sentences.

use serde_json::{json, Map, Value};
use std::path::{Component, Path, PathBuf};

pub(crate) const MOTION_WARNING_PREVIEW: &str =
    "ShellX Motion reported a warning while preparing the preview.";
pub(crate) const MOTION_WARNING_INSERT: &str =
    "ShellX Motion reported a warning while inserting the Motion item.";
pub(crate) const MOTION_WARNING_UNSUPPORTED: &str =
    "Some ShellX Motion layers could not be lowered to editable Cut items.";

#[derive(Clone, Copy)]
enum PathTargetKind {
    ExistingFile,
    ExistingDir,
    PlannedInExistingParent,
}

#[derive(Clone, Default)]
pub(crate) struct MotionPathRoots {
    containment_roots: Vec<PathBuf>,
    relative_roots: Vec<PathBuf>,
}

impl MotionPathRoots {
    pub(crate) fn new(project_dir: Option<&Path>, output_root: Option<&Path>) -> Self {
        let mut containment_roots = Vec::new();
        for candidate in [project_dir, output_root].into_iter().flatten() {
            push_canonical_dir(&mut containment_roots, candidate);
        }
        let mut relative_roots = Vec::new();
        for candidate in [output_root, project_dir].into_iter().flatten() {
            push_canonical_dir(&mut relative_roots, candidate);
        }
        Self {
            containment_roots,
            relative_roots,
        }
    }

    fn with_extra_relative_dir(&self, dir: &Path) -> Self {
        let mut relative_roots = self.relative_roots.clone();
        push_canonical_dir(&mut relative_roots, dir);
        Self {
            containment_roots: self.containment_roots.clone(),
            relative_roots,
        }
    }
}

fn push_canonical_dir(roots: &mut Vec<PathBuf>, dir: &Path) {
    if let Ok(canon) = std::fs::canonicalize(dir) {
        if canon.is_dir() && !roots.contains(&canon) {
            roots.push(canon);
        }
    }
}

fn is_safe_motion_token(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && !value.starts_with('.')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
}

fn is_safe_motion_schema(value: &str) -> bool {
    (value.starts_with("shellx-motion/") || value.starts_with("shellx-cut/"))
        && value.len() <= 128
        && !value.contains("..")
        && !value.contains("//")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b'@'))
}

fn is_safe_mime(value: &str) -> bool {
    if value.len() > 96 {
        return false;
    }
    let Some((top, sub)) = value.split_once('/') else {
        return false;
    };
    matches!(top, "image" | "video" | "audio" | "application")
        && !sub.is_empty()
        && sub
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-'))
}

fn is_safe_sha256(value: &str) -> bool {
    let hex = value.strip_prefix("sha256:").unwrap_or(value);
    hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_safe_rfc3339(value: &str) -> bool {
    value.len() <= 64 && chrono::DateTime::parse_from_rfc3339(value).is_ok()
}

fn has_valid_path_chars(s: &str) -> bool {
    !s.trim().is_empty()
        && s == s.trim()
        && s.len() <= 4096
        && !s.chars().any(char::is_control)
        && !s.contains('<')
        && !s.contains('>')
}

fn validated_path_str(
    value: &Value,
    roots: &MotionPathRoots,
    kind: PathTargetKind,
) -> Option<String> {
    let s = value.as_str()?;
    if !has_valid_path_chars(s) || roots.containment_roots.is_empty() {
        return None;
    }
    let path = Path::new(s);
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return None;
    }
    match kind {
        PathTargetKind::ExistingFile => {
            let canon = std::fs::canonicalize(path).ok()?;
            if !canon.is_file()
                || !roots
                    .containment_roots
                    .iter()
                    .any(|root| canon.starts_with(root))
            {
                return None;
            }
            Some(s.to_string())
        }
        PathTargetKind::ExistingDir => {
            let canon = std::fs::canonicalize(path).ok()?;
            if !canon.is_dir()
                || !roots
                    .containment_roots
                    .iter()
                    .any(|root| canon.starts_with(root))
            {
                return None;
            }
            Some(s.to_string())
        }
        PathTargetKind::PlannedInExistingParent => {
            if !matches!(path.components().next_back(), Some(Component::Normal(_))) {
                return None;
            }
            let parent = path.parent()?;
            let canon_parent = std::fs::canonicalize(parent).ok()?;
            if !canon_parent.is_dir()
                || !roots
                    .containment_roots
                    .iter()
                    .any(|root| canon_parent.starts_with(root))
            {
                return None;
            }
            if let Ok(meta) = std::fs::symlink_metadata(path) {
                if meta.file_type().is_symlink() {
                    let canon = std::fs::canonicalize(path).ok()?;
                    if !roots
                        .containment_roots
                        .iter()
                        .any(|root| canon.starts_with(root))
                    {
                        return None;
                    }
                } else if meta.is_dir() {
                    return None;
                }
            }
            Some(s.to_string())
        }
    }
}

fn validated_relative_path_str(value: &Value, roots: &MotionPathRoots) -> Option<String> {
    let s = value.as_str()?;
    if !has_valid_path_chars(s)
        || s.starts_with('/')
        || s.starts_with('\\')
        || s.contains('\\')
        || s.contains(':')
        || roots.relative_roots.is_empty()
    {
        return None;
    }
    let rel = Path::new(s);
    if rel.is_absolute()
        || rel
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return None;
    }
    for root in &roots.relative_roots {
        let candidate = root.join(rel);
        let Some(parent) = candidate.parent() else {
            continue;
        };
        let Ok(canon_parent) = std::fs::canonicalize(parent) else {
            continue;
        };
        if !canon_parent.is_dir() || !canon_parent.starts_with(root) {
            continue;
        }
        let Ok(canon_file) = std::fs::canonicalize(&candidate) else {
            continue;
        };
        if canon_file.is_file() && canon_file.starts_with(root) {
            return Some(s.to_string());
        }
    }
    None
}

fn copy_token(src: &Map<String, Value>, dst: &mut Map<String, Value>, key: &str, max_len: usize) {
    if let Some(s) = src
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| is_safe_motion_token(s, max_len))
    {
        dst.insert(key.to_string(), json!(s));
    }
}

fn copy_path(
    src: &Map<String, Value>,
    dst: &mut Map<String, Value>,
    key: &str,
    roots: &MotionPathRoots,
    kind: PathTargetKind,
) {
    if let Some(path) = src
        .get(key)
        .and_then(|v| validated_path_str(v, roots, kind))
    {
        dst.insert(key.to_string(), Value::String(path));
    }
}

fn copy_u64(src: &Map<String, Value>, dst: &mut Map<String, Value>, key: &str) {
    if let Some(n) = src.get(key).and_then(Value::as_u64) {
        dst.insert(key.to_string(), json!(n));
    }
}

fn copy_bool(src: &Map<String, Value>, dst: &mut Map<String, Value>, key: &str) {
    if let Some(b) = src.get(key).and_then(Value::as_bool) {
        dst.insert(key.to_string(), json!(b));
    }
}

fn copy_schema(src: &Map<String, Value>, dst: &mut Map<String, Value>) {
    if let Some(s) = src
        .get("schema")
        .and_then(Value::as_str)
        .filter(|s| is_safe_motion_schema(s))
    {
        dst.insert("schema".to_string(), json!(s));
    }
}

fn copy_sha256(src: &Map<String, Value>, dst: &mut Map<String, Value>, key: &str) {
    if let Some(s) = src
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| is_safe_sha256(s))
    {
        dst.insert(key.to_string(), json!(s));
    }
}

fn copy_mime(src: &Map<String, Value>, dst: &mut Map<String, Value>, key: &str) {
    if let Some(s) = src
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| is_safe_mime(s))
    {
        dst.insert(key.to_string(), json!(s));
    }
}

fn map_warning_value_list(value: &Value, default_warning: &str) -> Vec<String> {
    let mut out = Vec::new();
    let push_fixed = |out: &mut Vec<String>, fixed: &str| {
        if !out.iter().any(|existing| existing == fixed) {
            out.push(fixed.to_string());
        }
    };
    match value {
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::String(raw) => {
                        let trimmed = raw.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let fixed = if trimmed
                            .to_ascii_lowercase()
                            .contains("cannot lower shader layers")
                        {
                            MOTION_WARNING_UNSUPPORTED
                        } else {
                            default_warning
                        };
                        push_fixed(&mut out, fixed);
                    }
                    Value::Null => {}
                    _ => push_fixed(&mut out, default_warning),
                }
            }
        }
        Value::Null => {}
        Value::String(raw) if raw.trim().is_empty() => {}
        _ => push_fixed(&mut out, default_warning),
    }
    out
}

fn merge_unique_warnings(target: &mut Vec<String>, extra: &[String]) {
    for item in extra {
        if !target.iter().any(|existing| existing == item) {
            target.push(item.clone());
        }
    }
}

fn allowlist_preview_or_render(
    src: &Map<String, Value>,
    is_preview: bool,
    roots: &MotionPathRoots,
) -> Value {
    let mut dst = Map::new();
    copy_schema(src, &mut dst);
    for key in ["outputPath", "path", "receiptPath"] {
        copy_path(src, &mut dst, key, roots, PathTargetKind::ExistingFile);
    }
    copy_path(
        src,
        &mut dst,
        "plannedPath",
        roots,
        PathTargetKind::PlannedInExistingParent,
    );
    for key in ["preset", "artifactHandleId"] {
        copy_token(src, &mut dst, key, 128);
    }
    for key in ["mime", "mediaType"] {
        copy_mime(src, &mut dst, key);
    }
    copy_sha256(src, &mut dst, "sha256");
    for key in ["width", "height", "byteLength", "durationMs"] {
        copy_u64(src, &mut dst, key);
    }
    if is_preview {
        copy_u64(src, &mut dst, "frameMs");
    }
    if let Some(fps) = src
        .get("fps")
        .and_then(Value::as_f64)
        .filter(|fps| fps.is_finite() && *fps > 0.0)
    {
        dst.insert("fps".to_string(), json!(fps));
    }
    copy_bool(src, &mut dst, "dryRun");
    Value::Object(dst)
}

fn allowlist_receipt_output(src: &Map<String, Value>, roots: &MotionPathRoots) -> Value {
    let mut dst = Map::new();
    for key in [
        "mode",
        "targetId",
        "preset",
        "adapterId",
        "motionId",
        "packageId",
    ] {
        copy_token(src, &mut dst, key, 128);
    }
    for key in [
        "operationCount",
        "unsupportedCount",
        "width",
        "height",
        "durationMs",
    ] {
        copy_u64(src, &mut dst, key);
    }
    if let Some(fps) = src
        .get("fps")
        .and_then(Value::as_f64)
        .filter(|fps| fps.is_finite() && *fps > 0.0)
    {
        dst.insert("fps".to_string(), json!(fps));
    }
    copy_path(src, &mut dst, "path", roots, PathTargetKind::ExistingFile);
    copy_sha256(src, &mut dst, "sha256");
    Value::Object(dst)
}

fn allowlist_receipt(
    src: &Map<String, Value>,
    default_warning: &str,
    combined: &mut Vec<String>,
    roots: &MotionPathRoots,
) -> Value {
    let mut dst = Map::new();
    copy_schema(src, &mut dst);
    for key in ["id", "operation", "packageId", "motionId", "lane"] {
        copy_token(src, &mut dst, key, 128);
    }
    if let Some(status) = src
        .get("status")
        .and_then(Value::as_str)
        .filter(|s| matches!(*s, "passed" | "warning" | "failed"))
    {
        dst.insert("status".to_string(), json!(status));
    }
    if let Some(created) = src
        .get("createdAt")
        .and_then(Value::as_str)
        .filter(|s| is_safe_rfc3339(s))
    {
        dst.insert("createdAt".to_string(), json!(created));
    }
    if let Some(hashes) = src.get("inputHashes").and_then(Value::as_object) {
        let mut clean_hashes = Map::new();
        for (k, v) in hashes {
            if is_safe_motion_token(k, 64) {
                if let Some(s) = v.as_str().filter(|s| is_safe_sha256(s)) {
                    clean_hashes.insert(k.clone(), json!(s));
                }
            }
        }
        dst.insert("inputHashes".to_string(), Value::Object(clean_hashes));
    }
    if let Some(output) = src.get("output").and_then(Value::as_object) {
        dst.insert(
            "output".to_string(),
            allowlist_receipt_output(output, roots),
        );
    }
    if let Some(warnings_val) = src.get("warnings") {
        let mapped = map_warning_value_list(warnings_val, default_warning);
        merge_unique_warnings(combined, &mapped);
        dst.insert("warnings".to_string(), json!(mapped));
    }
    Value::Object(dst)
}

fn allowlist_unsupported(items: &[Value]) -> Value {
    let out: Vec<Value> = items
        .iter()
        .map(|entry| match entry.as_object() {
            Some(src) => {
                let mut dst = Map::new();
                for key in ["id", "layerId", "kind", "feature", "type", "code"] {
                    copy_token(src, &mut dst, key, 128);
                }
                if let Some(reason) = src.get("reason") {
                    let mapped = match reason.as_str() {
                        Some(s) if s.trim().is_empty() => json!(""),
                        _ => json!(MOTION_WARNING_UNSUPPORTED),
                    };
                    dst.insert("reason".to_string(), mapped);
                }
                Value::Object(dst)
            }
            None => json!({ "reason": MOTION_WARNING_UNSUPPORTED }),
        })
        .collect();
    Value::Array(out)
}

fn allowlist_artifacts(items: &[Value], roots: &MotionPathRoots) -> Value {
    let out: Vec<Value> = items
        .iter()
        .filter_map(|item| {
            let src = item.as_object()?;
            let mut dst = Map::new();
            copy_schema(src, &mut dst);
            for key in ["id", "role", "kind", "type", "preset"] {
                copy_token(src, &mut dst, key, 128);
            }
            for key in ["mediaType", "mime"] {
                copy_mime(src, &mut dst, key);
            }
            if let Some(mk) = src
                .get("mediaKind")
                .and_then(Value::as_str)
                .filter(|s| is_safe_mime(s) || is_safe_motion_token(s, 96))
            {
                dst.insert("mediaKind".to_string(), json!(mk));
            }
            for key in ["path", "outputPath", "receiptPath"] {
                copy_path(src, &mut dst, key, roots, PathTargetKind::ExistingFile);
            }
            copy_path(
                src,
                &mut dst,
                "plannedPath",
                roots,
                PathTargetKind::PlannedInExistingParent,
            );
            if let Some(rel) = src
                .get("rootRelativePath")
                .and_then(|v| validated_relative_path_str(v, roots))
            {
                dst.insert("rootRelativePath".to_string(), Value::String(rel));
            }
            copy_sha256(src, &mut dst, "sha256");
            for key in ["byteLength", "width", "height", "durationMs"] {
                copy_u64(src, &mut dst, key);
            }
            (!dst.is_empty()).then_some(Value::Object(dst))
        })
        .collect();
    Value::Array(out)
}

fn allowlist_connector(
    src: &Map<String, Value>,
    default_warning: &str,
    combined: &mut Vec<String>,
    roots: &MotionPathRoots,
) -> (Map<String, Value>, MotionPathRoots) {
    let mut dst = Map::new();
    copy_bool(src, &mut dst, "ok");
    copy_schema(src, &mut dst);
    for key in [
        "jobId",
        "packageId",
        "motionId",
        "mode",
        "targetId",
        "receiptId",
    ] {
        copy_token(src, &mut dst, key, 128);
    }
    for key in ["cutPlanPath", "receiptPath"] {
        copy_path(src, &mut dst, key, roots, PathTargetKind::ExistingFile);
    }
    copy_path(
        src,
        &mut dst,
        "packageDir",
        roots,
        PathTargetKind::ExistingDir,
    );
    let effective_roots = dst
        .get("packageDir")
        .and_then(Value::as_str)
        .map(|dir| roots.with_extra_relative_dir(Path::new(dir)))
        .unwrap_or_else(|| roots.clone());
    for key in ["operationCount", "unsupportedCount"] {
        copy_u64(src, &mut dst, key);
    }
    if let Some(preview) = src.get("preview").and_then(Value::as_object) {
        dst.insert(
            "preview".to_string(),
            allowlist_preview_or_render(preview, true, &effective_roots),
        );
    }
    if let Some(render) = src.get("render").and_then(Value::as_object) {
        dst.insert(
            "render".to_string(),
            allowlist_preview_or_render(render, false, &effective_roots),
        );
    }
    if let Some(warnings_val) = src.get("warnings") {
        let mapped = map_warning_value_list(warnings_val, default_warning);
        merge_unique_warnings(combined, &mapped);
        dst.insert("warnings".to_string(), json!(mapped));
    }
    if let Some(receipt) = src.get("receipt").and_then(Value::as_object) {
        dst.insert(
            "receipt".to_string(),
            allowlist_receipt(receipt, default_warning, combined, &effective_roots),
        );
    }
    if let Some(unsupported) = src.get("unsupported").and_then(Value::as_array) {
        dst.insert(
            "unsupported".to_string(),
            allowlist_unsupported(unsupported),
        );
    }
    if let Some(artifacts) = src.get("artifacts").and_then(Value::as_array) {
        dst.insert(
            "artifacts".to_string(),
            allowlist_artifacts(artifacts, &effective_roots),
        );
    }
    (dst, effective_roots)
}

pub(crate) fn sanitize_motion_generate_result_with_roots(
    motion_result: &mut Value,
    default_warning: &str,
    roots: &MotionPathRoots,
) -> Vec<String> {
    let mut combined = Vec::new();
    let mut effective_roots = roots.clone();
    if let Some(obj) = motion_result.as_object_mut() {
        if let Some(warnings_val) = obj.get("warnings") {
            let mapped = map_warning_value_list(warnings_val, default_warning);
            merge_unique_warnings(&mut combined, &mapped);
        }
        if let Some(connector_val) = obj.get_mut("connector") {
            match connector_val.as_object() {
                Some(connector_obj) => {
                    let (sanitized, next_roots) = allowlist_connector(
                        connector_obj,
                        default_warning,
                        &mut combined,
                        &effective_roots,
                    );
                    effective_roots = next_roots;
                    *connector_val = Value::Object(sanitized);
                }
                None if !connector_val.is_null() => {
                    *connector_val = json!({});
                }
                None => {}
            }
        }
        if let Some(preview_val) = obj.get_mut("preview") {
            if !preview_val.is_null() {
                *preview_val = preview_val
                    .as_object()
                    .map(|m| allowlist_preview_or_render(m, true, &effective_roots))
                    .unwrap_or(Value::Null);
            }
        }
        if let Some(render_val) = obj.get_mut("render") {
            if !render_val.is_null() {
                *render_val = render_val
                    .as_object()
                    .map(|m| allowlist_preview_or_render(m, false, &effective_roots))
                    .unwrap_or(Value::Null);
            }
        }
        if let Some(artifacts_val) = obj.get_mut("artifacts") {
            *artifacts_val = artifacts_val
                .as_array()
                .map(|items| allowlist_artifacts(items, &effective_roots))
                .unwrap_or_else(|| json!([]));
        }
        if let Some(receipt_path_val) = obj.get_mut("receiptPath") {
            if !receipt_path_val.is_null() {
                *receipt_path_val = validated_path_str(
                    receipt_path_val,
                    &effective_roots,
                    PathTargetKind::ExistingFile,
                )
                .map(Value::String)
                .unwrap_or(Value::Null);
            }
        }
        if let Some(job_id_val) = obj.get_mut("motion_job_id") {
            if !job_id_val.is_null() {
                *job_id_val = job_id_val
                    .as_str()
                    .filter(|s| is_safe_motion_token(s, 128))
                    .map(|s| json!(s))
                    .unwrap_or(Value::Null);
            }
        }
        obj.insert("warnings".to_string(), json!(combined));
    }
    combined
}

#[cfg(test)]
pub(super) fn sanitize_motion_generate_result(
    motion_result: &mut Value,
    default_warning: &str,
) -> Vec<String> {
    sanitize_motion_generate_result_with_roots(
        motion_result,
        default_warning,
        &MotionPathRoots::default(),
    )
}

pub(crate) fn sanitize_direct_motion_reply(
    reply: &mut Value,
    caller_scope: &Path,
    out_dir: &Path,
    is_preview: bool,
) {
    let roots = MotionPathRoots::new(Some(caller_scope), Some(out_dir));
    let warning = if is_preview {
        MOTION_WARNING_PREVIEW
    } else {
        MOTION_WARNING_INSERT
    };
    sanitize_motion_generate_result_with_roots(reply, warning, &roots);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connector_projection_drops_uncontained_paths_prose_and_bad_sha256() {
        let dir_marker = "STDERR_MARKER /private/motion/secret";
        let rel_marker = "OS error secret";
        let sha_marker = "sha256:STDERR_MARKER";
        let mut payload = json!({
            "motion_job_id": "cut:job-1",
            "receiptPath": dir_marker,
            "preview": {
                "outputPath": dir_marker,
                "path": dir_marker,
                "plannedPath": dir_marker,
                "receiptPath": dir_marker,
                "sha256": sha_marker,
                "width": 1280,
                "height": 720,
            },
            "render": {
                "outputPath": dir_marker,
                "path": dir_marker,
                "plannedPath": dir_marker,
                "receiptPath": dir_marker,
                "sha256": sha_marker,
                "preset": "mp4-h264",
            },
            "artifacts": [{
                "id": "art-1",
                "role": "preview",
                "path": dir_marker,
                "outputPath": dir_marker,
                "plannedPath": dir_marker,
                "receiptPath": dir_marker,
                "rootRelativePath": rel_marker,
                "sha256": sha_marker,
            }],
            "connector": {
                "ok": true,
                "jobId": "cut:job-1",
                "cutPlanPath": dir_marker,
                "packageDir": dir_marker,
                "receiptPath": dir_marker,
                "preview": {
                    "outputPath": dir_marker,
                    "path": dir_marker,
                    "plannedPath": dir_marker,
                    "receiptPath": dir_marker,
                    "sha256": sha_marker,
                },
                "render": {
                    "outputPath": dir_marker,
                    "path": dir_marker,
                    "plannedPath": dir_marker,
                    "receiptPath": dir_marker,
                    "sha256": sha_marker,
                },
                "receipt": {
                    "schema": "shellx-motion/receipt@1",
                    "id": "rcpt-1",
                    "status": "passed",
                    "inputHashes": {
                        "bad": sha_marker,
                        "upper": "A".repeat(64),
                        "short": "0123456789abcdef",
                    },
                    "output": {
                        "path": dir_marker,
                        "sha256": sha_marker,
                    },
                },
                "artifacts": [{
                    "id": "art-1",
                    "role": "render",
                    "path": dir_marker,
                    "outputPath": dir_marker,
                    "plannedPath": dir_marker,
                    "receiptPath": dir_marker,
                    "rootRelativePath": rel_marker,
                    "sha256": sha_marker,
                }],
            },
        });

        let _ = sanitize_motion_generate_result(&mut payload, MOTION_WARNING_PREVIEW);
        let serialized = serde_json::to_string(&payload).unwrap();
        for forbidden in [
            "STDERR_MARKER",
            "/private/motion/secret",
            "OS error secret",
            "sha256:STDERR_MARKER",
            &"A".repeat(64),
            "0123456789abcdef",
        ] {
            assert!(
                !serialized.contains(forbidden),
                "connector projection leaked '{forbidden}': {serialized}"
            );
        }
    }

    #[test]
    fn connector_projection_enforces_containment_existence_and_hex_rules() {
        let root_dir = tempfile::tempdir().unwrap();
        let outside_dir = tempfile::tempdir().unwrap();
        let out_dir = root_dir.path().join("motion-out");
        let planned_dir = out_dir.join("planned");
        let art_dir = out_dir.join("artifacts");
        let pkg_dir = out_dir.join("package");
        std::fs::create_dir_all(&planned_dir).unwrap();
        std::fs::create_dir_all(&art_dir).unwrap();
        std::fs::create_dir_all(&pkg_dir).unwrap();

        let real_preview = out_dir.join("preview.png");
        let real_art = art_dir.join("frame.png");
        let real_receipt = out_dir.join("receipt.json");
        let outside_file = outside_dir.path().join("secret.png");
        std::fs::write(&real_preview, b"png").unwrap();
        std::fs::write(&real_art, b"png").unwrap();
        std::fs::write(&real_receipt, b"{}").unwrap();
        std::fs::write(&outside_file, b"secret").unwrap();

        #[cfg(unix)]
        {
            let link_path = out_dir.join("escape.png");
            std::os::unix::fs::symlink(&outside_file, &link_path).unwrap();
        }

        let valid_hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let valid_prefixed = format!("sha256:{valid_hex}");
        let mut payload = json!({
            "receiptPath": real_receipt,
            "preview": {
                "outputPath": real_preview,
                "path": outside_file,
                "plannedPath": planned_dir.join("next.png"),
                "receiptPath": out_dir.join("missing.json"),
                "sha256": valid_prefixed,
            },
            "render": {
                "outputPath": out_dir.join("escape.png"),
                "plannedPath": out_dir.join("missing-parent").join("next.mp4"),
                "sha256": format!("sha256:{}", "A".repeat(64)),
            },
            "artifacts": [
                {
                    "id": "good",
                    "path": real_art,
                    "rootRelativePath": "artifacts/frame.png",
                    "sha256": valid_hex,
                },
                {
                    "id": "bad",
                    "plannedPath": outside_dir.path().join("planned.png"),
                    "rootRelativePath": "../secret.png",
                    "sha256": "sha256:not64hex",
                },
                {
                    "id": "prose-rel",
                    "rootRelativePath": "OS error secret",
                }
            ],
            "connector": {
                "ok": true,
                "packageDir": pkg_dir,
                "cutPlanPath": out_dir.join("missing-plan.json"),
                "receiptPath": real_receipt,
                "preview": {
                    "outputPath": real_preview,
                    "plannedPath": planned_dir.join("next.png"),
                },
                "artifacts": [
                    {
                        "id": "good",
                        "rootRelativePath": "artifacts/frame.png",
                        "sha256": valid_prefixed,
                    },
                    {
                        "id": "bad-rel",
                        "rootRelativePath": "OS error secret",
                    }
                ]
            }
        });

        let roots = MotionPathRoots::new(None, Some(&out_dir));
        let _ = sanitize_motion_generate_result_with_roots(
            &mut payload,
            MOTION_WARNING_PREVIEW,
            &roots,
        );

        assert_eq!(payload["receiptPath"], json!(real_receipt));
        assert_eq!(payload["preview"]["outputPath"], json!(real_preview));
        assert!(payload["preview"].get("path").is_none());
        assert_eq!(
            payload["preview"]["plannedPath"],
            json!(planned_dir.join("next.png"))
        );
        assert!(payload["preview"].get("receiptPath").is_none());
        assert_eq!(payload["preview"]["sha256"], json!(valid_prefixed));
        assert!(payload["render"].get("outputPath").is_none());
        assert!(payload["render"].get("plannedPath").is_none());
        assert!(payload["render"].get("sha256").is_none());
        assert_eq!(payload["connector"]["packageDir"], json!(pkg_dir));
        assert!(payload["connector"].get("cutPlanPath").is_none());
        assert_eq!(
            payload["connector"]["artifacts"][0]["rootRelativePath"],
            json!("artifacts/frame.png")
        );
        assert_eq!(
            payload["connector"]["artifacts"][0]["sha256"],
            json!(valid_prefixed)
        );
        assert!(payload["connector"]["artifacts"][1]
            .get("rootRelativePath")
            .is_none());
        assert_eq!(
            payload["artifacts"][0]["rootRelativePath"],
            json!("artifacts/frame.png")
        );
        assert!(payload["artifacts"][1].get("plannedPath").is_none());
        assert!(payload["artifacts"][1].get("rootRelativePath").is_none());
        assert!(payload["artifacts"][1].get("sha256").is_none());
        assert!(payload["artifacts"][2].get("rootRelativePath").is_none());
    }
}
