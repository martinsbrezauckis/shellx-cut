use super::*;
use serde_json::{json, Map, Value};
use std::io::Write;
use tempfile::NamedTempFile;

fn native_path(name: &str) -> String {
    test_fixture_root()
        .join(name)
        .to_string_lossy()
        .into_owned()
}

fn program_path() -> String {
    #[cfg(windows)]
    return native_path("provider.exe");
    #[cfg(not(windows))]
    native_path("provider")
}

fn entrypoint_path() -> String {
    native_path("provider-entrypoint.mjs")
}

fn canonical_and_effective_environment(home: &str) -> (Value, Value) {
    let mut canonical_environment = Map::new();
    canonical_environment.insert("home".into(), json!(home));
    let mut environment = Map::new();
    environment.insert("HOME".into(), json!(home));
    environment.insert("PATH".into(), json!(native_path("provider-bin")));
    #[cfg(windows)]
    {
        let app_data = native_path("app-data");
        let local_app_data = native_path("local-app-data");
        canonical_environment.insert("userProfile".into(), json!(home));
        canonical_environment.insert("appData".into(), json!(app_data));
        canonical_environment.insert("localAppData".into(), json!(local_app_data));
        environment.insert("USERPROFILE".into(), json!(home));
        environment.insert("APPDATA".into(), json!(app_data));
        environment.insert("LOCALAPPDATA".into(), json!(local_app_data));
        environment.insert("SystemRoot".into(), json!(native_path("windows")));
    }
    (
        Value::Object(canonical_environment),
        Value::Object(environment),
    )
}

fn fixture_user_identity() -> &'static str {
    #[cfg(windows)]
    return "S-1-5-21-1000-1000-1000-1000";
    #[cfg(not(windows))]
    "uid:1000"
}

fn entry(id: &str, provider: &str) -> Value {
    let home = native_path(&format!("home-{id}"));
    let (canonical_environment, effective_environment) = canonical_and_effective_environment(&home);
    json!({
        "admission": {
            "schema": "release-runner.provider-runtime/v1",
            "resourceLease": format!("provider-login:test:{provider}"),
            "enrollment": {
                "id": id,
                "provider": provider,
                "userIdentity": fixture_user_identity(),
                "executable": { "path": program_path(), "sha256": "a".repeat(64) },
                "entrypoint": { "path": entrypoint_path(), "sha256": "b".repeat(64) },
                "runtimeCode": [],
                "canonicalEnvironment": canonical_environment
            }
        },
        "effectiveEnvironment": effective_environment
    })
}

fn v1(provider: &str) -> Value {
    let entry = entry(provider, provider);
    json!({
        "schema": "release-runner.provider-runtime/v1",
        "admission": entry["admission"].clone(),
        "effectiveEnvironment": entry["effectiveEnvironment"].clone()
    })
}

fn context_file(document: &Value) -> NamedTempFile {
    let mut file = NamedTempFile::new_in(test_fixture_root()).unwrap();
    file.write_all(&serde_json::to_vec(document).unwrap())
        .unwrap();
    file.flush().unwrap();
    file
}

#[test]
fn unset_context_allows_the_ordinary_product_route_but_empty_is_refused() {
    assert_eq!(
        provider_launches_from_environment_value(None).unwrap(),
        None
    );
    assert_eq!(CONTEXT_ENV, "RELEASE_RUNNER_PROVIDER_CONTEXT");
    let reason = provider_launches_from_environment_value(Some(OsString::new())).unwrap_err();
    assert!(reason.contains("empty"));
    assert!(!reason.contains(CONTEXT_ENV));
}

#[test]
fn v1_returns_the_explicit_prefix_and_only_curated_environment() {
    let document = v1("claude");
    let file = context_file(&document);
    let launches = provider_launches_from_context_path(file.path()).unwrap();
    assert_eq!(launches.keys().collect::<Vec<_>>(), vec!["claude"]);
    let launch = launches.get("claude").unwrap();

    assert_eq!(launch.executable, PathBuf::from(program_path()));
    assert_eq!(launch.entrypoint, Some(PathBuf::from(entrypoint_path())));
    assert_eq!(
        launch.environment.get("HOME").map(String::as_str),
        document["effectiveEnvironment"]["HOME"].as_str()
    );
    assert!(launch
        .environment
        .keys()
        .all(|key| ALLOWED_ENVIRONMENT_KEYS.contains(&key.as_str())));

    let mut without_entrypoint = document;
    without_entrypoint["admission"]["enrollment"]["entrypoint"] = Value::Null;
    assert_eq!(
        selected_from_context_path(context_file(&without_entrypoint).path(), "claude")
            .unwrap()
            .entrypoint,
        None
    );
}

#[test]
fn v2_requires_an_exact_unique_logical_provider() {
    let document = json!({
        "schema": "release-runner.provider-runtime/v2",
        "providers": [entry("claude", "claude"), entry("grok", "grok")]
    });
    let file = context_file(&document);
    let launches = provider_launches_from_context_path(file.path()).unwrap();
    assert_eq!(launches.keys().collect::<Vec<_>>(), vec!["claude", "grok"]);
    let expected_claude: BTreeMap<String, String> =
        serde_json::from_value(document["providers"][0]["effectiveEnvironment"].clone()).unwrap();
    let expected_grok: BTreeMap<String, String> =
        serde_json::from_value(document["providers"][1]["effectiveEnvironment"].clone()).unwrap();
    assert_eq!(launches["claude"].environment, expected_claude);
    assert_eq!(launches["grok"].environment, expected_grok);
    assert_ne!(launches["claude"].environment, launches["grok"].environment);
    assert_eq!(
        selected_from_context_path(file.path(), "grok")
            .unwrap()
            .executable,
        PathBuf::from(program_path())
    );
    assert!(selected_from_context_path(file.path(), "codex").is_err());

    let duplicate = json!({
        "schema": V2_SCHEMA,
        "providers": [entry("claude", "claude"), entry("grok", "claude")]
    });
    assert!(selected_from_context_path(context_file(&duplicate).path(), "claude").is_err());
}

#[test]
fn codex_account_home_reaches_only_the_admitted_codex_child() {
    let mut document = json!({
        "schema": V2_SCHEMA,
        "providers": [entry("claude", "claude"), entry("codex-second", "codex")]
    });
    let home = PathBuf::from(
        document["providers"][1]["admission"]["enrollment"]["canonicalEnvironment"]["home"]
            .as_str()
            .unwrap(),
    );
    let account = home.join(".codex-second");
    document["providers"][1]["admission"]["enrollment"]["codexAccountHome"] = json!(account);
    document["providers"][1]["effectiveEnvironment"]["CODEX_HOME"] = json!(account);

    let launches = provider_launches_from_context_path(context_file(&document).path()).unwrap();
    assert!(!launches["claude"].environment.contains_key("CODEX_HOME"));
    assert_eq!(
        launches["codex"]
            .environment
            .get("CODEX_HOME")
            .map(String::as_str),
        account.to_str()
    );
    assert_eq!(
        launches["codex"]
            .environment
            .get("HOME")
            .map(String::as_str),
        home.to_str()
    );

    // Studio's native second-account help job emits a v1 context when
    // only Codex is selected; the same typed field must work there too.
    let mut single = document["providers"][1].clone();
    single["schema"] = json!(V1_SCHEMA);
    assert_eq!(
        selected_from_context_path(context_file(&single).path(), "codex")
            .unwrap()
            .environment
            .get("CODEX_HOME")
            .map(String::as_str),
        account.to_str()
    );

    let mut wrong_environment = document.clone();
    wrong_environment["providers"][1]["effectiveEnvironment"]["CODEX_HOME"] = json!(home);
    assert!(provider_launches_from_context_path(context_file(&wrong_environment).path()).is_err());
    let mut leaked_to_claude = document.clone();
    leaked_to_claude["providers"][0]["effectiveEnvironment"]["CODEX_HOME"] = json!(account);
    assert!(provider_launches_from_context_path(context_file(&leaked_to_claude).path()).is_err());
    let mut outside_home = document.clone();
    outside_home["providers"][1]["admission"]["enrollment"]["codexAccountHome"] =
        json!(native_path("foreign-account"));
    outside_home["providers"][1]["effectiveEnvironment"]["CODEX_HOME"] =
        json!(native_path("foreign-account"));
    assert!(provider_launches_from_context_path(context_file(&outside_home).path()).is_err());
    let mut missing_environment = document;
    missing_environment["providers"][1]["effectiveEnvironment"]
        .as_object_mut()
        .unwrap()
        .remove("CODEX_HOME");
    assert!(
        provider_launches_from_context_path(context_file(&missing_environment).path()).is_err()
    );
}

#[test]
fn rejects_untrusted_environment_keys_and_shell_programs() {
    let mut injected_environment = v1("claude");
    injected_environment["effectiveEnvironment"]
        .as_object_mut()
        .unwrap()
        .insert("UNTRUSTED".into(), json!("value"));
    assert!(
        selected_from_context_path(context_file(&injected_environment).path(), "claude").is_err()
    );

    let mut shell_program = v1("claude");
    #[cfg(windows)]
    let shell_path = r"C:\\Windows\\System32\\cmd.exe";
    #[cfg(unix)]
    let shell_path = "/bin/sh";
    shell_program["admission"]["enrollment"]["executable"]["path"] = json!(shell_path);
    assert!(selected_from_context_path(context_file(&shell_program).path(), "claude").is_err());
}

#[test]
fn admits_default_windows_batch_command_only_as_the_selected_executable() {
    for name in ["claude.cmd", "grok.bat"] {
        let pin = CodePin {
            path: PathBuf::from(native_path(name)),
            sha256: "a".repeat(64),
        };
        assert!(validate_code_pin(&pin, true, true).is_ok());
        assert!(validate_code_pin(&pin, true, false).is_err());
        assert!(validate_code_pin(&pin, false, false).is_err());
    }
    for name in ["cmd.exe", "powershell.exe", "provider.ps1"] {
        let pin = CodePin {
            path: PathBuf::from(native_path(name)),
            sha256: "a".repeat(64),
        };
        assert!(validate_code_pin(&pin, true, true).is_err());
    }
}

#[test]
fn omitted_runtime_code_defaults_to_an_empty_list() {
    let mut omitted_runtime_code = v1("claude");
    omitted_runtime_code["admission"]["enrollment"]
        .as_object_mut()
        .unwrap()
        .remove("runtimeCode");
    assert!(
        selected_from_context_path(context_file(&omitted_runtime_code).path(), "claude").is_ok()
    );
}

#[test]
fn rejects_a_context_larger_than_the_contract_limit() {
    let mut file = NamedTempFile::new_in(test_fixture_root()).unwrap();
    file.write_all(&vec![b' '; MAX_CONTEXT_BYTES as usize + 1])
        .unwrap();
    file.flush().unwrap();
    assert!(selected_from_context_path(file.path(), "claude").is_err());
}

#[test]
fn synthetic_windows_environment_requires_all_windows_locators() {
    let home = PathBuf::from(native_path("windows-home"));
    let canonical = CanonicalEnvironment {
        home: home.clone(),
        user_profile: Some(home.clone()),
        app_data: Some(PathBuf::from(native_path("windows-app-data"))),
        local_app_data: Some(PathBuf::from(native_path("windows-local-app-data"))),
        xdg_config_home: None,
        xdg_data_home: None,
        xdg_cache_home: None,
    };
    let mut environment = BTreeMap::from([
        ("HOME".into(), home.to_string_lossy().into_owned()),
        (
            "USERPROFILE".into(),
            canonical
                .user_profile
                .as_ref()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        ),
        (
            "APPDATA".into(),
            canonical
                .app_data
                .as_ref()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        ),
        (
            "LOCALAPPDATA".into(),
            canonical
                .local_app_data
                .as_ref()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        ),
        ("SystemRoot".into(), native_path("windows-system-root")),
        ("PATH".into(), native_path("windows-system32")),
    ]);
    assert!(validate_effective_environment_for_platform(&environment, &canonical, true).is_ok());
    environment.remove("SystemRoot");
    assert!(validate_effective_environment_for_platform(&environment, &canonical, true).is_err());
}
