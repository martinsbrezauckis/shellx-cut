use super::*;

#[test]
fn identity_is_fresh_and_available_only_when_installed() {
    let first = new_desktop_relay_identity().unwrap();
    let second = new_desktop_relay_identity().unwrap();
    assert_eq!(first.len(), 64);
    assert_ne!(first, second);
    let state = DesktopRelayIdentity(Mutex::new(None));
    assert!(state.0.lock().unwrap().is_none());
    let page = tauri::Url::parse(&format!(
        "http://127.0.0.1:6161/?cut-ui={}&cut-engine={}",
        "a".repeat(64),
        "b".repeat(64)
    ))
    .unwrap();
    *state.0.lock().unwrap() = Some(OwnedEngineIdentity {
        root: first.clone(),
        page: page.clone(),
        child_id: 123,
    });
    let record = state.0.lock().unwrap();
    assert_eq!(
        record.as_ref().map(|record| record.root.as_str()),
        Some(first.as_str())
    );
    assert_eq!(record.as_ref().map(|record| &record.page), Some(&page));
    assert_eq!(record.as_ref().map(|record| record.child_id), Some(123));
}

#[test]
fn capability_limits_the_identity_command_to_the_selected_main_window() {
    let permission = include_str!("../permissions/desktop-relay-identity.toml");
    assert!(permission.contains("commands.allow = [\"desktop_relay_identity\"]"));
    let source = include_str!("lib.rs");
    let capability = source
        .split("fn grant_engine_origin_capability(")
        .nth(1)
        .unwrap()
        .split("fn ")
        .next()
        .unwrap();
    assert!(capability.contains(".remote(origin)"));
    assert!(capability.contains(".window(\"main\")"));
    assert!(capability.contains(".permission(\"allow-desktop-relay-identity\")"));
    assert!(!include_str!("../capabilities/default.json").contains("allow-desktop-relay-identity"));
}
