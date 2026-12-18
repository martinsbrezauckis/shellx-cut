//! Exact provider selection and child policy for isolated Cut turns.

use crate::chat::broker::{
    isolated_grok_environment_for_provider, native_environment, sanitized_environment_for_provider,
    LaunchEnvironment,
};
use crate::gen::ProviderChildCommand;
use cut_core::{error_codes, CutError};
use std::path::Path;

pub(super) fn log_generation_detail(provider: &str, detail: &str) {
    let bounded: String = detail.chars().take(4096).collect();
    tracing::warn!(provider, detail = %crate::chat::redact::redact_secrets(&bounded), "generation provider detail");
}

/// Resolve a generation provider before any ordinary discovery can hide a bad
/// provider context behind an "absent CLI" result.
pub(super) fn generation_provider(
    provider: &str,
    executable: &str,
) -> Result<ProviderChildCommand, CutError> {
    crate::gen::provider_child_command(provider, executable).map_err(|reason| {
        log_generation_detail(provider, &reason);
        CutError::new(
            error_codes::INVALID_ARGS,
            format!("{provider} is not available in this session. Choose an available provider and try again."),
            "the selected provider is unavailable in this session",
        )
        .with_suggested_action(
            "Choose an available provider and try again.",
        )
    })
}

/// Build the narrowly scoped policy after provider admission and before either
/// the capability probe or the actual Agent Chat turn.
pub(super) fn launch_environment(
    agent: &str,
    provider_child: &ProviderChildCommand,
    workspace: &Path,
    proxy_addr: &str,
    proxy_actor: &str,
) -> Result<LaunchEnvironment, String> {
    let environment = match agent {
        "claude" => sanitized_environment_for_provider(
            provider_child.admitted_environment(),
            proxy_addr,
            proxy_actor,
        )?,
        "codex" | "antigravity" => native_environment(proxy_addr, proxy_actor),
        "grok" => isolated_grok_environment_for_provider(
            provider_child.admitted_environment(),
            workspace,
            proxy_addr,
            proxy_actor,
        )?,
        _ => return Err(format!("agent '{agent}' has no launch environment")),
    };
    if provider_child.admitted_environment().is_some() {
        environment.with_owned_temporary_directory(&workspace.join("tmp"))
    } else {
        Ok(environment)
    }
}

pub(super) fn generation_provider_refusal(provider: &str, installed: bool) -> CutError {
    let (name, login) = match provider {
        "codex" => ("Codex", "codex login"),
        "grok" => ("Grok", "grok login"),
        "antigravity" => ("Antigravity", "agy"),
        _ => ("The provider", "the provider's sign-in command"),
    };
    let action = if installed {
        format!("Run `{login}` in a terminal to sign in, or choose a ready provider.")
    } else {
        format!("Install {name} and sign in, or choose a ready provider.")
    };
    let fact = if installed {
        format!("{name} is installed but not signed in on this computer.")
    } else {
        format!("{name} is not installed on this computer.")
    };
    CutError::new("generation_failed", format!("{fact} {action}"), fact)
        .with_suggested_action(action)
}

pub(super) async fn generation_provider_refusal_with_ready(
    state: &crate::state::AppState,
    provider: &str,
    kind: &str,
    installed: bool,
) -> CutError {
    let mut error = generation_provider_refusal(provider, installed);
    let Some(report) = state.doctor_cache.peek().await else {
        return error;
    };
    let ready: Vec<&str> = [
        ("codex", "Codex"),
        ("grok", "Grok"),
        ("antigravity", "Antigravity"),
    ]
    .into_iter()
    .filter(|(id, _)| *id != provider && crate::gen::supports_kind(id, kind))
    .filter(|(id, _)| {
        report
            .cards
            .iter()
            .any(|card| card.id == format!("judge.{id}") && card.details["chat"]["ready"] == true)
    })
    .map(|(_, name)| name)
    .collect();
    if !ready.is_empty() {
        let sentence = format!("Ready at the last check: {}.", ready.join(", "));
        error.message.push(' ');
        error.message.push_str(&sentence);
        if let Some(action) = error.suggested_action.as_mut() {
            action.push(' ');
            action.push_str(&sentence);
        }
    }
    error
}

pub(super) fn generation_no_picture(provider: &str) -> CutError {
    let name = match provider {
        "codex" => "Codex",
        "grok" => "Grok",
        "antigravity" => "Antigravity",
        _ => "The provider",
    };
    let message =
        format!("{name} did not create the requested media. Try again or choose another provider.");
    CutError::new(
        "generation_failed",
        message,
        "the provider did not create the requested media",
    )
    .with_suggested_action("Try again or choose another provider.")
}
