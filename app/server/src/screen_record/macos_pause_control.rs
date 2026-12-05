//! Public command bridge for the macOS pause-safe capture owner.
//!
//! A request remains pending until the native owner has sealed the matching
//! journal transition.  The map contains no paths or native identifiers and is
//! removed with the capture backend, so a later capture can never inherit a
//! stale control channel.

use crate::dispatch::parse_args;
use cut_core::{error_codes, CutError, VerbResult};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const ACK_TIMEOUT: Duration = Duration::from_secs(35);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PauseAction {
    Pause,
    Resume,
}

impl PauseAction {
    fn name(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Resume => "resume",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PauseReceipt {
    action: PauseAction,
    state: &'static str,
    logical_media_time_ms: u64,
}

impl PauseReceipt {
    pub(super) fn paused(logical_media_time_ms: u64) -> Self {
        Self {
            action: PauseAction::Pause,
            state: "paused",
            logical_media_time_ms,
        }
    }

    pub(super) fn resumed(logical_media_time_ms: u64) -> Self {
        Self {
            action: PauseAction::Resume,
            state: "recording",
            logical_media_time_ms,
        }
    }
}

pub(super) struct PauseRequest {
    action: PauseAction,
    response: SyncSender<Result<PauseReceipt, String>>,
    pending: Arc<AtomicBool>,
    state: Arc<Mutex<&'static str>>,
}

impl PauseRequest {
    pub(super) fn action(&self) -> PauseAction {
        self.action
    }

    pub(super) fn complete(self, result: Result<PauseReceipt, String>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Ok(receipt) = &result {
                *state = receipt.state;
            }
            self.pending.store(false, Ordering::Release);
        }
        let _ = self.response.send(result);
    }
}

struct ControlSlot {
    sender: mpsc::Sender<PauseRequest>,
    pending: Arc<AtomicBool>,
    state: Arc<Mutex<&'static str>>,
}

static ACTIVE_CONTROLS: OnceLock<Mutex<HashMap<String, Arc<ControlSlot>>>> = OnceLock::new();

fn controls() -> &'static Mutex<HashMap<String, Arc<ControlSlot>>> {
    ACTIVE_CONTROLS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn status(capture_id: &str) -> Option<Value> {
    let slot = controls()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(capture_id)
        .cloned()?;
    let observed = slot.state.lock().unwrap_or_else(|error| error.into_inner());
    let state = *observed;
    let state = if slot.pending.load(Ordering::Acquire) {
        if state == "paused" {
            "resuming"
        } else {
            "pausing"
        }
    } else {
        state
    };
    Some(json!({ "enabled": true, "state": state, "reason": null }))
}

/// The capture backend owns this registration for its complete native lifetime.
/// Dropping it makes later public commands fail closed rather than target a
/// completed journal.
pub(super) struct PauseControlRegistration {
    capture_id: String,
    slot: Arc<ControlSlot>,
    receiver: Mutex<Receiver<PauseRequest>>,
}

pub(super) fn register(capture_id: &str) -> Result<PauseControlRegistration, CutError> {
    let (sender, receiver) = mpsc::channel();
    let slot = Arc::new(ControlSlot {
        sender,
        pending: Arc::new(AtomicBool::new(false)),
        state: Arc::new(Mutex::new("recording")),
    });
    let mut active = controls()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if active.contains_key(capture_id) {
        return Err(CutError::new(
            error_codes::CONFLICT,
            format!("pause controls already exist for recording {capture_id}"),
            "this recording already has pause controls",
        )
        .with_suggested_action(
            "Report this recording id and message to support before starting another recording.",
        ));
    }
    active.insert(capture_id.to_owned(), slot.clone());
    Ok(PauseControlRegistration {
        capture_id: capture_id.to_owned(),
        slot,
        receiver: Mutex::new(receiver),
    })
}

impl PauseControlRegistration {
    pub(super) fn next_request(&self) -> Option<PauseRequest> {
        self.receiver
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .try_recv()
            .ok()
    }

    pub(super) fn reject_queued(&self, reason: &str) {
        while let Some(request) = self.next_request() {
            request.complete(Err(reason.to_owned()));
        }
    }
}

impl Drop for PauseControlRegistration {
    fn drop(&mut self) {
        let mut active = controls()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if active
            .get(&self.capture_id)
            .is_some_and(|current| Arc::ptr_eq(current, &self.slot))
        {
            active.remove(&self.capture_id);
        }
    }
}

pub(super) async fn pause_handler(args: Value) -> Result<VerbResult, CutError> {
    handle(args, PauseAction::Pause).await
}

pub(super) async fn resume_handler(args: Value) -> Result<VerbResult, CutError> {
    handle(args, PauseAction::Resume).await
}

async fn handle(args: Value, action: PauseAction) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Args {
        capture_id: String,
    }

    let args: Args = parse_args(args)?;
    super::recovery::validate_capture_id(&args.capture_id)?;
    if !cfg!(target_os = "macos") {
        return Err(platform_unavailable());
    }
    let capture_id = args.capture_id.clone();
    let receipt = tokio::task::spawn_blocking(move || request(&capture_id, action))
        .await
        .map_err(|_| {
            CutError::new(
                error_codes::IO,
                "Pause or Resume failed",
                "The recording could not change pause state.",
            )
            .with_suggested_action("Call screen_record.status for this recording before choosing Pause or Resume again.")
        })??;
    Ok(VerbResult::ok(json!({
        "capture_id": args.capture_id,
        "action": receipt.action.name(),
        "saved": true,
        "state": receipt.state,
        "logical_media_time_ms": receipt.logical_media_time_ms,
    })))
}

fn request(capture_id: &str, action: PauseAction) -> Result<PauseReceipt, CutError> {
    let slot = controls()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(capture_id)
        .cloned()
        .ok_or_else(|| {
            CutError::new(
                error_codes::CONFLICT,
                "Pause controls are not active for this capture",
                "this recording is no longer running with Pause and Resume enabled",
            )
            .with_suggested_action("Call screen_record.active to find the current recording and check its pause controls.")
        })?;
    if slot
        .pending
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "A pause transition is already awaiting durable acknowledgement",
            "an earlier Pause or Resume request has not finished",
        ).with_suggested_action("Wait for the current screen_record.pause or screen_record.resume reply before sending another."));
    }
    let (response, receipt) = mpsc::sync_channel(1);
    let request = PauseRequest {
        action,
        response,
        pending: slot.pending.clone(),
        state: slot.state.clone(),
    };
    if slot.sender.send(request).is_err() {
        slot.pending.store(false, Ordering::Release);
        return Err(CutError::new(
            error_codes::CONFLICT,
            "Pause controls are no longer active for this capture",
            "the recording ended before the requested transition could begin",
        )
        .with_suggested_action(
            "Call screen_record.active to check whether the recording is still running.",
        ));
    }
    match receipt.recv_timeout(ACK_TIMEOUT) {
        Ok(Ok(receipt)) => Ok(receipt),
        Ok(Err(reason)) => Err(CutError::new(
            error_codes::CONFLICT,
            "Pause or Resume could not be confirmed",
            reason,
        ).with_suggested_action("Call screen_record.status to check the recording's current pause state before trying again.")),
        Err(mpsc::RecvTimeoutError::Timeout) => Err(CutError::new(
            error_codes::CONFLICT,
            "Pause or Resume has not finished yet",
            "the recording is still resolving the requested change",
        ).with_suggested_action("Wait and call screen_record.status to check the recording's pause state.")),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(CutError::new(
            error_codes::CONFLICT,
            "Pause controls ended before the change was confirmed",
            "the recording ended or its pause controls stopped before the change finished",
        ).with_suggested_action("Call screen_record.active and screen_record.pending to check the recording.")),
    }
}

fn platform_unavailable() -> CutError {
    CutError::new(
        error_codes::NOT_FOUND,
        "Pause and resume are available only on macOS",
        "this platform does not offer Pause and Resume for recording",
    )
    .with_suggested_action("Record without Pause and Resume, or use a supported macOS computer.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_removes_the_exact_control_on_drop() {
        let capture_id = "cap_pause_control_test";
        let registration = register(capture_id).unwrap();
        assert!(controls().lock().unwrap().contains_key(capture_id));
        drop(registration);
        assert!(!controls().lock().unwrap().contains_key(capture_id));
    }

    #[test]
    fn duplicate_registration_cannot_replace_the_live_owner() {
        let capture_id = "cap_pause_control_conflict_test";
        let registration = register(capture_id).unwrap();
        let error = match register(capture_id) {
            Ok(_) => panic!("duplicate pause control registration unexpectedly succeeded"),
            Err(error) => error,
        };
        assert_eq!(error.code, error_codes::CONFLICT);
        let installed = controls().lock().unwrap().get(capture_id).cloned().unwrap();
        assert!(Arc::ptr_eq(&installed, &registration.slot));
    }

    #[test]
    fn one_request_stays_pending_until_a_durable_receipt() {
        let capture_id = "cap_pause_pending_test";
        let registration = register(capture_id).unwrap();
        assert_eq!(status(capture_id).unwrap()["state"], "recording");
        let sender = std::thread::spawn(move || request(capture_id, PauseAction::Pause));
        let request = loop {
            if let Some(request) = registration.next_request() {
                break request;
            }
            std::thread::yield_now();
        };
        assert_eq!(request.action(), PauseAction::Pause);
        assert_eq!(status(capture_id).unwrap()["state"], "pausing");
        request.complete(Ok(PauseReceipt::paused(42)));
        let receipt = sender.join().unwrap().unwrap();
        assert_eq!(receipt.logical_media_time_ms, 42);
        assert_eq!(receipt.state, "paused");
        assert_eq!(status(capture_id).unwrap()["state"], "paused");
        drop(registration);
        assert!(status(capture_id).is_none());
    }

    #[test]
    fn failed_transition_preserves_the_last_sealed_state() {
        let capture_id = "cap_pause_status_failed";
        let registration = register(capture_id).unwrap();
        for (action, result, expected) in [
            (PauseAction::Pause, Ok(PauseReceipt::paused(42)), "paused"),
            (PauseAction::Resume, Err("not sealed".to_owned()), "paused"),
            (
                PauseAction::Resume,
                Ok(PauseReceipt::resumed(42)),
                "recording",
            ),
        ] {
            registration.slot.pending.store(true, Ordering::Release);
            let (response, receipt) = mpsc::sync_channel(1);
            PauseRequest {
                action,
                response,
                pending: registration.slot.pending.clone(),
                state: registration.slot.state.clone(),
            }
            .complete(result);
            let _ = receipt.recv_timeout(Duration::from_secs(1)).unwrap();
            assert_eq!(status(capture_id).unwrap()["state"], expected);
        }
    }
}
