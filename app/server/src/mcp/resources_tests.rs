use super::*;
use crate::mcp::{handle_sync_method, McpMode};

#[test]
fn initialize_advertises_resources_and_summary_instructions() {
    let state = AppState::new();
    let msg = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {}}
    });
    let reply = handle_sync_method(&state, McpMode::Proxy, &msg, false)
        .expect("initialize returns a JSON-RPC reply");
    assert_eq!(reply["result"]["protocolVersion"], "2025-06-18");
    assert!(reply["result"]["capabilities"]["tools"].is_object());
    assert!(reply["result"]["capabilities"]["resources"].is_object());
    assert!(reply["result"]["instructions"]
        .as_str()
        .is_some_and(|text| text.contains("shellx-cut://verbs")));
    assert!(reply["result"]["instructions"]
        .as_str()
        .is_some_and(|text| text.contains("ui.open")
            && text.contains("ui.highlight")
            && text.contains("ui.select")));

    let restricted = handle_sync_method(&state, McpMode::Proxy, &msg, true)
        .expect("restricted initialize returns a JSON-RPC reply");
    assert!(!restricted["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains("ui.highlight"));
}

#[test]
fn resources_list_and_templates_expose_full_registry_and_respect_containment() {
    let state = AppState::new();
    let unrestricted = list_resources(&state, false);
    let uris: Vec<_> = unrestricted["resources"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["uri"].as_str())
        .collect();
    assert!(uris.contains(&VERBS_URI));
    assert!(uris.contains(&SKILL_DOC_URI));
    assert!(uris.contains(&REFERENCE_DOC_URI));

    let restricted = list_resources(&state, true);
    let restricted_uris: Vec<_> = restricted["resources"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["uri"].as_str())
        .collect();
    assert_eq!(restricted_uris, vec![VERBS_URI]);

    let templates = list_resource_templates();
    assert_eq!(
        templates["resourceTemplates"][0]["uriTemplate"],
        "shellx-cut://verb/{name}"
    );
}

#[test]
fn per_verb_resource_returns_untruncated_contract_for_dot_or_mcp_name() {
    let state = AppState::new();
    let by_dot = read_resource(&state, "shellx-cut://verb/screen_record.start", false)
        .expect("dot verb resource must resolve");
    let by_mcp = read_resource(&state, "shellx-cut://verb/screen_record_start", false)
        .expect("MCP tool name resource must resolve");

    let dot_text = by_dot["contents"][0]["text"].as_str().unwrap();
    let mcp_text = by_mcp["contents"][0]["text"].as_str().unwrap();
    let dot_val: Value = serde_json::from_str(dot_text).unwrap();
    let mcp_val: Value = serde_json::from_str(mcp_text).unwrap();
    assert_eq!(dot_val, mcp_val);
    assert_eq!(dot_val["name"], "screen_record.start");
    assert_eq!(dot_val["mcp_tool_name"], "screen_record_start");
    assert!(
        dot_val["description"].as_str().unwrap().len() > 1_000,
        "resource must retain the untruncated description"
    );
    assert!(
        dot_val["args"]["properties"]["request_id"]["description"]
            .as_str()
            .is_some_and(|text| text.contains("Caller-generated retry identity")),
        "resource must retain shared mutation control descriptions"
    );
}

#[test]
fn full_verbs_resource_and_docs_enforce_containment_and_reject_unknown_uris() {
    let state = AppState::new();
    let all_verbs = read_resource(&state, VERBS_URI, false).unwrap();
    let all_json: Value =
        serde_json::from_str(all_verbs["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        all_json["verbs"].as_array().unwrap().len(),
        state.registry.verbs.len()
    );

    let restricted_verbs = read_resource(&state, VERBS_URI, true).unwrap();
    let restricted_json: Value =
        serde_json::from_str(restricted_verbs["contents"][0]["text"].as_str().unwrap()).unwrap();
    let restricted_names: Vec<_> = restricted_json["verbs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|verb| verb["name"].as_str())
        .collect();
    assert!(restricted_names.contains(&"edit.add_marker"));
    assert!(!restricted_names.contains(&"project.open"));

    let denied_verb = read_resource(&state, "shellx-cut://verb/project.open", true).unwrap_err();
    assert_eq!(denied_verb.0, -32002);
    let denied_doc = read_resource(&state, SKILL_DOC_URI, true).unwrap_err();
    assert_eq!(denied_doc.0, -32002);

    let skill_doc = read_resource(&state, SKILL_DOC_URI, false).unwrap();
    assert!(skill_doc["contents"][0]["text"]
        .as_str()
        .unwrap()
        .contains("ShellX Cut"));

    for bad_uri in [
        "shellx-cut://verb/",
        "shellx-cut://verb/does.not.exist",
        "shellx-cut://verb/../Cargo.toml",
        "file:///etc/passwd",
    ] {
        let err = read_resource(&state, bad_uri, false).unwrap_err();
        assert_eq!(err.0, -32002, "unexpected error for {bad_uri}: {err:?}");
    }

    let missing_uri = handle_sync_method(
        &state,
        McpMode::Proxy,
        &json!({"jsonrpc": "2.0", "id": 9, "method": "resources/read", "params": {}}),
        false,
    )
    .unwrap();
    assert_eq!(missing_uri["error"]["code"], -32602);
}

fn listed(restricted: bool) -> Vec<Value> {
    let state = AppState::new();
    list_resources(&state, restricted)["resources"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn reference_resource_text_carries_the_registry_verb_count() {
    let state = AppState::new();
    let reference = listed(false)
        .into_iter()
        .find(|item| item["uri"] == REFERENCE_DOC_URI)
        .expect("the reference resource is listed");
    assert_eq!(
        reference["description"],
        format!(
            "Complete {}-verb table with arguments, returns, ops/job facts, and requirements.",
            state.registry.verbs.len()
        )
    );
    // The number comes from the argument, not from a literal.
    assert!(reference_description(7).starts_with("Complete 7-verb table"));
    assert!(reference_description(1000).starts_with("Complete 1000-verb table"));
}

/// An MCP-only client must be able to read every craft guide the skill ships:
/// each file of the craft folder is listed with a name and description, and
/// reading it returns the file's own text.
#[test]
fn every_craft_guide_is_listed_and_readable_through_mcp() {
    let state = AppState::new();
    let root = agent_docs_root().expect("tests run from the checkout, which holds the agent docs");
    let craft_dir = root.join(CRAFT_DOC_DIR);
    let mut files: Vec<String> = std::fs::read_dir(&craft_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    let mut table: Vec<String> = CRAFT_DOCS.iter().map(|entry| entry.1.to_string()).collect();
    table.sort();
    assert_eq!(
        files, table,
        "a craft guide was added or removed: update CRAFT_DOCS in mcp/resources.rs"
    );

    let items = listed(false);
    let mut names = std::collections::BTreeSet::new();
    for (name, file, title, description) in CRAFT_DOCS {
        let uri = format!("{CRAFT_DOC_URI_PREFIX}{name}");
        let item = items
            .iter()
            .find(|item| item["uri"] == uri.as_str())
            .unwrap_or_else(|| panic!("{uri} is not listed"));
        assert_eq!(item["name"], title);
        assert_eq!(item["description"], description);
        assert_eq!(item["mimeType"], "text/markdown");
        assert!(!title.is_empty() && description.len() > 30, "{uri}");
        assert!(names.insert(title), "duplicate resource name {title}");

        let read = read_resource(&state, &uri, false).unwrap();
        assert_eq!(read["contents"][0]["uri"], uri.as_str());
        let text = read["contents"][0]["text"].as_str().unwrap();
        assert_eq!(text, std::fs::read_to_string(craft_dir.join(file)).unwrap());
        assert!(
            text.starts_with("# "),
            "{uri} should start with its heading"
        );
    }

    // The restricted Agent Chat environment sees none of them and cannot read them.
    assert!(listed(true).iter().all(|item| !item["uri"]
        .as_str()
        .unwrap()
        .starts_with(CRAFT_DOC_URI_PREFIX)));
    let denied = read_resource(
        &state,
        &format!("{CRAFT_DOC_URI_PREFIX}review-discipline"),
        true,
    )
    .unwrap_err();
    assert_eq!(denied.0, -32002);

    // A name outside the table is not a file path.
    for bad in [
        "",
        "SKILL",
        "../SKILL",
        "..%2FSKILL",
        "review-discipline.md",
        "INDEX",
    ] {
        let err =
            read_resource(&state, &format!("{CRAFT_DOC_URI_PREFIX}{bad}"), false).unwrap_err();
        assert_eq!(err.0, -32002, "craft name {bad:?}: {err:?}");
    }
}

#[test]
fn craft_resources_are_reachable_through_the_json_rpc_methods() {
    let state = AppState::new();
    let list = handle_sync_method(
        &state,
        McpMode::Proxy,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "resources/list"}),
        false,
    )
    .unwrap();
    let uri = format!("{CRAFT_DOC_URI_PREFIX}pacing-and-rhythm");
    assert!(list["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["uri"] == uri.as_str()));
    let read = handle_sync_method(
        &state,
        McpMode::Proxy,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "resources/read", "params": {"uri": uri}}),
        false,
    )
    .unwrap();
    assert!(read["result"]["contents"][0]["text"]
        .as_str()
        .unwrap()
        .starts_with("# Pacing and rhythm"));
}

#[test]
fn legacy_visual_tools_stay_internal_in_summaries_and_resources() {
    let state = AppState::new();
    let tools = crate::mcp::list_tools(&state);
    for name in ["media.index", "media.search"] {
        let tool_name = VerbRegistry::mcp_tool_name(name);
        let tool = tools.iter().find(|t| t["name"] == tool_name).unwrap();
        assert!(tool["description"]
            .as_str()
            .unwrap()
            .starts_with("Internal only"));
        let uri = format!("{VERB_URI_PREFIX}{name}");
        let resource = read_resource(&state, &uri, false).unwrap();
        let verb: Value =
            serde_json::from_str(resource["contents"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(verb["behavior"]["ui_exposure"], "internal");
        assert_eq!(verb["behavior"]["agent_chat"], "deny");
        assert!(verb["description"]
            .as_str()
            .unwrap()
            .starts_with("Internal only"));
        assert_eq!(read_resource(&state, &uri, true).unwrap_err().0, -32002);
    }
}
