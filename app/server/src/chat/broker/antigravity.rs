//! Antigravity CLI argument and workspace-MCP construction for Agent Chat.

use super::missing_required_help_tokens;

const REQUIRED_HELP_TOKENS: &[&str] = &[
    "--print",
    "--output-format",
    "--disable-slash-commands",
    "--sandbox",
    "--log-file",
    "--print-timeout",
    "--model",
    "--new-project",
    "--dangerously-skip-permissions",
];

/// Marker for a workspace-local plugin. Antigravity only discovers MCP
/// configuration from its global config or an enabled plugin; the disposable
/// plugin keeps Cut's MCP route scoped to this one isolated turn.
pub(crate) fn plugin_manifest() -> String {
    serde_json::to_string_pretty(&serde_json::json!({ "name": "shellx-cut" }))
        .expect("Antigravity plugin manifest is serializable")
}

/// Add only the live Cut MCP server to this turn's disposable workspace.
/// Antigravity keeps its normal login and settings; Cut neither copies
/// credentials nor rewrites global MCP configuration.
pub(crate) fn project_config(
    cutd_exe: &str,
    proxy_addr: &str,
    proxy_actor: &str,
    grant_channel: &str,
) -> String {
    let environment = serde_json::Map::from_iter([
        (
            "SHELLX_CUT_HOME".into(),
            serde_json::Value::String(crate::httpc::chat_discovery_home()),
        ),
        (
            "CUTD_PROXY_ADDR".into(),
            serde_json::Value::String(proxy_addr.into()),
        ),
        (
            "CUTD_PROXY_ACTOR".into(),
            serde_json::Value::String(proxy_actor.into()),
        ),
        (
            crate::chat::capabilities::RESTRICTED_MCP_MARKER.into(),
            serde_json::Value::String(
                crate::chat::capabilities::RESTRICTED_MCP_MARKER_VALUE.into(),
            ),
        ),
        (
            crate::chat::grant_channel::LOCATOR_ENV.into(),
            serde_json::Value::String(grant_channel.into()),
        ),
    ]);
    serde_json::to_string_pretty(&serde_json::json!({
        "mcpServers": {
            "cutd": {
                "command": cutd_exe,
                "args": ["mcp"],
                "env": environment,
            }
        }
    }))
    .expect("Antigravity MCP config is serializable")
}

/// Build one non-interactive turn. The prompt must be the final `--print`
/// argument under the current CLI contract, so dispatch substitutes it only
/// after all provider-independent prompt construction is complete.
pub(crate) fn args(workspace: &str, model: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "--new-project".into(),
        "--sandbox".into(),
        // Headless Antigravity cannot show MCP confirmations and otherwise
        // soft-denies every tool call. This broad provider flag is bounded by
        // the empty disposable workspace, native sandbox, prompt policy, and
        // the plugin's single server-side-filtered Cut MCP surface.
        "--dangerously-skip-permissions".into(),
        "--disable-slash-commands".into(),
        "--output-format".into(),
        "json".into(),
        "--print-timeout".into(),
        "10m0s".into(),
        "--log-file".into(),
        std::path::Path::new(workspace)
            .join("antigravity.log")
            .to_string_lossy()
            .into_owned(),
    ];
    if let Some(model) = model.filter(|model| !model.is_empty()) {
        args.push("--model".into());
        args.push(model.into());
    }
    args.push("--print".into());
    args.push("__PROMPT_TEXT__".into());
    args
}

pub(crate) fn verify_capability_contract(help: &str) -> Result<(), String> {
    let missing = missing_required_help_tokens(help, REQUIRED_HELP_TOKENS);
    if !missing.is_empty() {
        return Err(format!(
            "the installed Antigravity CLI does not advertise required native Agent Chat flags: {}",
            missing.join(", ")
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_uses_native_sandbox_and_prompt_is_last() {
        let args = args("/tmp/cut-chat", Some("Gemini 3.5 Flash"));
        assert!(args.contains(&"--sandbox".into()));
        assert!(args.contains(&"--new-project".into()));
        assert!(args.contains(&"--dangerously-skip-permissions".into()));
        assert!(args.contains(&"--disable-slash-commands".into()));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--output-format", "json"]));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--model", "Gemini 3.5 Flash"]));
        assert_eq!(&args[args.len() - 2..], ["--print", "__PROMPT_TEXT__"]);
    }

    #[test]
    fn workspace_config_contains_only_the_live_cut_mcp() {
        let manifest: serde_json::Value = serde_json::from_str(&plugin_manifest()).unwrap();
        assert_eq!(manifest["name"], "shellx-cut");
        let config = project_config(
            "C:\\Program Files\\ShellX Cut\\cutd.exe",
            "127.0.0.1:6161",
            "agent:test:agent.chat",
            "fixture-channel",
        );
        let value: serde_json::Value = serde_json::from_str(&config).unwrap();
        assert_eq!(value["mcpServers"].as_object().unwrap().len(), 1);
        assert_eq!(
            value["mcpServers"]["cutd"]["command"],
            "C:\\Program Files\\ShellX Cut\\cutd.exe"
        );
        assert_eq!(
            value["mcpServers"]["cutd"]["env"]["CUTD_PROXY_ACTOR"],
            "agent:test:agent.chat"
        );
    }

    #[test]
    fn capability_contract_is_help_based_and_rejects_drift() {
        let help = REQUIRED_HELP_TOKENS.join(" ");
        for version in ["", "Antigravity unknown", "current build"] {
            assert!(
                verify_capability_contract(&help).is_ok(),
                "version text must not gate a capable Antigravity CLI: {version:?}"
            );
        }
        for missing in REQUIRED_HELP_TOKENS {
            let incomplete = REQUIRED_HELP_TOKENS
                .iter()
                .copied()
                .filter(|token| token != missing)
                .collect::<Vec<_>>()
                .join(" ");
            let error = verify_capability_contract(&incomplete)
                .expect_err("each native Agent Chat flag must be mandatory");
            assert!(
                error.contains(missing),
                "missing flag must be named: {missing}"
            );
        }
        assert!(
            verify_capability_contract(&help.replacen("--model", "--model-v2", 1))
                .unwrap_err()
                .contains("--model")
        );
    }
}
