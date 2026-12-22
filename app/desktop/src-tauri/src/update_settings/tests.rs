use super::*;

#[test]
fn explicit_launch_check_modes_round_trip_through_the_parser() {
    for enabled in [true, false] {
        let bytes = serde_json::to_vec(&StoredUpdatePreferences {
            schema: SETTINGS_SCHEMA.to_string(),
            check_on_launch: enabled,
        })
        .unwrap();
        assert_eq!(parse_check_on_launch(&bytes), enabled);
    }
}

#[test]
fn absent_malformed_or_wrong_schema_preferences_keep_the_disclosed_default() {
    assert!(read_check_on_launch(Path::new(
        "definitely-not-a-real-update-pref.json"
    )));
    assert!(parse_check_on_launch(b"not json"));
    assert!(parse_check_on_launch(
        br#"{"schema":"shellx-cut/update-preferences/0","check_on_launch":false}"#
    ));
}

#[test]
fn without_update_checks_the_preference_reads_off_and_cannot_be_set() {
    // A stored "on" reads as off in an unsupported build.
    let reply = preference_reply(false, true);
    assert_eq!(reply["check_on_launch"], false);
    assert_eq!(reply["supported"], false);
    assert!(reply["reason"].as_str().unwrap().contains("unavailable"));
    let dir = scratch("unsupported");
    let path = dir.join(SETTINGS_FILE);
    let stored = br#"{"schema":"shellx-cut/update-preferences/1","check_on_launch":true}"#;
    std::fs::write(&path, stored).unwrap();
    for value in [true, false] {
        let error = store_preference(false, &path, value).unwrap_err();
        assert!(
            error.contains("cannot be set") && error.contains("this build"),
            "{error}"
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            stored,
            "the stored file stays as it was"
        );
    }
    assert!(store_preference(false, &dir.join("absent.json"), true).is_err());
    assert!(!dir.join("absent.json").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn where_updates_are_supported_the_preference_is_unchanged() {
    let reply = preference_reply(true, false);
    assert_eq!(
        reply,
        serde_json::json!({"schema": SETTINGS_SCHEMA, "check_on_launch": false})
    );
    let dir = scratch("supported");
    let path = dir.join("config").join(SETTINGS_FILE);
    for value in [false, true] {
        let saved = store_preference(true, &path, value).unwrap();
        assert_eq!(saved["check_on_launch"], value);
        assert!(saved.get("supported").is_none());
        assert_eq!(read_check_on_launch(&path), value);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn failed_replacement_preserves_saved_opt_out_and_removes_temporary_file() {
    let dir = scratch("replace-failure");
    let path = dir.join(SETTINGS_FILE);
    store_preference(true, &path, false).unwrap();
    let original = std::fs::read(&path).unwrap();
    let error = write_preference_with(&path, b"replacement", |_, _| {
        Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
    })
    .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(!read_check_on_launch(&path));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn colliding_temporary_file_is_preserved_when_replacement_fails() {
    let dir = scratch("temporary-collision");
    let path = dir.join(SETTINGS_FILE);
    store_preference(true, &path, false).unwrap();
    let original = std::fs::read(&path).unwrap();
    let collision = dir.join(format!(
        ".{SETTINGS_FILE}.{}.{:x}.tmp",
        std::process::id(),
        7
    ));
    std::fs::write(&collision, b"pre-existing file").unwrap();
    let mut ids = [7, 8].into_iter();
    let error = write_preference_with_ids(
        &path,
        b"replacement",
        |_, _| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
        || ids.next().unwrap(),
    )
    .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(std::fs::read(&collision).unwrap(), b"pre-existing file");
    assert!(!dir
        .join(format!(
            ".{SETTINGS_FILE}.{}.{:x}.tmp",
            std::process::id(),
            8
        ))
        .exists());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("scut-update-pref-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn shellx_cut_home_moves_update_preferences_path() {
    const FIXTURE: &str = "CUT_UPDATE_PREF_HOME_FIXTURE";
    if let Some(root) = std::env::var_os(FIXTURE) {
        let root = PathBuf::from(root);
        let custom_home = root.join("custom-home");
        let default_config = root.join("default-config");
        let resolved = resolve_settings_path(|| Ok(default_config.clone())).unwrap();
        assert_eq!(resolved, custom_home.join(SETTINGS_FILE));
        let saved = store_preference(true, &resolved, false).unwrap();
        assert_eq!(saved["check_on_launch"], false);
        assert!(!read_check_on_launch(&resolved));
        assert!(!default_config.join(SETTINGS_FILE).exists());
        return;
    }

    let dir = scratch("cut-home");
    let custom_home = dir.join("custom-home");
    std::fs::create_dir_all(&custom_home).unwrap();
    let result = crate::spawn_gate::output(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "update_settings::tests::shellx_cut_home_moves_update_preferences_path",
            ])
            .env(FIXTURE, &dir)
            .env("SHELLX_CUT_HOME", &custom_home),
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn settings_path_falls_back_when_shellx_cut_home_is_unset_or_empty() {
    let default_dir = PathBuf::from("/default/app-config");
    assert_eq!(
        settings_path_with(None, || Ok(default_dir.clone())).unwrap(),
        default_dir.join(SETTINGS_FILE)
    );
    assert_eq!(
        settings_path_with(Some(std::ffi::OsStr::new("")), || Ok(default_dir.clone())).unwrap(),
        default_dir.join(SETTINGS_FILE)
    );
    assert_eq!(
        settings_path_with(Some(std::ffi::OsStr::new("/custom/cut-home")), || Err(
            "missing config".to_string()
        ))
        .unwrap(),
        PathBuf::from("/custom/cut-home").join(SETTINGS_FILE)
    );
    assert!(settings_path_with(None, || Err("missing config".to_string())).is_err());
}
