//! events.rs — the WS event stream types + bus (public verb contract "events").
//!
//! Role: typed events `{type: op_applied|job_progress|render_done|
//! receipt_ready|project_changed|ui_state|doctor_updated, ...}` fanned out to every connected WS client
//! (UI panels and remote agents subscribe to the same stream:
//! the UI sees live state because it is just another client).
//! Dependencies: tokio broadcast, serde, cut-core. Primary callers:
//! dispatch.rs (op_applied), jobs.rs (job_progress/render_done),
//! http.rs (WS handler), ui verbs (ui_state).

use cut_core::{OpRecord, RenderReceipt};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

/// Every message on GET /api/events. `type` is the serde tag, snake_case to
/// match the public contract event names exactly.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// An op was appended to the log (the review rail's live feed).
    OpApplied { op: OpRecord },
    /// Background job progress (transcribe/perception/render...), 0..=1.
    JobProgress {
        job_id: String,
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_name: Option<String>,
        progress: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        /// True only on the event that ENDS the job (done, failed, cancelled,
        /// superseded, interrupted). A reader decides "ended" from this (or the
        /// job's state), never from `progress`: an ended job keeps the progress
        /// it really reached, and 1.0 means finished work.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        terminal: bool,
    },
    /// A render job finished (success or failure; receipt follows on success).
    RenderDone {
        job_id: String,
        render_id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// A RenderReceipt (checks included) is ready (render-receipt contract evidence).
    /// Boxed: the receipt is far larger than every other variant, and an event
    /// is cloned for every subscriber. The wire form is unchanged.
    ReceiptReady { receipt: Box<RenderReceipt> },
    /// UI client state changed (panels/playhead/selection) — lets a remote
    /// agent mirror what the human sees.
    UiState { state: serde_json::Value },
    /// The active project changed through REST/CLI/MCP or the local UI. Visible
    /// clients must refresh even though create/open/close are workspace
    /// transitions rather than project-log operations.
    ProjectChanged {
        open: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// The export destination changed (a person chose or cleared a folder in the
    /// app, or an agent called `project.set_output_dir`). `status` carries the
    /// preference and usability fields; `project.get_output_dir` also resolves
    /// the open project's folder for display.
    OutputFolderChanged { status: serde_json::Value },
    /// The environment doctor report changed: a capability flipped —
    /// e.g. ffmpeg went missing→present after system.fetch_tool, or a refresh
    /// re-detected a judge CLI. The start wizard + status-bar environment chip
    /// re-render off this. Fired on startup scan, on refresh, and after a
    /// successful fetch_tool — but only when capabilities actually changed.
    DoctorUpdated { report: crate::doctor::DoctorReport },
    /// Project Chat conversation list or messages changed (live turn start, MCP
    /// op, completion, migration, or patch). Clients refresh `agent.chat_list` /
    /// `agent.chat_get`.
    ChatUpdated {
        conversation_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<String>,
    },
}

/// Broadcast bus: cheap clone, every WS connection subscribes. Buffer of 256
/// events; slow consumers miss old events (they resync via revisioned project.state).
#[derive(Debug, Clone)]
pub struct EventBus {
    tx: broadcast::Sender<Event>,
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(256);
        Self { tx }
    }

    /// Publish to all subscribers. Errors (no receivers) are fine — events
    /// are best-effort; the op-log is the durable record.
    pub fn publish(&self, event: Event) {
        let _ = self.tx.send(event);
    }

    /// New subscription for a WS connection.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}

/// Serialize one WS frame. Operation events carry a revision chain so clients
/// can detect a missed frame without treating best-effort broadcast delivery as
/// durable truth.
pub fn wire_event(event: &Event) -> serde_json::Value {
    match event {
        Event::OpApplied { op } => serde_json::json!({
            "type": "op_applied",
            "op": op,
            "revision": op.op_id,
            "from_revision": prior_revision(&op.op_id),
            "delta": {"kind": "op", "count": 1},
        }),
        _ => serde_json::to_value(event).unwrap_or_default(),
    }
}

/// A connection-local notice after its broadcast receiver fell behind. The
/// count is the number of skipped frames, not a count of affected jobs or ops.
pub fn wire_event_gap(missed_events: u64) -> serde_json::Value {
    serde_json::json!({"type": "event_gap", "missed_events": missed_events})
}

fn prior_revision(revision: &str) -> Option<String> {
    revision
        .strip_prefix("op_")?
        .parse::<u64>()
        .ok()?
        .checked_sub(1)
        .filter(|previous| *previous > 0)
        .map(|previous| cut_core::OpRecord::format_id(previous - 1))
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn overflow_notice_requires_clients_to_resync_durable_state() {
        let bus = EventBus::new();
        let mut slow = bus.subscribe();
        for index in 0..257 {
            bus.publish(Event::JobProgress {
                job_id: format!("job_{index}"),
                kind: "fixture".into(),
                display_name: None,
                progress: 1.0,
                message: None,
                terminal: true,
            });
        }
        let missed = match slow.recv().await {
            Err(broadcast::error::RecvError::Lagged(count)) => count,
            other => panic!("expected a lagged receiver, got {other:?}"),
        };
        assert_eq!(
            wire_event_gap(missed),
            serde_json::json!({"type":"event_gap","missed_events":1})
        );
        assert!(matches!(
            slow.recv().await,
            Ok(Event::JobProgress { terminal: true, .. })
        ));
    }

    #[tokio::test]
    async fn lagging_subscriber_recovers_all_terminal_job_outcomes_from_status_and_list() {
        use crate::{dispatch::dispatch, state::AppState};
        let state = AppState::new();
        let mut slow = state.events.subscribe();
        let success = state.jobs.create("fixture_success").job_id;
        let partial = state.jobs.create("fixture_partial").job_id;
        let failure = state.jobs.create("fixture_failure").job_id;
        let cancelled = state.jobs.create("fixture_cancelled").job_id;
        state
            .jobs
            .finish(&success, serde_json::json!({"path":"finished.mp4"}));
        state
            .jobs
            .finish_with_problems(&partial, serde_json::json!({"checks_failed":1}));
        state.jobs.fail(
            &failure,
            cut_core::CutError::new("fixture_failure", "failed", "fixture"),
        );
        state.jobs.cancel_by_user(&cancelled);
        for _ in 0..257 {
            state.events.publish(Event::UiState {
                state: serde_json::json!({}),
            });
        }
        let missed = match slow.recv().await {
            Err(broadcast::error::RecvError::Lagged(count)) => count,
            other => panic!("expected a missed terminal frame, got {other:?}"),
        };
        assert!(missed >= 4);
        assert_eq!(wire_event_gap(missed)["type"], "event_gap");

        let expected = [
            (&success, "done", "succeeded", "completed"),
            (&partial, "done", "partial", "checks_failed"),
            (&failure, "failed", "failed", "true_failure"),
            (&cancelled, "failed", "cancelled", "user_cancelled"),
        ];
        let listed = dispatch(
            &state,
            "jobs.list",
            serde_json::json!({}),
            cut_core::Actor::system(),
        )
        .await;
        assert!(listed.ok, "{:?}", listed.error);
        let jobs = listed.result.unwrap()["jobs"].as_array().unwrap().clone();
        for (id, status, outcome, reason) in expected {
            let reply = dispatch(
                &state,
                "jobs.status",
                serde_json::json!({"job_id":id}),
                cut_core::Actor::system(),
            )
            .await;
            assert!(reply.ok, "{:?}", reply.error);
            let current = reply.result.unwrap();
            assert_eq!(current["state"], status, "{id}");
            assert_eq!(current["outcome"], outcome, "{id}");
            assert_eq!(current["outcome_reason"], reason, "{id}");
            let row = jobs.iter().find(|row| row["job_id"] == *id).unwrap();
            assert_eq!(row["state"], current["state"], "{id}");
            assert_eq!(row["outcome"], current["outcome"], "{id}");
        }
    }

    #[test]
    fn op_frames_expose_a_revision_chain_for_gap_repair() {
        let op = OpRecord {
            op_id: "op_000002".into(),
            ts: "2026-08-08T00:00:00.000Z".into(),
            actor: cut_core::Actor::system(),
            verb: "edit.add_marker".into(),
            args: serde_json::json!({"at_ms": 100, "label": "sync"}),
            rationale: None,
            effects: vec![],
            inverse: None,
            status: cut_core::OpStatus::Applied,
        };

        let frame = wire_event(&Event::OpApplied { op });
        assert_eq!(frame["revision"], "op_000002");
        assert_eq!(frame["from_revision"], "op_000001");
        assert_eq!(frame["delta"], serde_json::json!({"kind":"op", "count":1}));
    }
}
