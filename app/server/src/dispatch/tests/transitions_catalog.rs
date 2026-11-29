//! `transitions.list` through the real dispatcher: the transition catalog the
//! crossfade popover and agents pick styles from.
use super::*;

async fn project_in(dir: &std::path::Path, state: &AppState) {
    let created = dispatch(
        state,
        "project.create",
        json!({"name":"transitions","dir": dir.join("transitions.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
}

fn crossfade_styles(state: &AppState) -> Vec<String> {
    state
        .registry
        .get("edit.crossfade")
        .expect("edit.crossfade is registered")
        .args["properties"]["transition"]["enum"]
        .as_array()
        .expect("edit.crossfade lists its transition styles")
        .iter()
        .map(|style| style.as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn transitions_list_returns_the_catalog_with_and_without_a_project() {
    let state = AppState::new();
    let before = dispatch(&state, "transitions.list", json!({}), test_actor()).await;
    assert!(before.ok, "{:?}", before.error);
    let before = before.result.unwrap();

    // The catalog is the same list `edit.crossfade` accepts, in both directions.
    let listed: Vec<String> = before["transitions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap().to_owned())
        .collect();
    let mut accepted = crossfade_styles(&state);
    assert_eq!(before["count"], listed.len());
    assert_eq!(listed.len(), accepted.len());
    let mut sorted = listed.clone();
    sorted.sort();
    accepted.sort();
    assert_eq!(sorted, accepted);

    // Every entry says what it looks like and which family it belongs to, and
    // the family list is exactly those families, each once.
    let mut families = Vec::new();
    for entry in before["transitions"].as_array().unwrap() {
        let family = entry["category"].as_str().unwrap();
        assert!(!family.is_empty(), "{entry}");
        assert!(entry["description"].as_str().unwrap().len() > 5, "{entry}");
        if !families.contains(&family) {
            families.push(family);
        }
    }
    let categories: Vec<&str> = before["categories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|family| family.as_str().unwrap())
        .collect();
    assert_eq!(categories, families);
    assert!(categories.contains(&"dissolve") && categories.contains(&"wipe"));
    let fade = &before["transitions"][0];
    assert_eq!(fade["name"], "fade");
    assert!(fade["direction"].is_null(), "a dissolve has no direction");

    // An open project changes nothing: the catalog does not depend on it.
    let dir = tempfile::tempdir().unwrap();
    project_in(dir.path(), &state).await;
    let after = dispatch(&state, "transitions.list", json!({}), test_actor()).await;
    assert!(after.ok, "{:?}", after.error);
    assert_eq!(after.result.unwrap(), before);
}

#[tokio::test]
async fn transitions_list_refuses_arguments_it_does_not_take() {
    let state = AppState::new();
    let refused = dispatch(
        &state,
        "transitions.list",
        json!({"category":"wipe"}),
        test_actor(),
    )
    .await;
    assert!(!refused.ok);
    let error = refused.error.unwrap();
    assert_eq!(error.code, error_codes::INVALID_ARGS);
    assert!(error.message.contains("transitions.list"), "{error:?}");
    assert!(error.message.contains("/category"), "{error:?}");
    assert!(
        error
            .suggested_action
            .as_deref()
            .is_some_and(|action| action.contains("GET /api/verbs")),
        "{error:?}"
    );
}
