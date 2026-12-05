//! Private connection retained for exactly one contained Agent Chat turn.

use super::grant_channel::ChatGrantChannel;
use crate::connection::SessionLease;
use crate::state::AppState;
use cut_core::{error_codes, Actor, ActorKind, CutError};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

pub(crate) struct ChatTurnConnection {
    channel: ChatGrantChannel,
    _lease: SessionLease,
    config_path: PathBuf,
}

impl ChatTurnConnection {
    pub(crate) async fn begin(
        state: &AppState,
        workspace: &Path,
        cutd_exe: &str,
        proxy_addr: &str,
        proxy_actor: &str,
        turn_id: &str,
    ) -> Result<Self, CutError> {
        let actor = Actor {
            kind: ActorKind::Agent,
            name: turn_id.into(),
            via: "agent.chat".into(),
            request: None,
        };
        let lease = state.connections.issue_chat_grant(
            state.frame_project_generation.load(Ordering::Acquire),
            actor,
        )?;
        let channel = ChatGrantChannel::bind(workspace, lease.credential())
            .await
            .map_err(|reason| {
                CutError::new(
                    error_codes::IO,
                    "Agent Chat could not open its private connection",
                    reason,
                )
                .with_suggested_action("Start a new Agent Chat turn in Cut.")
            })?;
        let config_path = workspace.join("mcp.json");
        let config = super::mcp_config(cutd_exe, proxy_addr, proxy_actor, channel.locator());
        std::fs::write(
            &config_path,
            serde_json::to_vec(&config).unwrap_or_default(),
        )
        .map_err(|error| {
            CutError::new(error_codes::IO, "write mcp config", error.to_string())
                .with_suggested_action(
                "Check write access to Cut's temporary workspace, then retry the Agent Chat turn.",
            )
        })?;
        Ok(Self {
            channel,
            _lease: lease,
            config_path,
        })
    }

    pub(crate) fn locator(&self) -> &str {
        self.channel.locator()
    }

    pub(crate) fn config_path(&self) -> &Path {
        &self.config_path
    }
}
