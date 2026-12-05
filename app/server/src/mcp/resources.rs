//! Read-only MCP resources exposing the untruncated verb registry and bundled agent docs.

use super::denied_by_restricted_mcp_policy;
use crate::packaged_resources::agent_docs_root;
use crate::registry::VerbRegistry;
use crate::state::AppState;
use serde_json::{json, Value};

const VERBS_URI: &str = "shellx-cut://verbs";
const VERB_URI_PREFIX: &str = "shellx-cut://verb/";
const SKILL_DOC_URI: &str = "shellx-cut://docs/skill";
const REFERENCE_DOC_URI: &str = "shellx-cut://docs/reference";
const CRAFT_DOC_URI_PREFIX: &str = "shellx-cut://docs/craft/";
const CRAFT_DOC_DIR: &str = "skill/shellx-cut/craft";

/// The craft guides that ship with the skill: `(uri name, file, title, when to read it)`.
/// A fixed table, never a directory listing, so a resource name cannot reach a
/// path the table does not name. `resources_tests` fails when a file is added to
/// the craft folder without a line here.
const CRAFT_DOCS: [(&str, &str, &str, &str); 12] = [
    ("index", "INDEX.md", "ShellX Cut craft guides: index", "Which craft guide to read for which job, and the reading order for a first job."),
    ("review-discipline", "review-discipline.md", "ShellX Cut craft: review discipline", "How an agent reviews its own edit: diff before render, the render ladder, reading the receipt, when to escalate. Read for every job."),
    ("talking-head-cleanup", "talking-head-cleanup.md", "ShellX Cut craft: talking-head cleanup", "Cleaning a person-to-camera recording: bad takes, fillers, silences, the three-pass recipe."),
    ("podcast-episode", "podcast-episode.md", "ShellX Cut craft: podcast episode", "Editing a long conversation: minimal cuts, chapters, music beds, loudness for delivery."),
    ("screen-demo-polish", "screen-demo-polish.md", "ShellX Cut craft: screen-demo polish", "Cutting screen recordings: why silence is often the action, the silence and scene map, captions over the UI."),
    ("pacing-and-rhythm", "pacing-and-rhythm.md", "ShellX Cut craft: pacing and rhythm", "Deciding where cuts land: breathing room, jump cuts, J and L cuts, pacing budgets per format."),
    ("captions-that-work", "captions-that-work.md", "ShellX Cut craft: captions that work", "Generating and styling captions: line length, legibility, safe zones, burned-in versus SRT, checking frames."),
    ("audio-baseline", "audio-baseline.md", "ShellX Cut craft: audio baseline", "The audio pass: what LUFS and true peak mean, gain, ducking, when gain is not enough."),
    ("platform-deliverables", "platform-deliverables.md", "ShellX Cut craft: platform deliverables", "Exporting for YouTube, Shorts, LinkedIn and podcasts; hand-off to other editors; one master for several platforms."),
    ("fix-failed-checks", "fix-failed-checks.md", "ShellX Cut craft: fix failed checks", "After any failed verify.checks result: how to read each check's evidence and the verbs that fix it, with the two-round limit."),
    ("generate-director-questioning", "generate-director-questioning.md", "ShellX Cut craft: Generate director questioning", "Guiding Generate storyboard intake in Agent Chat: one focused question per turn, stated, inferred and missing fields."),
    ("generate-storyboard-planning", "generate-storyboard-planning.md", "ShellX Cut craft: Generate storyboard planning", "Planning a multi-scene Generate storyboard: real template ids, missing assets named, evidence before any preview or insert claim."),
];

/// The text of the full-reference resource, with the verb count taken from the
/// registry the server runs, so a new verb never leaves a stale number here.
fn reference_description(verb_count: usize) -> String {
    format!(
        "Complete {verb_count}-verb table with arguments, returns, ops/job facts, and requirements."
    )
}

pub(super) const INITIALIZE_INSTRUCTIONS: &str =
    "With the Cut window open, show the person where things are: ui.open brings a panel into view and returns its selector; ui.state lists control selectors; ui.highlight points at a selector. ui.select selects timeline clips by clip ID. tools/list returns concise tool summaries within client size budgets. Full untruncated verb descriptions, argument prose, and shared mutation controls (request_id, expected_revision, expected_project_origin_sha256) live in MCP resources (shellx-cut://verbs, shellx-cut://verb/{name}, shellx-cut://docs/skill, shellx-cut://docs/reference, and the craft guides shellx-cut://docs/craft/{name}, listed by resources/list).";

pub(super) const RESTRICTED_INITIALIZE_INSTRUCTIONS: &str =
    "tools/list returns concise tool summaries within client size budgets. Full untruncated verb descriptions, argument prose, and shared mutation controls (request_id, expected_revision, expected_project_origin_sha256) live in MCP resources (shellx-cut://verbs, shellx-cut://verb/{name}, shellx-cut://docs/skill, shellx-cut://docs/reference, and the craft guides shellx-cut://docs/craft/{name}, listed by resources/list).";

/// List the static MCP resources visible to the current client environment.
pub(super) fn list_resources(state: &AppState, restricted_mcp: bool) -> Value {
    let mut resources = vec![json!({
        "uri": VERBS_URI,
        "name": "ShellX Cut full verb registry",
        "description": "Complete untruncated verb descriptions, input schemas, result contracts, and shared mutation controls.",
        "mimeType": "application/json",
    })];
    if !restricted_mcp {
        if let Some(root) = agent_docs_root() {
            if root.join("skill/shellx-cut/SKILL.md").is_file() {
                resources.push(json!({
                    "uri": SKILL_DOC_URI,
                    "name": "ShellX Cut agent skill guide",
                    "description": "End-to-end agent workflow guide, terminology table, and operational rules.",
                    "mimeType": "text/markdown",
                }));
            }
            if root.join("skill/shellx-cut/reference.md").is_file() {
                resources.push(json!({
                    "uri": REFERENCE_DOC_URI,
                    "name": "ShellX Cut full verb reference",
                    "description": reference_description(state.registry.verbs.len()),
                    "mimeType": "text/markdown",
                }));
            }
            for (name, file, title, description) in CRAFT_DOCS {
                if root.join(CRAFT_DOC_DIR).join(file).is_file() {
                    resources.push(json!({
                        "uri": format!("{CRAFT_DOC_URI_PREFIX}{name}"),
                        "name": title,
                        "description": description,
                        "mimeType": "text/markdown",
                    }));
                }
            }
        }
    }
    json!({ "resources": resources })
}

/// List parameterized MCP resource templates for per-verb full contracts.
pub(super) fn list_resource_templates() -> Value {
    json!({
        "resourceTemplates": [
            {
                "uriTemplate": "shellx-cut://verb/{name}",
                "name": "ShellX Cut verb contract",
                "description": "Full untruncated description, input schema, result contract, and behavior metadata for one verb (dot or underscore name).",
                "mimeType": "application/json",
            }
        ]
    })
}

/// Read one MCP resource, enforcing the same restricted policy as `tools/list`.
pub(super) fn read_resource(
    state: &AppState,
    uri: &str,
    restricted_mcp: bool,
) -> Result<Value, (i64, String)> {
    if uri == VERBS_URI {
        let text = full_verbs_json(state, restricted_mcp)?;
        return Ok(text_contents(uri, "application/json", text));
    }
    if uri == SKILL_DOC_URI {
        return read_agent_doc(uri, "skill/shellx-cut/SKILL.md", restricted_mcp);
    }
    if uri == REFERENCE_DOC_URI {
        return read_agent_doc(uri, "skill/shellx-cut/reference.md", restricted_mcp);
    }
    if let Some(name) = uri.strip_prefix(CRAFT_DOC_URI_PREFIX) {
        let Some((_, file, _, _)) = CRAFT_DOCS.iter().find(|entry| entry.0 == name) else {
            return Err((-32002, format!("MCP resource not found: {uri}")));
        };
        return read_agent_doc(uri, &format!("{CRAFT_DOC_DIR}/{file}"), restricted_mcp);
    }
    if let Some(raw_name) = uri.strip_prefix(VERB_URI_PREFIX) {
        if raw_name.is_empty() || raw_name.contains('/') || raw_name.contains('\\') {
            return Err((-32002, format!("MCP resource not found: {uri}")));
        }
        let Some(spec) = state
            .registry
            .get(raw_name)
            .or_else(|| state.registry.verb_for_tool(raw_name))
        else {
            return Err((-32002, format!("MCP resource not found: {uri}")));
        };
        if denied_by_restricted_mcp_policy(spec, restricted_mcp) {
            return Err((
                -32002,
                format!("resource denied by agent.chat policy: {uri}"),
            ));
        }
        let verb_json = state
            .registry
            .public_json()
            .get("verbs")
            .and_then(Value::as_array)
            .and_then(|verbs| {
                verbs
                    .iter()
                    .find(|entry| entry.get("name").and_then(Value::as_str) == Some(&spec.name))
            })
            .cloned()
            .ok_or_else(|| (-32603, format!("missing verb payload for '{}'", spec.name)))?;
        let mut payload = verb_json;
        if let Some(map) = payload.as_object_mut() {
            map.insert(
                "mcp_tool_name".into(),
                json!(VerbRegistry::mcp_tool_name(&spec.name)),
            );
        }
        let text = serde_json::to_string(&payload)
            .map_err(|error| (-32603, format!("failed to encode verb resource: {error}")))?;
        return Ok(text_contents(uri, "application/json", text));
    }
    Err((-32002, format!("MCP resource not found: {uri}")))
}

fn full_verbs_json(state: &AppState, restricted_mcp: bool) -> Result<String, (i64, String)> {
    let public = state.registry.public_json();
    if !restricted_mcp {
        return serde_json::to_string(public)
            .map_err(|error| (-32603, format!("failed to encode verbs resource: {error}")));
    }
    let mut filtered = public.clone();
    if let Some(verbs) = filtered.get_mut("verbs").and_then(Value::as_array_mut) {
        verbs.retain(|entry| {
            entry
                .get("name")
                .and_then(Value::as_str)
                .and_then(|name| state.registry.get(name))
                .is_some_and(|spec| !denied_by_restricted_mcp_policy(spec, true))
        });
    }
    serde_json::to_string(&filtered)
        .map_err(|error| (-32603, format!("failed to encode verbs resource: {error}")))
}

fn read_agent_doc(
    uri: &str,
    relative_path: &str,
    restricted_mcp: bool,
) -> Result<Value, (i64, String)> {
    if restricted_mcp {
        return Err((
            -32002,
            format!("resource denied by agent.chat policy: {uri}"),
        ));
    }
    let Some(root) = agent_docs_root() else {
        return Err((-32002, format!("agent docs are not bundled: {uri}")));
    };
    let text = std::fs::read_to_string(root.join(relative_path))
        .map_err(|_| (-32002, format!("MCP resource not found: {uri}")))?;
    Ok(text_contents(uri, "text/markdown", text))
}

fn text_contents(uri: &str, mime_type: &str, text: String) -> Value {
    json!({
        "contents": [{
            "uri": uri,
            "mimeType": mime_type,
            "text": text,
        }]
    })
}

#[cfg(test)]
#[path = "resources_tests.rs"]
mod tests;
