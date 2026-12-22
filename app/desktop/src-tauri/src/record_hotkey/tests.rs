use super::*;

#[test]
fn a_failed_native_registration_is_reported_with_its_reason() {
    let failed = native_registration_capability(Err(
        "HotKey already registered by another program.".to_string(),
    ));
    assert_eq!(failed.state, "unavailable");
    assert_eq!(failed.scope, "focused_only");
    assert!(!failed.enabled);
    let reason = failed.reason.expect("a failure always carries its reason");
    assert!(reason.contains("HotKey already registered by another program"));
    assert!(reason.contains("Another program may already use F9"));
    assert!(reason.contains("still works while ShellX Cut is focused"));

    let registered = native_registration_capability(Ok(()));
    assert_eq!(registered.state, "registered");
    assert_eq!(registered.scope, "global");
    assert!(registered.reason.is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn startup_defaults_on_unless_the_user_explicitly_disabled_global_f9() {
    assert!(should_configure_on_startup(None));
    assert!(should_configure_on_startup(Some(true)));
    assert!(!should_configure_on_startup(Some(false)));
}

#[cfg(target_os = "linux")]
#[test]
fn valid_saved_false_is_the_only_preference_that_suppresses_startup() {
    let encode = |schema: &str, enabled| {
        serde_json::to_vec(&StoredPreference {
            schema: schema.to_string(),
            enabled,
        })
        .unwrap()
    };
    assert_eq!(
        parse_preference(&encode(PREFERENCE_SCHEMA, true)),
        Some(true)
    );
    assert_eq!(
        parse_preference(&encode(PREFERENCE_SCHEMA, false)),
        Some(false)
    );
    assert_eq!(parse_preference(&encode("foreign", false)), None);
    assert_eq!(parse_preference(b"not-json"), None);
}

#[cfg(target_os = "linux")]
fn preference_test_dir() -> std::path::PathBuf {
    let name = format!("cut-hotkey-pref-{:016x}", getrandom::u64().unwrap());
    let dir = std::env::temp_dir().join(name);
    std::fs::create_dir(&dir).unwrap();
    dir
}

#[cfg(target_os = "linux")]
#[test]
fn saved_global_f9_opt_out_survives_a_new_read() {
    let dir = preference_test_dir();
    let path = dir.join(PREFERENCE_FILE);
    let bytes = serde_json::to_vec(&StoredPreference {
        schema: PREFERENCE_SCHEMA.to_string(),
        enabled: false,
    })
    .unwrap();
    crate::update_settings::write_preference_atomically(&path, &bytes).unwrap();
    assert_eq!(read_preference(&path), Some(false));
    assert!(!should_configure_on_startup(read_preference(&path)));
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn failed_global_f9_preference_replacement_keeps_saved_opt_out() {
    let dir = preference_test_dir();
    let path = dir.join(PREFERENCE_FILE);
    let saved = serde_json::to_vec(&StoredPreference {
        schema: PREFERENCE_SCHEMA.to_string(),
        enabled: false,
    })
    .unwrap();
    crate::update_settings::write_preference_atomically(&path, &saved).unwrap();
    let error = crate::update_settings::write_preference_with(&path, b"replacement", |_, _| {
        Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
    })
    .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    assert!(!should_configure_on_startup(read_preference(&path)));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn a_stopped_gnome_listener_cannot_still_report_configured_or_observed() {
    for state in ["configured", "observed"] {
        let published = Capability::gnome(state, true, None);
        let alive = effective_gnome_capability(published.clone(), false);
        assert_eq!(alive.state, state);
        assert!(alive.enabled);

        let stopped = effective_gnome_capability(published, true);
        assert_eq!(stopped.state, "disabled");
        assert_eq!(stopped.scope, "focused_only");
        assert!(!stopped.enabled);
        assert!(stopped.can_enable);
        assert!(stopped.reason.unwrap().contains("Enable global F9 again"));
    }
    let native = effective_gnome_capability(Capability::native_registered(), true);
    assert_eq!(native.state, "registered");
    assert!(native.enabled);
}

#[cfg(target_os = "linux")]
#[test]
fn an_enabled_gnome_capability_requires_an_owned_listener() {
    for published in ["configured", "observed"] {
        let state = RecordHotkeyState {
            capability: Mutex::new(Capability::gnome(published, true, None)),
            runtime: Mutex::new(Runtime { service: None }),
        };
        let actual = capability(&state);
        assert_eq!(
            actual.state, "disabled",
            "stale {published} without listener"
        );
        assert!(!actual.enabled);
        assert_eq!(actual.scope, "focused_only");
    }
}

#[test]
fn only_the_exact_forwarder_argument_can_skip_desktop_startup() {
    assert!(is_exact_forwarder(["--record-hotkey-forwarder"]));
    assert!(!is_exact_forwarder(["--record-hotkey-forwarder", "extra"]));
    assert!(!is_exact_forwarder(["--version"]));
}

#[cfg(target_os = "linux")]
#[test]
fn disabled_gnome_capability_keeps_manual_enable_available() {
    let capability = Capability::gnome("disabled", false, Some("focused only".to_string()));
    assert_eq!(capability.scope, "focused_only");
    assert!(!capability.enabled);
    assert!(capability.can_enable);
}

#[cfg(target_os = "linux")]
#[test]
fn failed_binding_cleanup_still_publishes_the_disabled_local_state() {
    let capability = disabled_gnome_capability(Some("entry is foreign".to_string()));
    assert_eq!(capability.state, "disabled");
    assert!(!capability.enabled);
    assert!(capability
        .reason
        .as_deref()
        .is_some_and(|reason| reason.contains("could not be removed")));
}

#[cfg(target_os = "linux")]
#[test]
fn startup_refusal_keeps_focused_f9_and_reports_the_actual_blocker() {
    let capability = startup_failure_capability("F9 belongs to another shortcut".to_string());
    assert_eq!(capability.state, "disabled");
    assert_eq!(capability.scope, "focused_only");
    assert!(!capability.enabled);
    assert!(capability.can_enable);
    assert!(capability
        .reason
        .as_deref()
        .is_some_and(|reason| reason.contains("F9 belongs to another shortcut")));
}

#[cfg(target_os = "linux")]
#[test]
fn startup_refusal_does_not_duplicate_error_punctuation() {
    let capability = startup_failure_capability("GNOME did not preserve F9.".to_string());
    assert_eq!(
        capability.reason.as_deref(),
        Some("Global F9 could not be configured at startup: GNOME did not preserve F9. F9 still works while ShellX Cut is focused.")
    );
}
