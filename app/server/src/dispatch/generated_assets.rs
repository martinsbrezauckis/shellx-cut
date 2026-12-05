//! Durable generated-media identity, registered references, and history reads.
//!
//! `assets.generate` owns provider execution. This module owns the smaller,
//! provider-independent contract around it: content-addressed variant ids,
//! project-registered reference validation/copying, and a path-light history
//! projection over immutable generated sources plus their provenance sidecars.

use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::Read;

const MAX_REFERENCES: usize = 4;
const MAX_VARIATION_LEN: usize = 128;
const MAX_PROVENANCE_BYTES: u64 = 256 * 1024;
const MAX_PROMPT_LEN: usize = 32 * 1024;
const MAX_MODEL_LEN: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GenerationReference {
    pub asset_id: String,
    pub content_hash: String,
    pub kind: String,
    source_path: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GenerationProvenanceIssue {
    Missing,
    Unsafe,
    Invalid,
}

impl GenerationProvenanceIssue {
    fn integrity(self) -> &'static str {
        match self {
            Self::Missing => "missing_provenance",
            Self::Unsafe => "unsafe_source",
            Self::Invalid => "invalid_provenance",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Unsafe => "a symbolic link or non-regular file",
            Self::Invalid => "invalid, oversized, or internally inconsistent",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GenerationProvenance {
    pub schema: String,
    pub generation_id: String,
    pub family_id: String,
    pub provider: String,
    pub kind: String,
    pub model: Option<String>,
    pub prompt: String,
    pub variation: Option<String>,
    pub references: Vec<GenerationReference>,
    pub created_at_ms: Option<u64>,
    pub cost_note: String,
    pub content_hash: String,
}

fn hash_fields<'a>(values: impl IntoIterator<Item = &'a str>) -> String {
    let mut hash = Sha256::new();
    for value in values {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value.as_bytes());
    }
    format!("{:x}", hash.finalize())[..24].to_string()
}

/// Preserve the original no-reference generation id, while making references
/// part of a stable family identity when present.
pub(crate) fn generation_family_id(
    provider: &str,
    kind: &str,
    model: Option<&str>,
    prompt: &str,
    references: &[GenerationReference],
) -> String {
    if references.is_empty() {
        return hash_fields([provider, kind, model.unwrap_or(""), prompt]);
    }
    let mut fields = vec![provider, kind, model.unwrap_or(""), prompt];
    for reference in references {
        fields.push(reference.content_hash.as_str());
        fields.push(reference.kind.as_str());
    }
    hash_fields(fields)
}

pub(crate) fn normalize_variation(value: Option<&str>) -> Result<Option<String>, CutError> {
    let Some(raw) = value else { return Ok(None) };
    let value = raw.trim();
    if value.is_empty() || value.len() > MAX_VARIATION_LEN || value.chars().any(char::is_control) {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "variation must be a non-empty value of at most 128 bytes",
            "the variation is empty, too long, or contains a control character",
        )
        .with_suggested_action("Pass a short take label such as take-2 in variation."));
    }
    Ok(Some(value.to_string()))
}

/// The base take remains byte-for-byte compatible with the original id. An
/// explicit variation creates a distinct immutable child within that family.
pub(crate) fn generation_id(family_id: &str, variation: Option<&str>) -> String {
    match variation {
        Some(value) => hash_fields(["shellx-cut/generated-variation/1", family_id, value]),
        None => family_id.to_string(),
    }
}

fn valid_content_hash(value: &str) -> bool {
    value
        .strip_prefix("sha256:")
        .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn optional_bounded_string(document: &Value, key: &str, max_len: usize) -> Option<Option<String>> {
    match document.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(value)) if value.chars().count() <= max_len => Some(Some(value.clone())),
        _ => None,
    }
}

/// Read and fully validate a generated-media sidecar without following links or
/// accepting unbounded data. Identity is recomputed from the recorded request,
/// so a sidecar cannot describe a different request while retaining the file id.
pub(crate) fn read_generation_provenance(
    path: &Path,
) -> Result<GenerationProvenance, GenerationProvenanceIssue> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(GenerationProvenanceIssue::Missing)
        }
        Err(_) => return Err(GenerationProvenanceIssue::Invalid),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(GenerationProvenanceIssue::Unsafe);
    }
    if metadata.len() > MAX_PROVENANCE_BYTES {
        return Err(GenerationProvenanceIssue::Invalid);
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    std::fs::File::open(path)
        .map_err(|_| GenerationProvenanceIssue::Invalid)?
        .take(MAX_PROVENANCE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| GenerationProvenanceIssue::Invalid)?;
    if bytes.len() as u64 > MAX_PROVENANCE_BYTES {
        return Err(GenerationProvenanceIssue::Invalid);
    }
    let document: Value =
        serde_json::from_slice(&bytes).map_err(|_| GenerationProvenanceIssue::Invalid)?;
    let object = document
        .as_object()
        .ok_or(GenerationProvenanceIssue::Invalid)?;
    let required_string = |key: &str, max_len: usize| {
        object
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty() && value.chars().count() <= max_len)
            .map(str::to_string)
            .ok_or(GenerationProvenanceIssue::Invalid)
    };
    let schema = required_string("schema", 64)?;
    if !matches!(
        schema.as_str(),
        "shellx-cut/generated-asset/1" | "shellx-cut/generated-asset/2"
    ) {
        return Err(GenerationProvenanceIssue::Invalid);
    }
    let recorded_generation_id = required_string("generation_id", 64)?;
    let provider = required_string("provider", 16)?;
    let kind = required_string("kind", 16)?;
    if !matches!(provider.as_str(), "codex" | "grok" | "antigravity")
        || !matches!(kind.as_str(), "image" | "video")
        || (provider == "antigravity" && kind != "image")
    {
        return Err(GenerationProvenanceIssue::Invalid);
    }
    let prompt = required_string("prompt", MAX_PROMPT_LEN)?;
    if prompt.trim() != prompt {
        return Err(GenerationProvenanceIssue::Invalid);
    }
    let model = optional_bounded_string(&document, "model", MAX_MODEL_LEN)
        .ok_or(GenerationProvenanceIssue::Invalid)?;
    let content_hash = required_string("content_hash", 80)?;
    if !valid_content_hash(&content_hash) {
        return Err(GenerationProvenanceIssue::Invalid);
    }

    let (family_id, variation, references, created_at_ms) = if schema.ends_with("/2") {
        let recorded_family_id = required_string("family_id", 64)?;
        let variation = optional_bounded_string(&document, "variation", MAX_VARIATION_LEN)
            .ok_or(GenerationProvenanceIssue::Invalid)?;
        let variation = match variation {
            Some(raw) => {
                let normalized = normalize_variation(Some(&raw))
                    .map_err(|_| GenerationProvenanceIssue::Invalid)?;
                if normalized.as_deref() != Some(raw.as_str()) {
                    return Err(GenerationProvenanceIssue::Invalid);
                }
                normalized
            }
            None => None,
        };
        let entries = object
            .get("references")
            .and_then(Value::as_array)
            .filter(|entries| entries.len() <= MAX_REFERENCES)
            .ok_or(GenerationProvenanceIssue::Invalid)?;
        let mut seen = BTreeSet::new();
        let mut references = Vec::with_capacity(entries.len());
        for entry in entries {
            let asset_id = entry
                .get("asset_id")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty() && value.len() <= 256)
                .ok_or(GenerationProvenanceIssue::Invalid)?;
            let reference_hash = entry
                .get("content_hash")
                .and_then(Value::as_str)
                .filter(|value| valid_content_hash(value))
                .ok_or(GenerationProvenanceIssue::Invalid)?;
            let reference_kind = entry
                .get("kind")
                .and_then(Value::as_str)
                .filter(|value| matches!(*value, "image" | "video"))
                .ok_or(GenerationProvenanceIssue::Invalid)?;
            if !seen.insert(asset_id) {
                return Err(GenerationProvenanceIssue::Invalid);
            }
            references.push(GenerationReference {
                asset_id: asset_id.to_string(),
                content_hash: reference_hash.to_string(),
                kind: reference_kind.to_string(),
                source_path: String::new(),
            });
        }
        let computed_family_id =
            generation_family_id(&provider, &kind, model.as_deref(), &prompt, &references);
        if recorded_family_id != computed_family_id {
            return Err(GenerationProvenanceIssue::Invalid);
        }
        let created_at_ms = match object.get("created_at_ms") {
            None | Some(Value::Null) => None,
            Some(value) => Some(value.as_u64().ok_or(GenerationProvenanceIssue::Invalid)?),
        };
        (computed_family_id, variation, references, created_at_ms)
    } else {
        (
            generation_family_id(&provider, &kind, model.as_deref(), &prompt, &[]),
            None,
            Vec::new(),
            None,
        )
    };
    if recorded_generation_id != generation_id(&family_id, variation.as_deref()) {
        return Err(GenerationProvenanceIssue::Invalid);
    }
    let cost_note = object
        .get("cost_note")
        .and_then(Value::as_str)
        .filter(|value| value.len() <= 512)
        .unwrap_or("provider price was not recorded; check the provider account")
        .to_string();
    Ok(GenerationProvenance {
        schema,
        generation_id: recorded_generation_id,
        family_id,
        provider,
        kind,
        model,
        prompt,
        variation,
        references,
        created_at_ms,
        cost_note,
        content_hash,
    })
}

pub(crate) fn resolve_generation_references(
    project: &cut_core::Project,
    ids: &[String],
) -> Result<Vec<GenerationReference>, CutError> {
    if ids.len() > MAX_REFERENCES {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("generation accepts at most {MAX_REFERENCES} reference assets"),
            "the reference list is longer than the allowed maximum",
        ).with_suggested_action(format!("Remove references until the list has at most {MAX_REFERENCES} assets, then call assets.generate again.")));
    }
    let mut seen = BTreeSet::new();
    let mut resolved = Vec::with_capacity(ids.len());
    for id in ids {
        if !seen.insert(id.as_str()) {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                format!("reference asset '{id}' was supplied more than once"),
                format!("'{id}' appears twice in the reference list"),
            )
            .with_suggested_action(
                "Remove the duplicate asset id from references and submit assets.generate again.",
            ));
        }
        let asset = project.assets.get(id).ok_or_else(|| {
            CutError::new(
                error_codes::NOT_FOUND,
                format!("reference asset '{id}' is not registered in the open project"),
                format!("'{id}' is absent from the open project's assets"),
            ).with_suggested_action("Choose an existing image or video asset id from project.state and submit assets.generate again.")
        })?;
        let kind = asset
            .probe
            .as_ref()
            .and_then(|probe| probe.get("kind"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if !matches!(kind, "image" | "video") {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                format!("reference asset '{id}' is not a probed image or video"),
                "the reference asset is not a checked image or video",
            ).with_suggested_action("Wait for its media.import job in jobs.status, or choose a checked image or video asset from project.state before assets.generate."));
        }
        resolved.push(GenerationReference {
            asset_id: id.clone(),
            content_hash: asset.hash.clone(),
            kind: kind.to_string(),
            source_path: asset.path.clone(),
        });
    }
    Ok(resolved)
}

/// Re-resolve and hash each registered source immediately before the provider
/// run, then copy it under a neutral scratch filename. Provider prompts never
/// receive caller-supplied or arbitrary filesystem paths.
fn generation_reference_source(
    project: &cut_core::Project,
    expected: &GenerationReference,
    project_dir: &Path,
    checking_now: bool,
) -> Result<crate::project_copy_source::Admission, CutError> {
    let asset = project.assets.get(&expected.asset_id).ok_or_else(|| {
        CutError::new(
            error_codes::CONFLICT,
            format!(
                "reference asset '{}' was removed after generation was submitted",
                expected.asset_id
            ),
            "the reference asset was removed after the generation request began",
        )
        .with_suggested_action(
            "Choose a current reference asset from project.state and submit assets.generate again.",
        )
    })?;
    if asset.hash != expected.content_hash || asset.path != expected.source_path {
        return Err(CutError::new(
            error_codes::CONFLICT,
            format!(
                "reference asset '{}' changed after generation was submitted",
                expected.asset_id
            ),
            format!("reference asset '{}' now has a different file or content hash", expected.asset_id),
        ).with_suggested_action("Review the current asset in project.state and submit assets.generate again with its id."));
    }
    let admitted = crate::project_copy_source::admit(
        project_dir,
        &asset.path,
        &asset.hash,
        asset.full_file_digest.as_deref(),
        checking_now,
    )?;
    if !admitted.canonical.is_file() {
        return Err(CutError::new(
            error_codes::NOT_FOUND,
            format!("reference asset '{}' is offline", expected.asset_id),
            format!("{} is not a readable media file", asset.path),
            ).with_suggested_action("Restore the source file or call media.relink for this asset, then submit assets.generate again."));
    }
    Ok(admitted)
}

pub(crate) fn validate_generation_references(
    project: &cut_core::Project,
    references: &[GenerationReference],
    project_dir: &Path,
    checking: impl Fn(&str) -> bool,
) -> Result<(), CutError> {
    for expected in references {
        let admitted = generation_reference_source(
            project,
            expected,
            project_dir,
            checking(&expected.asset_id),
        )?;
        let full = crate::project_copy_source::full_file_digest(&admitted.canonical)?;
        admitted.verify_with_full_digest(&full)?;
    }
    Ok(())
}

pub(crate) fn copy_generation_references(
    project: &cut_core::Project,
    references: &[GenerationReference],
    project_dir: &Path,
    workspace: &Path,
    checking: impl Fn(&str) -> bool,
) -> Result<Vec<String>, CutError> {
    let mut copied = Vec::with_capacity(references.len());
    for (index, expected) in references.iter().enumerate() {
        let admitted = generation_reference_source(
            project,
            expected,
            project_dir,
            checking(&expected.asset_id),
        )?;
        let source = &admitted.canonical;
        let source_full = crate::project_copy_source::full_file_digest(source)?;
        admitted.verify_with_full_digest(&source_full)?;
        let extension = source
            .extension()
            .and_then(|value| value.to_str())
            .filter(|value| value.len() <= 8 && value.chars().all(|ch| ch.is_ascii_alphanumeric()))
            .unwrap_or(if expected.kind == "video" {
                "mp4"
            } else {
                "png"
            });
        let destination = workspace.join(format!("reference-{}.{}", index + 1, extension));
        std::fs::copy(source, &destination).map_err(|error| {
            CutError::new(
                error_codes::IO,
                format!(
                    "could not copy reference asset '{}' for generation",
                    expected.asset_id
                ),
                format!("the reference file could not be copied: {error}"),
            ).with_suggested_action("Check that the reference file is readable and this computer has free space, then submit assets.generate again.")
        })?;
        let copied_hash = crate::project_copy_source::full_file_digest(&destination)?;
        if copied_hash != source_full {
            let _ = std::fs::remove_file(&destination);
            return Err(CutError::new(
                error_codes::CONFLICT,
                format!("reference asset '{}' changed on disk", expected.asset_id),
                "the reference file changed while it was copied for generation",
            ).with_suggested_action("Wait for the source file to stop changing, then call media.relink or media.import and submit assets.generate again."));
        }
        copied.push(destination.display().to_string());
    }
    Ok(copied)
}

/// Publish provider output through a file created by Cut in the project. A
/// provider sandbox can own its scratch file (Windows CodexSandboxOffline does),
/// and renaming that inode into `assets/generated` carries the foreign owner
/// into durable project state. The private stage inherits the project's owner;
/// no-clobber publication keeps the generated id immutable.
pub(crate) fn publish_generated_media(
    source: &Path,
    destination: &Path,
) -> Result<String, CutError> {
    let metadata = std::fs::symlink_metadata(source).map_err(|error| {
        CutError::new(
            error_codes::IO,
            "could not inspect generated media",
            format!(
                "the generated file '{}' could not be inspected: {error}",
                source.display()
            ),
        )
        .with_suggested_action(
            "Check that the generated file is accessible, then retry the generation job.",
        )
    })?;
    if !metadata.file_type().is_file() || metadata.len() == 0 {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "generated media is not a nonempty regular file",
            "the selected provider returned no usable media file",
        ).with_suggested_action("Inspect the failed assets.generate job in jobs.status, then retry with another provider or reference asset."));
    }
    let source_hash = cut_core::hash_file(source)?;
    let parent = destination.parent().ok_or_else(|| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "generated media has no destination directory",
            "the chosen destination has no parent folder",
        )
        .with_suggested_action(
            "Report this failed assets.generate job; no generated file was saved.",
        )
    })?;
    let mut stage = tempfile::NamedTempFile::new_in(parent).map_err(|error| {
        CutError::new(error_codes::IO, "could not prepare the generated file", format!("the project destination '{}' could not create a temporary file: {error}", parent.display())).with_suggested_action("Free space and restore write access to the project folder, then retry the generation job.")
    })?;
    let mut input = std::fs::File::open(source).map_err(|error| {
        CutError::new(
            error_codes::IO,
            "could not read generated media",
            format!(
                "the generated file '{}' could not be opened: {error}",
                source.display()
            ),
        )
        .with_suggested_action(
            "Restore read access to the generated file, then retry the generation job.",
        )
    })?;
    std::io::copy(&mut input, stage.as_file_mut()).map_err(|error| {
        CutError::new(error_codes::IO, "could not copy generated media", format!("copying the generated file into the project stopped: {error}")).with_suggested_action("Free space and restore write access to the project folder, then retry the generation job.")
    })?;
    stage.as_file_mut().sync_all().map_err(|error| {
        CutError::new(
            error_codes::IO,
            "could not save generated media",
            format!("the generated file could not be saved to the project disk: {error}"),
        )
        .with_suggested_action(
            "Check the project disk and free space, then retry the generation job.",
        )
    })?;
    drop(input);
    drop(stage.persist_noclobber(destination).map_err(|error| {
        CutError::new(
            error_codes::IO,
            "could not save generated media",
            format!("the generated file could not be placed at '{}': {error}", destination.display()),
        ).with_suggested_action("Report this failed generation with the destination file name if it already exists; otherwise restore project write access and submit assets.generate again.")
    })?);
    let published_hash = cut_core::hash_file(destination)?;
    if published_hash != source_hash {
        let _ = std::fs::remove_file(destination);
        return Err(CutError::new(
            error_codes::CONFLICT,
            "generated media changed during publication",
            "the generated file changed between its first and final checks",
        )
        .with_suggested_action(
            "Wait for the generated file to finish saving, then call assets.generate again.",
        ));
    }
    Ok(published_hash)
}

fn generation_sidecar_record(
    project: &cut_core::Project,
    asset_id: &str,
    asset: &cut_core::Asset,
    media_path: &Path,
) -> Value {
    let sidecar = media_path.with_extension("json");
    let stem = media_path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    let media_is_symlink = std::fs::symlink_metadata(media_path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false);
    let provenance = read_generation_provenance(&sidecar);
    let mut integrity = if media_is_symlink {
        "unsafe_source"
    } else {
        match provenance.as_ref() {
            Ok(_) => "verified",
            Err(issue) => issue.integrity(),
        }
    };
    if integrity == "verified" {
        if let Ok(document) = provenance.as_ref() {
            if document.generation_id != stem || document.content_hash != asset.hash {
                integrity = "provenance_mismatch";
            }
        }
    }
    if integrity == "verified" {
        match cut_core::hash_file(media_path) {
            Ok(actual) if actual == asset.hash => {}
            Ok(_) => integrity = "changed",
            Err(_) => integrity = "offline",
        }
    }
    let reference_asset_ids = provenance
        .as_ref()
        .map(|document| {
            document
                .references
                .iter()
                .filter(|reference| project.assets.contains_key(&reference.asset_id))
                .map(|reference| reference.asset_id.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let document = provenance.as_ref().ok();
    let generation_id = document
        .map(|document| document.generation_id.as_str())
        .unwrap_or(stem);
    json!({
        "asset_id": asset_id,
        "generation_id": generation_id,
        "family_id": document.map(|document| document.family_id.as_str()).unwrap_or(generation_id),
        "provider": document.map(|document| document.provider.as_str()),
        "kind": document.map(|document| document.kind.as_str()).or_else(|| asset.probe.as_ref().and_then(|probe| probe.get("kind")).and_then(Value::as_str)),
        "model": document.and_then(|document| document.model.as_deref()),
        "prompt": document.map(|document| document.prompt.as_str()).unwrap_or(""),
        "variation": document.and_then(|document| document.variation.as_deref()),
        "reference_asset_ids": reference_asset_ids,
        "created_at_ms": document.and_then(|document| document.created_at_ms),
        "cost_usd": Value::Null,
        "cost_note": document.map(|document| document.cost_note.as_str()).unwrap_or("provider price was not recorded; check the provider account"),
        "content_hash": asset.hash,
        "provenance_schema": document.map(|document| document.schema.as_str()),
        "integrity": integrity,
    })
}

/// Read project-bound generated media without exposing source or provenance
/// paths. Sidecars are checked against both the registered asset hash and the
/// current immutable file before an item is reported as verified.
pub(super) async fn assets_generated_list(
    state: &AppState,
    args: Value,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        kind: Option<String>,
        limit: Option<usize>,
    }
    let args: Args = parse_args(args)?;
    if let Some(kind) = args.kind.as_deref() {
        if !matches!(kind, "image" | "video") {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                format!("unsupported generated-media kind '{kind}'"),
                format!("'{kind}' is not a generated image or video kind"),
            ).with_suggested_action("Pass kind as 'image' or 'video' to assets.generated_list, or omit kind to list both."));
        }
    }
    let limit = args.limit.unwrap_or(100).clamp(1, 200);
    let (project, dir) = {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        (store.project.clone(), store.dir.clone())
    };
    let generated_dir = dir.join("assets/generated");
    if std::fs::symlink_metadata(&generated_dir)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        return Ok(VerbResult::ok(
            json!({"items": [], "total": 0, "verified": 0}),
        ));
    }
    let generated_dir = crate::output_paths::existing_plain_project_relative_dir(
        &dir,
        Path::new("assets/generated"),
    )?;
    let generated_root = generated_dir.canonicalize().map_err(|error| {
        CutError::new(
            error_codes::IO,
            "could not open generated media history",
            format!("the project's generated media folder could not be opened: {error}"),
        )
        .with_suggested_action(
            "Restore access to the project's generated media folder, then open its history again.",
        )
    })?;
    let mut items = Vec::new();
    for (asset_id, asset) in &project.assets {
        let path = PathBuf::from(&asset.path);
        let path = if path.is_absolute() {
            path
        } else {
            dir.join(path)
        };
        let parent = match path.parent().and_then(|parent| parent.canonicalize().ok()) {
            Some(parent) => parent,
            None => continue,
        };
        if parent != generated_root {
            continue;
        }
        let record = generation_sidecar_record(&project, asset_id, asset, &path);
        if args
            .kind
            .as_deref()
            .is_some_and(|kind| record["kind"] != kind)
        {
            continue;
        }
        items.push(record);
    }
    items.sort_by(|left, right| {
        right["created_at_ms"]
            .as_u64()
            .unwrap_or(0)
            .cmp(&left["created_at_ms"].as_u64().unwrap_or(0))
            .then_with(|| {
                right["generation_id"]
                    .as_str()
                    .cmp(&left["generation_id"].as_str())
            })
    });
    let total = items.len();
    let verified = items
        .iter()
        .filter(|item| item["integrity"] == "verified")
        .count();
    items.truncate(limit);
    Ok(VerbResult::ok(
        json!({"items": items, "total": total, "verified": verified}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_project(
        source: &Path,
        hash: &str,
    ) -> (cut_core::Project, Vec<GenerationReference>) {
        let mut project = cut_core::Project::new("reference", Default::default());
        let asset: cut_core::Asset = serde_json::from_value(json!({
            "path": source,
            "hash": hash,
            "probe": {"kind": "video"}
        }))
        .unwrap();
        project.assets.insert("ref".into(), asset);
        let references = resolve_generation_references(&project, &["ref".into()]).unwrap();
        (project, references)
    }

    fn sparse_reference_video(path: &Path) {
        use std::io::{Seek, SeekFrom, Write};
        let mut file = std::fs::File::create(path).unwrap();
        file.write_all(include_bytes!("../../assets/first-edit-sample.mp4"))
            .unwrap();
        file.set_len(256 * 1024 * 1024 + 1).unwrap();
        file.seek(SeekFrom::End(-16)).unwrap();
        file.write_all(b"same sample tail").unwrap();
    }

    #[test]
    fn generation_refuses_unattested_sampled_outside_reference() {
        use std::io::{Seek, SeekFrom, Write};
        let root = tempfile::tempdir().unwrap();
        let project_dir = root.path().join("source.cutproj");
        std::fs::create_dir(&project_dir).unwrap();
        let source = root.path().join("outside.mp4");
        sparse_reference_video(&source);
        let sampled = cut_core::hash_file(&source).unwrap();
        assert!(sampled.starts_with("sha256s:"));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(&source)
            .unwrap();
        file.seek(SeekFrom::Start(128 * 1024 * 1024)).unwrap();
        file.write_all(b"private middle differs").unwrap();
        assert_eq!(cut_core::hash_file(&source).unwrap(), sampled);
        let (project, references) = reference_project(&source, &sampled);
        let error = validate_generation_references(&project, &references, &project_dir, |_| false)
            .unwrap_err();
        assert!(error.suggested_action.is_some(), "{error:?}");
        let scratch = root.path().join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        let error =
            copy_generation_references(&project, &references, &project_dir, &scratch, |_| false)
                .unwrap_err();
        assert!(error.suggested_action.is_some(), "{error:?}");
        assert!(std::fs::read_dir(scratch).unwrap().next().is_none());
    }

    #[test]
    fn generation_copies_sampled_reference_with_whole_digest() {
        let root = tempfile::tempdir().unwrap();
        let project_dir = root.path().join("source.cutproj");
        std::fs::create_dir(&project_dir).unwrap();
        let source = root.path().join("outside.mp4");
        std::fs::write(
            &source,
            include_bytes!("../../assets/first-edit-sample.mp4"),
        )
        .unwrap();
        let sampled = format!("sha256s:{}", "a".repeat(64));
        let (mut project, references) = reference_project(&source, &sampled);
        project.assets.get_mut("ref").unwrap().full_file_digest = Some(format!(
            "sha256:{}",
            crate::project_copy_source::full_file_digest(&source).unwrap()
        ));
        validate_generation_references(&project, &references, &project_dir, |_| false).unwrap();
        let scratch = root.path().join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        let copied =
            copy_generation_references(&project, &references, &project_dir, &scratch, |_| false)
                .unwrap();
        assert_eq!(
            crate::project_copy_source::full_file_digest(Path::new(&copied[0])).unwrap(),
            crate::project_copy_source::full_file_digest(&source).unwrap()
        );
    }

    #[test]
    fn generation_refuses_own_project_reference_without_import_hash() {
        let root = tempfile::tempdir().unwrap();
        let project_dir = root.path().join("source.cutproj");
        std::fs::create_dir(&project_dir).unwrap();
        let source = project_dir.join("own.mp4");
        std::fs::write(
            &source,
            include_bytes!("../../assets/first-edit-sample.mp4"),
        )
        .unwrap();
        let (project, references) = reference_project(&source, "");
        assert!(
            validate_generation_references(&project, &references, &project_dir, |_| false).is_err()
        );
        let scratch = root.path().join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        assert!(
            copy_generation_references(&project, &references, &project_dir, &scratch, |_| false)
                .is_err()
        );
        assert!(std::fs::read_dir(scratch).unwrap().next().is_none());
    }

    #[test]
    fn generation_checks_full_digest_for_external_reference() {
        let root = tempfile::tempdir().unwrap();
        let project_dir = root.path().join("source.cutproj");
        std::fs::create_dir(&project_dir).unwrap();
        let source = root.path().join("outside.mp4");
        std::fs::write(
            &source,
            include_bytes!("../../assets/first-edit-sample.mp4"),
        )
        .unwrap();
        let full = cut_core::hash_file(&source).unwrap();
        let (project, references) = reference_project(&source, &full);
        validate_generation_references(&project, &references, &project_dir, |_| false).unwrap();
        let scratch = root.path().join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        copy_generation_references(&project, &references, &project_dir, &scratch, |_| false)
            .unwrap();
        std::fs::write(&source, b"changed source").unwrap();
        let error = validate_generation_references(&project, &references, &project_dir, |_| false)
            .unwrap_err();
        assert_eq!(error.message, "outside.mp4 has changed since it was added.");
    }

    #[cfg(unix)]
    #[test]
    fn generation_link_out_of_project_needs_external_proof() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let project_dir = root.path().join("source.cutproj");
        std::fs::create_dir(&project_dir).unwrap();
        let outside = root.path().join("outside.mp4");
        std::fs::write(
            &outside,
            include_bytes!("../../assets/first-edit-sample.mp4"),
        )
        .unwrap();
        let link = project_dir.join("linked.mp4");
        symlink(&outside, &link).unwrap();
        let (project, references) = reference_project(&link, "");
        assert!(
            validate_generation_references(&project, &references, &project_dir, |_| false).is_err()
        );
    }

    #[test]
    fn generated_media_publication_copies_bytes_without_replacing_an_existing_id() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("provider.png");
        let destination = dir.path().join("generated.png");
        std::fs::write(&source, b"real provider bytes").unwrap();
        let hash = publish_generated_media(&source, &destination).unwrap();
        assert_eq!(hash, cut_core::hash_file(&source).unwrap());
        assert_eq!(std::fs::read(&destination).unwrap(), b"real provider bytes");
        assert!(
            source.exists(),
            "the provider workspace remains owned by its cleanup"
        );

        std::fs::write(&source, b"different provider bytes").unwrap();
        let error = publish_generated_media(&source, &destination).unwrap_err();
        assert!(error
            .suggested_action
            .as_deref()
            .is_some_and(|action| action.starts_with("Report this failed generation")));
        assert_eq!(std::fs::read(&destination).unwrap(), b"real provider bytes");
    }

    #[cfg(unix)]
    #[test]
    fn generated_media_publication_rejects_a_provider_symlink() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside.png");
        let source = dir.path().join("provider.png");
        let destination = dir.path().join("generated.png");
        std::fs::write(&outside, b"outside").unwrap();
        symlink(&outside, &source).unwrap();
        assert!(publish_generated_media(&source, &destination).is_err());
        assert!(!destination.exists());
    }

    #[test]
    fn generated_media_publication_explains_an_unreadable_source() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("missing.png");
        let destination = dir.path().join("generated.png");
        let error = publish_generated_media(&source, &destination).unwrap_err();
        assert!(error.cause.contains("missing.png"));
        assert!(error
            .suggested_action
            .as_deref()
            .is_some_and(|action| action.starts_with("Check that the generated file")));
    }

    #[test]
    fn base_generation_identity_is_compatible_and_variations_are_distinct() {
        let family = generation_family_id("codex", "image", None, "blue card", &[]);
        assert_eq!(family, generation_id(&family, None));
        assert_ne!(family, generation_id(&family, Some("take-2")));
        assert_ne!(
            generation_id(&family, Some("take-2")),
            generation_id(&family, Some("take-3"))
        );
    }

    #[test]
    fn variation_rejects_blank_control_and_oversized_values() {
        assert!(normalize_variation(Some(" ")).is_err());
        assert!(normalize_variation(Some("take\n2")).is_err());
        assert!(normalize_variation(Some(&"x".repeat(129))).is_err());
        assert_eq!(
            normalize_variation(Some(" take-2 ")).unwrap().as_deref(),
            Some("take-2")
        );
    }

    #[test]
    fn provenance_is_bounded_and_identity_checked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("generated.json");
        let references = vec![GenerationReference {
            asset_id: "asset-reference".into(),
            content_hash: format!("sha256:{}", "a".repeat(64)),
            kind: "image".into(),
            source_path: String::new(),
        }];
        let family_id = generation_family_id("codex", "image", None, "blue card", &references);
        let generation_id = generation_id(&family_id, Some("take-2"));
        let mut document = json!({
            "schema": "shellx-cut/generated-asset/2",
            "generation_id": generation_id,
            "family_id": family_id,
            "provider": "codex",
            "kind": "image",
            "model": null,
            "prompt": "blue card",
            "variation": "take-2",
            "references": [{
                "asset_id": references[0].asset_id.clone(),
                "content_hash": references[0].content_hash.clone(),
                "kind": references[0].kind.clone(),
            }],
            "created_at_ms": 1234,
            "cost_note": "price unavailable",
            "content_hash": format!("sha256:{}", "b".repeat(64)),
        });
        std::fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
        let parsed = read_generation_provenance(&path).unwrap();
        assert_eq!(parsed.family_id, family_id);
        assert_eq!(parsed.variation.as_deref(), Some("take-2"));
        assert_eq!(parsed.references.len(), 1);

        document["prompt"] = json!("different request");
        std::fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
        assert_eq!(
            read_generation_provenance(&path),
            Err(GenerationProvenanceIssue::Invalid)
        );

        std::fs::write(&path, vec![b' '; (MAX_PROVENANCE_BYTES + 1) as usize]).unwrap();
        assert_eq!(
            read_generation_provenance(&path),
            Err(GenerationProvenanceIssue::Invalid)
        );
    }

    #[test]
    fn legacy_provenance_remains_readable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.json");
        let generation_id = generation_family_id("codex", "image", None, "blue card", &[]);
        std::fs::write(
            &path,
            serde_json::to_vec(&json!({
                "schema": "shellx-cut/generated-asset/1",
                "generation_id": generation_id,
                "provider": "codex",
                "kind": "image",
                "model": null,
                "prompt": "blue card",
                "cost_note": "price unavailable",
                "content_hash": format!("sha256:{}", "c".repeat(64)),
            }))
            .unwrap(),
        )
        .unwrap();
        let parsed = read_generation_provenance(&path).unwrap();
        assert_eq!(parsed.schema, "shellx-cut/generated-asset/1");
        assert_eq!(parsed.family_id, generation_id);
        assert!(parsed.references.is_empty());
        assert_eq!(parsed.created_at_ms, None);
    }

    #[test]
    fn antigravity_provenance_is_image_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("antigravity.json");
        let generation_id = generation_family_id("antigravity", "image", None, "amber card", &[]);
        let document = json!({
            "schema": "shellx-cut/generated-asset/1",
            "generation_id": generation_id,
            "provider": "antigravity",
            "kind": "image",
            "model": null,
            "prompt": "amber card",
            "cost_note": "price unavailable",
            "content_hash": format!("sha256:{}", "d".repeat(64)),
        });
        std::fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
        assert_eq!(
            read_generation_provenance(&path).unwrap().provider,
            "antigravity"
        );

        let video_id = generation_family_id("antigravity", "video", None, "amber card", &[]);
        let mut video = document;
        video["generation_id"] = json!(video_id);
        video["kind"] = json!("video");
        std::fs::write(&path, serde_json::to_vec(&video).unwrap()).unwrap();
        assert_eq!(
            read_generation_provenance(&path),
            Err(GenerationProvenanceIssue::Invalid)
        );
    }
}
