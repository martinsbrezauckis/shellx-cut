//! Schema-derived least-privilege policy for a contained `agent.chat` turn.
//!
//! `--allowedTools mcp__cutd__*` limits Claude to this server, not to a safe
//! subset of Cut verbs. Schema behavior metadata is total and enforced by
//! `mcp.rs` at discovery and invocation; unknown generated tools are denied.

use crate::registry::VerbSpec;
use cut_core::AgentChatCapability;

/// Discovery marker forwarded to Cut's MCP child for an Agent Chat turn. It is
/// not authority: the server authenticates the separate restricted turn grant
/// before dispatch, and a forged marker cannot create that grant.
pub const RESTRICTED_MCP_MARKER: &str = "SHELLX_CUT_AGENT_CONTAINED";
pub const RESTRICTED_MCP_MARKER_VALUE: &str = "1";

pub fn capability(spec: &VerbSpec) -> AgentChatCapability {
    spec.behavior.agent_chat
}

pub fn allows(spec: &VerbSpec) -> bool {
    matches!(
        capability(spec),
        AgentChatCapability::Inspect | AgentChatCapability::Edit
    )
}

/// Any part of a Chat launch context makes the MCP child take the private
/// route. Missing or malformed companions then fail when grant delivery is
/// attempted; they can never select a later external credential route.
/// These hints are forgeable and grant no authority by themselves.
pub fn restricted_mcp_environment(
    marker_present: bool,
    actor: Option<&str>,
    locator_present: bool,
) -> bool {
    marker_present
        || locator_present
        || actor.is_some_and(|actor| actor.starts_with("agent:") && actor.ends_with(":agent.chat"))
}

pub fn active_broker_environment() -> bool {
    let marker_present = std::env::var_os(RESTRICTED_MCP_MARKER).is_some();
    let actor = std::env::var("CUTD_PROXY_ACTOR").ok();
    let locator_present = std::env::var_os(crate::chat::grant_channel::LOCATOR_ENV).is_some();
    restricted_mcp_environment(marker_present, actor.as_deref(), locator_present)
}

pub fn denied_message(verb: &str) -> String {
    format!(
        "agent.chat capability policy denied '{verb}': only inspection of the open project and reversible in-project edits are available"
    )
}

#[cfg(test)]
#[path = "capabilities_tests.rs"]
mod tests;
