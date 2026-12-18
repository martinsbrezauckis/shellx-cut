//! Desktop-shell update-state service: quiet launch + periodic release checks,
//! surfaced to the engine-served UI instead of a startup modal.
//!
//! ROLE
//!   Replaces the original launch-only one-shot (which popped a native dialog
//!   the moment an update was found — a modal ambush). This service:
//!     * performs the automatic checks (at launch AND every 6 hours while the
//!       app stays open) when the persisted Settings preference allows them;
//!     * holds one honest snapshot `{status, version?, current, checked_at,
//!       error?, checking, installing, supported}`;
//!     * broadcasts every snapshot change as the `cut:update-state` Tauri
//!       event (the remote engine-served origin already holds
//!       `core:event:allow-listen`);
//!     * exposes three narrow commands to the validated engine origin via the
//!       `allow-update-state` permission: `get_update_state` (read),
//!       `update_check_now` (manual check — deliberately ignores the automatic
//!       preference so the Settings button still works when auto is off), and
//!       `update_install_now` (native confirm → download+install → restart —
//!       install authority never leaves the shell; the webview can only ask).
//!
//! WHY SHELL-SIDE
//!   The Cut UI is served by cutd on a remote loopback origin where Tauri 2
//!   denies plugin IPC, so the webview cannot drive tauri-plugin-updater
//!   itself. The whole updater flow therefore lives here; the UI only reads
//!   state and requests actions over the app-command bridge (lib/tauri.ts).
//!
//! PLATFORM RULE (update_install_mode.rs)
//!   Windows, macOS and a Linux AppImage update in the app: check, offer,
//!   download, verify twice, install in place, restart. A Linux DEB or RPM
//!   install belongs to the package manager: it checks the same feed and
//!   offers the same "vX is available" notice with the official release page
//!   (`mode: "link_only"`), and `update_install_now` refuses before any
//!   download. On Linux the AppImage install also checks the feed's minimum
//!   glibc first, and replaces the image file in one step (update_appimage.rs).
//!
//! SECURITY
//!   The updater plugin verifies the minisign signature against the configured
//!   updater public key before installing, the version comparator in lib.rs
//!   requires release URLs to be bound to the manifest version, and this
//!   service verifies a second signed version/platform/byte identity after
//!   download but before either native install path — all apply unchanged to
//!   every check this service performs.
//!   `SHELLX_CUT_UPDATE_FEED_URL` (point a test install at a
//!   staged latest.json) can move the FEED but cannot bypass either check, and
//!   downgrades are rejected by the `release.version > installed` comparator.
//!
//! Callers: lib.rs (setup wiring + invoke_handler). Deps: update_settings
//! (the persisted automatic-check preference), update_install_mode,
//! update_appimage, tauri-plugin-updater, tauri-plugin-dialog (install
//! confirmation).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::json;
use tauri::{Emitter, Manager};

use crate::update_install_mode::InstallMode;
#[cfg(desktop)]
use crate::update_retry::{verified_download_with_retry, AttemptFailure, VerifiedUpdate};

/// Periodic checks add at most four GitHub requests per day while Cut stays open.
pub(crate) const AUTO_CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// Tauri event carrying the snapshot JSON to the webview on every change.
pub(crate) const EVENT_NAME: &str = "cut:update-state";

/// QA/staging override: replace the release feed URL for THIS process only.
/// Package and artifact-identity signature verification, the version-bound URL
/// policy, and the no-downgrade comparator all still apply — this can point at
/// a staged feed, not around the trust chain. Release builds additionally
/// require an https URL (tauri-plugin-updater enforces the scheme).
pub(crate) const ENV_UPDATE_FEED_URL: &str = "SHELLX_CUT_UPDATE_FEED_URL";

/// JSON schema tag on every snapshot the bridge returns/broadcasts.
const SNAPSHOT_SCHEMA: &str = "shellx-cut/update-state/1";

// ─────────────────────────────────────────────────────────────────────────────
// Pure snapshot state machine (no Tauri types — unit-tested below).
// ─────────────────────────────────────────────────────────────────────────────

/// Result classification of one completed release-feed check.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CheckOutcome {
    /// A newer signed release exists; the payload is its version string.
    Available(String),
    /// The feed answered and the installed build is current.
    UpToDate,
    /// The check could not complete (network, feed shape, …) — honest text.
    Failed(String),
}

/// Lifecycle status of the update surface. Serialized lowercase into the
/// snapshot JSON (`idle | none | available | error | unsupported`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Status {
    /// No check has completed this session (auto off, or still starting).
    Idle,
    /// Last completed check: already on the latest release.
    UpToDate,
    /// Last completed check found a newer release (see `version`).
    Available,
    /// Last completed check failed and no earlier check had found an update.
    Error,
    /// The platform has no updater at all (not a desktop build).
    Unsupported,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Idle => "idle",
            Status::UpToDate => "none",
            Status::Available => "available",
            Status::Error => "error",
            Status::Unsupported => "unsupported",
        }
    }
}

/// The one honest record of the updater surface, shared verbatim with the UI.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Snapshot {
    pub(crate) status: Status,
    /// Newer release version — `Some` exactly while `status == Available`.
    pub(crate) version: Option<String>,
    /// Installed app version (constant per process).
    pub(crate) current: String,
    /// Unix ms of the last COMPLETED check (success or failure).
    pub(crate) checked_at: Option<u64>,
    /// Honest failure text of the most recent FAILED check (check or install).
    /// May coexist with `Available` — see `apply_outcome`.
    pub(crate) error: Option<String>,
    /// A check is in flight right now (UI shows progress, second checks are
    /// coalesced instead of stacking network requests).
    pub(crate) checking: bool,
    /// An install is in flight right now (topbar button shows "Installing…").
    pub(crate) installing: bool,
    /// False where no update check exists at all (not a desktop build).
    pub(crate) supported: bool,
    /// In-app install, or the notice + release page only (Linux DEB/RPM).
    pub(crate) mode: InstallMode,
}

impl Snapshot {
    pub(crate) fn new(current: String, supported: bool, mode: InstallMode) -> Self {
        Snapshot {
            status: if supported {
                Status::Idle
            } else {
                Status::Unsupported
            },
            version: None,
            current,
            checked_at: None,
            error: None,
            checking: false,
            installing: false,
            supported,
            mode,
        }
    }

    /// Fold one completed check into the snapshot.
    ///
    /// State-transition rules:
    ///   * `Available(v)` → status `available`, version recorded, error cleared;
    ///   * `UpToDate`     → status `none`, any previously offered version cleared
    ///     (a pulled release must not leave a stale button);
    ///   * `Failed(e)`    → error recorded; BUT if an earlier check already
    ///     found an update, status stays `available` (the release still
    ///     exists — a transient network failure must not hide the button).
    ///
    /// Every completed check stamps `checked_at`.
    pub(crate) fn apply_outcome(&mut self, outcome: CheckOutcome, now_ms: u64) {
        self.checked_at = Some(now_ms);
        self.checking = false;
        // A retry can continue only with the same confirmed offer. Never
        // publish the replacement version as already being installed.
        if !matches!(&outcome, CheckOutcome::Available(v) if Some(v) == self.version.as_ref()) {
            self.installing = false;
        }
        match outcome {
            CheckOutcome::Available(version) => {
                self.status = Status::Available;
                self.version = Some(version);
                self.error = None;
            }
            CheckOutcome::UpToDate => {
                self.status = Status::UpToDate;
                self.version = None;
                self.error = None;
            }
            CheckOutcome::Failed(message) => {
                self.error = Some(message);
                if self.status != Status::Available {
                    self.status = Status::Error;
                    self.version = None;
                }
            }
        }
    }

    /// The bridge/event payload. One serializer so command replies and event
    /// broadcasts can never drift apart.
    pub(crate) fn to_json(&self) -> serde_json::Value {
        json!({
            "schema": SNAPSHOT_SCHEMA,
            "status": self.status.as_str(),
            "version": self.version,
            "current": self.current,
            "checked_at": self.checked_at,
            "error": self.error.as_deref().map(safe_update_error),
            "checking": self.checking,
            "installing": self.installing,
            "supported": self.supported,
            "mode": self.mode.as_str(),
        })
    }
}

const IDENTITY_REJECTION_MESSAGE: &str = "The downloaded update did not match its signed release record, so nothing was installed. This can happen for a few minutes right after a new version is published.";

fn safe_update_error(message: &str) -> &str {
    match message {
        "Could not reach the update server."
        | "The update server answer could not be read."
        | "The update signature could not be checked."
        | "The update could not be checked for an unknown reason."
        | IDENTITY_REJECTION_MESSAGE => message,
        _ => "The update could not be checked for an unknown reason.",
    }
}

#[cfg(desktop)]
fn check_error_message(error: &tauri_plugin_updater::Error) -> &'static str {
    use tauri_plugin_updater::Error;
    match error {
        Error::Reqwest(_) | Error::Network(_) => "Could not reach the update server.",
        Error::Serialization(_)
        | Error::Semver(_)
        | Error::ReleaseNotFound
        | Error::TargetNotFound(_)
        | Error::TargetsNotFound(_) => "The update server answer could not be read.",
        Error::Minisign(_)
        | Error::Base64(_)
        | Error::SignatureUtf8(_)
        | Error::SignedVersionMismatch { .. }
        | Error::MissingSignedVersion => "The update signature could not be checked.",
        _ => "The update could not be checked for an unknown reason.",
    }
}

#[cfg(desktop)]
fn download_failure(
    error: tauri_plugin_updater::Error,
    version: &str,
    raw_json: &serde_json::Value,
    log: Option<&std::path::Path>,
) -> AttemptFailure<tauri_plugin_updater::Error> {
    // Tauri rejects a mismatched signed version before returning any bytes
    // for Cut's identity check. Use the same refusal and fresh-offer retry.
    if matches!(
        error,
        tauri_plugin_updater::Error::SignedVersionMismatch { .. }
    ) {
        crate::update_artifact::write_identity_failure(
            log,
            version,
            tauri_plugin_updater::target().as_deref(),
            raw_json,
            None,
            crate::update_artifact::IdentityCheck::VersionMismatch,
        );
        return AttemptFailure::Identity;
    }
    eprintln!("[shellx-cut] updater: {}", download_error_sentence(&error));
    AttemptFailure::Download(error)
}

/// The sentence shown when the update download fails. It is chosen by Cut and
/// never carries the updater's own error text (which can hold a URL or a
/// library message): a bad signature, a tampered file and a broken connection
/// each get one fixed sentence, and nothing has been installed in any case.
#[cfg(desktop)]
fn download_error_sentence(error: &tauri_plugin_updater::Error) -> &'static str {
    use tauri_plugin_updater::Error;
    match error {
        Error::Minisign(_) | Error::Base64(_) | Error::SignatureUtf8(_) => {
            "The downloaded file does not match its signature. Nothing was installed."
        }
        Error::Reqwest(_) | Error::Network(_) => {
            "The download from the update server did not finish. Nothing was installed."
        }
        _ => "The download could not be completed. Nothing was installed.",
    }
}

/// Gate for the AUTOMATIC checks (launch + every 6 h). The manual
/// `update_check_now` command deliberately does NOT consult this: turning the
/// Settings toggle off stops all automatic network activity while the
/// About-panel button keeps working on explicit user request.
pub(crate) fn should_auto_check(preference_enabled: bool) -> bool {
    preference_enabled
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ─────────────────────────────────────────────────────────────────────────────
// Tauri service around the pure core.
// ─────────────────────────────────────────────────────────────────────────────

/// Managed state: the live snapshot plus (on updater platforms) the pending
/// `Update` handle from the most recent successful check, so "Install now"
/// installs exactly the release the user was shown.
#[derive(Default)]
struct AgentCheckGate {
    in_flight: bool,
    completed: Option<Instant>,
}

impl AgentCheckGate {
    fn reserve(&mut self, now: Instant) -> Result<(), Option<Duration>> {
        if self.in_flight {
            return Err(None);
        }
        if let Some(completed) = self.completed {
            let remaining =
                Duration::from_secs(60).saturating_sub(now.saturating_duration_since(completed));
            if !remaining.is_zero() {
                return Err(Some(remaining));
            }
        }
        self.in_flight = true;
        Ok(())
    }
    fn finish(&mut self, completed: bool, now: Instant) {
        self.in_flight = false;
        if completed {
            self.completed = Some(now);
        }
    }
}

pub(crate) struct UpdateService {
    snapshot: Mutex<Snapshot>,
    agent_check: Mutex<AgentCheckGate>,
    #[cfg(desktop)]
    pending: Mutex<Option<tauri_plugin_updater::Update>>,
    #[cfg(desktop)]
    operation: tokio::sync::Mutex<()>,
}

/// True where the installed app reads the release feed (every desktop build;
/// whether it may also install is [`InstallMode`]).
pub(crate) const PLATFORM_SUPPORTED: bool = cfg!(desktop);

impl UpdateService {
    pub(crate) fn new(current_version: String) -> Self {
        UpdateService {
            snapshot: Mutex::new(Snapshot::new(
                current_version,
                PLATFORM_SUPPORTED,
                crate::update_install_mode::detect(),
            )),
            agent_check: Mutex::new(AgentCheckGate::default()),
            #[cfg(desktop)]
            pending: Mutex::new(None),
            #[cfg(desktop)]
            operation: tokio::sync::Mutex::new(()),
        }
    }

    fn snapshot_json(&self) -> serde_json::Value {
        self.snapshot.lock().unwrap().to_json()
    }

    pub(crate) fn installing(&self) -> bool {
        self.snapshot.lock().map_or(true, |s| s.installing)
    }

    /// Broadcast every transition after releasing the snapshot lock.
    fn update_and_broadcast(&self, app: &tauri::AppHandle, f: impl FnOnce(&mut Snapshot)) {
        let payload = {
            let mut snap = self.snapshot.lock().unwrap();
            f(&mut snap);
            snap.to_json()
        };
        // A failed emit (no window yet / shutting down) is benign — the UI
        // re-reads via get_update_state on mount.
        let _ = app.emit(EVENT_NAME, payload);
    }
}

/// Read the live update snapshot. Safe from the validated engine origin
/// (read-only; part of the `allow-update-state` permission).
#[tauri::command]
pub(crate) fn get_update_state(state: tauri::State<'_, UpdateService>) -> serde_json::Value {
    state.snapshot_json()
}

/// Manual "Check for updates" (Settings > About). Runs regardless of the
/// automatic-check preference — an explicit user request is its own consent.
/// Returns the post-check snapshot so the caller gets honest feedback even if
/// the broadcast event races the reply.
#[tauri::command]
pub(crate) async fn update_check_now(
    app: tauri::AppHandle,
    agent: Option<bool>,
) -> Result<serde_json::Value, String> {
    if agent.unwrap_or(false) {
        let state = app.state::<UpdateService>();
        let reservation = state.agent_check.lock().unwrap().reserve(Instant::now());
        if let Err(remaining) = reservation {
            let mut result = state.snapshot_json();
            result["agent_check_performed"] = json!(false);
            result["next_check_after"] =
                json!(remaining.map(|d| now_ms().saturating_add(d.as_millis() as u64)));
            return Ok(result);
        }
        #[cfg(desktop)]
        let (snapshot, completed) = perform_check(&app).await;
        #[cfg(not(desktop))]
        let snapshot = state.snapshot.lock().unwrap().clone();
        #[cfg(not(desktop))]
        let completed = false;
        state
            .agent_check
            .lock()
            .unwrap()
            .finish(completed, Instant::now());
        let mut result = snapshot.to_json();
        result["agent_check_performed"] = json!(completed);
        result["next_check_after"] = json!(completed.then(|| now_ms().saturating_add(60_000)));
        return Ok(result);
    }
    #[cfg(desktop)]
    {
        Ok(perform_check(&app).await.0.to_json())
    }
    #[cfg(not(desktop))]
    {
        // A target without the updater: no network, honest state.
        let state = app.state::<UpdateService>();
        Ok(state.snapshot_json())
    }
}

/// Install the pending update: native confirm dialog → signature-verified
/// download+install → restart. Returns `{ok:false, cancelled:true}` when the
/// user declines, `{ok:false, error}` on failure (also recorded in the
/// snapshot), and never returns on success (the app restarts).
#[tauri::command]
pub(crate) async fn update_install_now(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    #[cfg(desktop)]
    {
        install_pending(&app).await
    }
    #[cfg(not(desktop))]
    {
        let _ = &app;
        Err("This build has no updater.".into())
    }
}

/// The automatic check driver, spawned once from setup (every desktop build;
/// a Linux DEB/RPM install checks too, it only never installs).
/// Preference-gated launch check, then a 6-hour loop that RE-READS the
/// preference each tick — so turning the Settings toggle off stops all
/// automatic checks immediately (not just from the next launch), and turning
/// it back on resumes them at the next tick. The manual command never routes
/// through here.
#[cfg(desktop)]
pub(crate) async fn run_automatic_checks(app: tauri::AppHandle) {
    if should_auto_check(crate::update_settings::check_on_launch(&app)) {
        perform_check(&app).await;
    } else {
        eprintln!("[shellx-cut] launch update check disabled in Settings");
    }
    loop {
        tokio::time::sleep(AUTO_CHECK_INTERVAL).await;
        if should_auto_check(crate::update_settings::check_on_launch(&app)) {
            perform_check(&app).await;
        } else {
            eprintln!("[shellx-cut] periodic update check disabled in Settings — skipped");
        }
    }
}

/// Build the updater (honoring the QA feed override) — kept separate so both
/// the checker and a future flow construct it identically.
#[cfg(desktop)]
fn build_updater(app: &tauri::AppHandle) -> Result<tauri_plugin_updater::Updater, String> {
    use tauri_plugin_updater::UpdaterExt;
    let mut builder = app.updater_builder();
    if let Ok(feed) = std::env::var(ENV_UPDATE_FEED_URL) {
        if !feed.is_empty() {
            let url: tauri::Url = feed
                .parse()
                .map_err(|e| format!("{ENV_UPDATE_FEED_URL} is not a valid URL: {e}"))?;
            eprintln!(
                "[shellx-cut] updater: using staged release feed {url} ({ENV_UPDATE_FEED_URL})"
            );
            builder = builder
                .endpoints(vec![url])
                .map_err(|e| format!("{ENV_UPDATE_FEED_URL} rejected: {e}"))?;
        }
    }
    builder
        .build()
        .map_err(|e| format!("updater unavailable: {e}"))
}

/// One release-feed check: coalesces concurrent callers, stores the pending
/// `Update` handle on success, folds the outcome into the snapshot, and
/// broadcasts every transition. Returns the post-check snapshot.
#[cfg(desktop)]
async fn perform_check(app: &tauri::AppHandle) -> (Snapshot, bool) {
    let state = app.state::<UpdateService>();
    let Ok(_check) = state.operation.try_lock() else {
        return (state.snapshot.lock().unwrap().clone(), false);
    };
    (check_feed(app, &state).await, true)
}

/// The caller holds the updater operation lock, so the pending handle and the
/// snapshot cannot be replaced by a concurrent background or manual check.
#[cfg(desktop)]
async fn check_feed(app: &tauri::AppHandle, state: &UpdateService) -> Snapshot {
    state.update_and_broadcast(app, |snap| snap.checking = true);

    let outcome = match build_updater(app) {
        Ok(updater) => match updater.check().await {
            Ok(Some(update)) => {
                let version = update.version.clone();
                *state.pending.lock().unwrap() = Some(update);
                CheckOutcome::Available(version)
            }
            Ok(None) => {
                *state.pending.lock().unwrap() = None;
                CheckOutcome::UpToDate
            }
            Err(e) => {
                eprintln!("[shellx-cut] updater: {e}");
                CheckOutcome::Failed(check_error_message(&e).into())
            }
        },
        Err(reason) => {
            eprintln!("[shellx-cut] updater: {reason}");
            CheckOutcome::Failed("The update could not be checked for an unknown reason.".into())
        }
    };
    if let CheckOutcome::Failed(reason) = &outcome {
        eprintln!("[shellx-cut] updater: {reason}");
    }

    let now = now_ms();
    let mut result = None;
    state.update_and_broadcast(app, |snap| {
        snap.apply_outcome(outcome, now);
        result = Some(snap.clone());
    });
    result.expect("update_and_broadcast runs the closure")
}

/// Discard the previous offer and run a network check using the normal updater.
#[cfg(desktop)]
async fn fresh_offer(
    app: &tauri::AppHandle,
    state: &UpdateService,
) -> Option<tauri_plugin_updater::Update> {
    state.pending.lock().unwrap().take();
    check_feed(app, state).await;
    state.pending.lock().unwrap().clone()
}

/// Native confirm, authenticate the update, install and restart.
#[cfg(desktop)]
async fn install_pending(app: &tauri::AppHandle) -> Result<serde_json::Value, String> {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

    let state = app.state::<UpdateService>();
    let mode = state.snapshot.lock().unwrap().mode;
    // A package-manager install must never download or install anything.
    if let Some(refusal) = install_refusal(mode) {
        return Ok(refusal);
    }
    let Ok(_install) = state.operation.try_lock() else {
        return Ok(json!({ "ok": false, "error": "an update operation is already running" }));
    };
    // Use the offer connected to the button. If there is no cached handle,
    // find an offer before showing the native version confirmation.
    let pending = state.pending.lock().unwrap().clone();
    let update = match pending {
        Some(update) => update,
        None => {
            let snap = check_feed(app, &state).await;
            let pending = state.pending.lock().unwrap().clone();
            let Some(update) = pending else {
                return Ok(json!({
                    "ok": false,
                    "error": snap.error.unwrap_or_else(|| "no update is available to install".into()),
                }));
            };
            update
        }
    };

    let version = update.version.clone();
    let current = update.current_version.clone();
    // Linux AppImage: the feed may need a newer C library than this computer
    // has. Nothing is downloaded then.
    #[cfg(target_os = "linux")]
    if let Some(message) = appimage_system_refusal(&update) {
        eprintln!("[shellx-cut] updater: {message}");
        state.update_and_broadcast(app, |snap| snap.error = Some(message.clone()));
        return Ok(json!({ "ok": false, "error": message }));
    }
    // Native confirm on user request — "Install & restart" ⇒ proceed.
    let install = app
        .dialog()
        .message(format!(
            "ShellX Cut {version} is available (you're on {current}).\n\nInstall it now? The app will restart."
        ))
        .title("Update available")
        .buttons(MessageDialogButtons::OkCancelCustom(
            install_button_label(cfg!(windows)),
            "Later".into(),
        ))
        .blocking_show();
    if !install {
        return Ok(json!({ "ok": false, "cancelled": true }));
    }
    // The update stops the engine (Windows, before the installer) or restarts
    // the app: running work is stopped only when the person says so.
    if crate::close_guard::update_question(app)
        .is_some_and(|q| !crate::close_guard::confirm_update(app, q))
    {
        return Ok(json!({ "ok": false, "cancelled": true, "reason": "work is running" }));
    }

    let mut pending = Some(update);
    let broadcast = |change: fn(&mut Snapshot)| state.update_and_broadcast(app, change);
    broadcast(start_install);
    let verified = loop {
        let verified = verified_download_with_retry(
            &version,
            pending.take(),
            |update: &tauri_plugin_updater::Update| &update.version,
            || fresh_offer(app, state.inner()),
            |update| async move {
                #[cfg(target_os = "linux")]
                if let Some(message) = appimage_system_refusal(&update) {
                    return Err(AttemptFailure::System(message));
                }

                // Tauri authenticates the package. Cut binds those same bytes to
                // the signed release identity before the installer can see them.
                let bytes = match update.download(|_chunk, _total| {}, || {}).await {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        return Err(download_failure(
                            error,
                            &update.version,
                            &update.raw_json,
                            crate::desktop_engine_log_path().as_deref(),
                        ));
                    }
                };
                crate::update_artifact::verify(&update, &bytes)
                    .map_err(|_| AttemptFailure::Identity)?;
                Ok(VerifiedUpdate { update, bytes })
            },
        )
        .await;
        match verified {
            Ok(Some(verified)) => break verified,
            Ok(None) => {
                // The refresh replaced or removed the offer, or could not read
                // the feed. Keep the state published by that check.
                return Ok(json!({ "ok": false, "cancelled": true }));
            }
            Err(AttemptFailure::Download(error)) => {
                let message = format!(
                    "Update to {version} could not be downloaded. {}",
                    download_error_sentence(&error)
                );
                return Ok(install_error(app, &state, message));
            }
            #[cfg(target_os = "linux")]
            Err(AttemptFailure::System(message)) => {
                state.update_and_broadcast(app, |snap| {
                    snap.installing = false;
                    snap.error = Some(message.clone());
                });
                return Ok(json!({ "ok": false, "error": message }));
            }
            Err(AttemptFailure::Identity) => {
                state.pending.lock().unwrap().take();
                let retry = ask_during_install(fresh_identity_snapshot_error, broadcast, || {
                    app.dialog()
                        .message(IDENTITY_REJECTION_MESSAGE)
                        .title("Update not installed")
                        .kind(tauri_plugin_dialog::MessageDialogKind::Warning)
                        .buttons(MessageDialogButtons::OkCancelCustom(
                            "Retry".into(),
                            "Not now".into(),
                        ))
                        .blocking_show()
                });
                if !retry {
                    // The native dialog already presented this error and the person
                    // chose Not now. Keep the editor snapshot and suppress its toast.
                    return Ok(
                        json!({ "ok": false, "cancelled": true, "error": IDENTITY_REJECTION_MESSAGE }),
                    );
                }
                // Only a new explicit Retry click reaches another round. The
                // confirmed version is retained and pending is empty.
            }
        }
    };
    let Some(VerifiedUpdate {
        update: verified_update,
        bytes,
    }) = verified.authorize_install(|| {
        let Some(question) = crate::close_guard::update_question(app) else {
            return true;
        };
        ask_during_install(pause_install, broadcast, || {
            crate::close_guard::confirm_update(app, question)
        })
    })
    else {
        return Ok(json!({ "ok": false, "cancelled": true, "reason": "work is running" }));
    };
    #[cfg(not(target_os = "linux"))]
    let update = verified_update;
    #[cfg(target_os = "linux")]
    drop(verified_update);

    #[cfg(windows)]
    let engine_was_stopped = match crate::update_handoff::stop_owned_engine_for_update(app) {
        Ok(stopped) => stopped,
        Err(e) => {
            let message = format!("Update to {version} was not started: {e}");
            eprintln!("[shellx-cut] updater: {message}");
            state.update_and_broadcast(app, |snap| {
                snap.installing = false;
                snap.error = Some(message.clone());
            });
            let _ = app
                .dialog()
                .message(&message)
                .title("Close ShellX Cut before updating")
                .blocking_show();
            return Ok(json!({ "ok": false, "error": message }));
        }
    };
    #[cfg(not(windows))]
    let engine_was_stopped = false;

    // Linux AppImage: Cut puts the verified image in place itself, in one step
    // (update_appimage.rs says why). Windows and macOS use the updater plugin.
    #[cfg(target_os = "linux")]
    let installed = crate::update_appimage::replace_running_image(&bytes);
    #[cfg(not(target_os = "linux"))]
    let installed = update.install(bytes);

    if let Err(e) = installed {
        eprintln!("[shellx-cut] updater: update to {version} could not be installed: {e}");
        let message = install_failure_sentence(&version, &e);
        state.update_and_broadcast(app, |snap| {
            snap.installing = false;
            // Status stays `available` — the release is still real; only this
            // install attempt failed, and the UI shows the honest error.
            snap.error = Some(message.clone());
        });
        let _ = app
            .dialog()
            .message(&message)
            .title("Update failed")
            .blocking_show();
        // A verified Windows payload can still fail before NSIS takes over
        // (for example while unpacking). If we already quiesced our engine,
        // relaunch the still-installed version so the editor does not remain
        // open in a misleading half-alive state.
        if engine_was_stopped {
            app.restart();
        }
        return Ok(json!({ "ok": false, "error": message }));
    }
    // Linux AppImage: the new image is in place. Stop this shell's engine (it
    // runs from the old image's mount) and keep the restart from inheriting the
    // old mount's keep-alive descriptor, so the old image is released.
    #[cfg(target_os = "linux")]
    {
        crate::update_handoff::stop_owned_engine_best_effort(app);
        let changed = crate::update_appimage::stop_descriptor_inheritance();
        eprintln!("[shellx-cut] updater: {changed} inherited descriptors closed for the restart");
    }
    // Installed — relaunch into the new version. On Windows successful
    // `install` starts NSIS and exits the current process before reaching this
    // line; elsewhere this triggers the restart. Never returns on success.
    // Linux: Tauri restarts `APPIMAGE` (the replaced file) after the exit event,
    // which also releases the single-instance name; the image's AppRun drops
    // what still points into the old mount (scripts/lib/appimage-host-stack.sh).
    app.restart();
}

#[cfg(desktop)]
fn start_install(snap: &mut Snapshot) {
    snap.installing = true;
    snap.error = None;
}

#[cfg(desktop)]
fn pause_install(snap: &mut Snapshot) {
    snap.installing = false;
}

/// The command stays pending while the native question blocks, but the
/// install does not. Leave the paused snapshot visible on decline.
#[cfg(desktop)]
fn ask_during_install(
    pause: fn(&mut Snapshot),
    mut broadcast: impl FnMut(fn(&mut Snapshot)),
    ask: impl FnOnce() -> bool,
) -> bool {
    broadcast(pause);
    if !ask() {
        return false;
    }
    broadcast(start_install);
    true
}

#[cfg(desktop)]
fn fresh_identity_snapshot_error(snap: &mut Snapshot) {
    snap.installing = false;
    snap.error = Some(IDENTITY_REJECTION_MESSAGE.into());
}

#[cfg(desktop)]
fn install_error(
    app: &tauri::AppHandle,
    state: &UpdateService,
    message: String,
) -> serde_json::Value {
    use tauri_plugin_dialog::DialogExt;

    state.update_and_broadcast(app, |snap| {
        snap.installing = false;
        snap.error = Some(message.clone());
    });
    let _ = app
        .dialog()
        .message(&message)
        .title("Update failed")
        .blocking_show();
    json!({ "ok": false, "error": message })
}

/// The sentence for an install that failed. On Linux the old image is still whole
/// and the person is told so; the detail goes to the log only.
#[cfg(desktop)]
fn install_failure_sentence(version: &str, error: &impl std::fmt::Display) -> String {
    if cfg!(target_os = "linux") {
        format!(
            "Update to {version} could not be installed. Your installed version was not changed."
        )
    } else {
        format!("Update to {version} could not be installed: {error}")
    }
}

/// The fixed sentence a link-only install answers with (shown by the UI).
pub(crate) const LINK_ONLY_REFUSAL: &str = "This ShellX Cut was installed by your package manager, so it does not update itself. Open the release page and install the new deb or rpm package.";

/// `Some(reply)` when this installation may not install updates itself.
fn install_refusal(mode: InstallMode) -> Option<serde_json::Value> {
    (mode == InstallMode::LinkOnly)
        .then(|| json!({ "ok": false, "link_only": true, "error": LINK_ONLY_REFUSAL }))
}

/// The plain refusal when this computer's glibc is older than the AppImage
/// needs, or the feed's minimum cannot be read. `None`: go ahead.
#[cfg(target_os = "linux")]
fn appimage_system_refusal(update: &tauri_plugin_updater::Update) -> Option<String> {
    let platform = tauri_plugin_updater::target()?;
    let current = crate::update_appimage::running_glibc();
    appimage_system_sentence(
        &update.version,
        crate::update_appimage::glibc_too_old(&update.raw_json, &platform, current.as_deref()),
        current.as_deref(),
    )
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn appimage_system_sentence(
    version: &str,
    check: Result<Option<String>, ()>,
    current: Option<&str>,
) -> Option<String> {
    match check {
        Ok(None) => None,
        Ok(Some(minimum)) => Some(format!(
            "ShellX Cut {version} needs a newer Linux system (glibc {minimum} or newer; this computer has {}). Nothing was downloaded.",
            current.unwrap_or("an older one")
        )),
        Err(()) => Some(format!(
            "The update to {version} names a system requirement ShellX Cut cannot read. Nothing was downloaded."
        )),
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Tests for the pure state machine.
// ─────────────────────────────────────────────────────────────────────────────

/// The confirm button of the update question. Windows draws a custom button
/// label as a task-dialog label, where a single `&` marks the next letter as the
/// keyboard shortcut and is not shown (the button read "Install  restart"); `&&`
/// shows one `&`. Other systems show the label as written. The dialog plugin
/// compares the button pressed with this same text, so the escape needs no undoing.
fn install_button_label(windows: bool) -> String {
    if windows {
        "Install && restart".into()
    } else {
        "Install & restart".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The person reads "Install & restart" on every system: Windows needs the
    /// ampersand doubled in its button text, the others show it as written.
    #[test]
    fn the_install_button_label_shows_one_ampersand_per_system() {
        assert_eq!(install_button_label(false), "Install & restart");
        assert_eq!(install_button_label(true), "Install && restart");
        // What a task dialog draws: "&&" is one "&", a lone "&" is dropped as a shortcut mark.
        let drawn = |label: &str| {
            label
                .replace("&&", "\u{0}")
                .replace('&', "")
                .replace('\u{0}', "&")
        };
        assert_eq!(drawn(&install_button_label(true)), "Install & restart");
        assert_eq!(drawn("Install & restart"), "Install  restart");
    }

    #[test]
    fn snapshot_never_publishes_untrusted_error_details() {
        let mut snap = fresh();
        snap.apply_outcome(
            CheckOutcome::Failed("https://example.invalid/?token=PRIVATE_MARKER".into()),
            1000,
        );
        assert!(!snap.to_json().to_string().contains("PRIVATE_MARKER"));
    }

    #[test]
    fn agent_checks_wait_sixty_seconds_after_completion() {
        let mut gate = AgentCheckGate::default();
        let start = Instant::now();
        assert_eq!(gate.reserve(start), Ok(()));
        assert_eq!(gate.reserve(start), Err(None));
        gate.finish(true, start);
        assert_eq!(
            gate.reserve(start + Duration::from_secs(59)),
            Err(Some(Duration::from_secs(1)))
        );
        assert_eq!(gate.reserve(start + Duration::from_secs(60)), Ok(()));
    }

    #[cfg(desktop)]
    #[test]
    fn signed_version_mismatch_rechecks_once_then_refuses_without_installable_bytes() {
        use std::future::ready;
        const OFFER: &str = "0.6.207";
        let dir = crate::engine_log::test_folder("signed-version");
        let path = dir.join("engine.log");
        let mut checks = 0;
        let mut downloads = 0;
        let result = tauri::async_runtime::block_on(verified_download_with_retry(
            OFFER,
            Some(OFFER),
            |version| version,
            || {
                checks += 1;
                ready(Some(OFFER))
            },
            |version| {
                downloads += 1;
                ready(Err(download_failure(
                    tauri_plugin_updater::Error::SignedVersionMismatch {
                        signed: "PRIVATE_MARKER".into(),
                        announced: OFFER.into(),
                    },
                    version,
                    &serde_json::Value::Null,
                    Some(&path),
                )))
            },
        ));
        let log = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert!(matches!(result, Err(AttemptFailure::Identity)));
        assert_eq!((checks, downloads), (1, 2));
        assert_eq!(log.matches("field=version check=mismatch").count(), 2);
        assert_eq!(log.matches("actual_sha256=unavailable").count(), 2);
        assert!(!log.contains("PRIVATE_MARKER"));
    }

    #[cfg(desktop)]
    #[test]
    fn other_download_errors_do_not_start_an_identity_retry() {
        use tauri_plugin_updater::Error;
        for error in [
            Error::Network("offline".into()),
            Error::SignatureUtf8("invalid".into()),
            Error::MissingSignedVersion,
        ] {
            assert!(matches!(
                download_failure(error, "0.6.207", &serde_json::Value::Null, None),
                AttemptFailure::Download(_)
            ));
        }
    }

    #[cfg(desktop)]
    #[test]
    fn a_failed_download_says_a_fixed_sentence_without_the_updater_text() {
        // Same arm as `Error::Minisign` (a tampered file); building that variant needs a
        // minisign-verify error value, so the test builds the simpler sibling variant.
        let tampered = tauri_plugin_updater::Error::SignatureUtf8("PRIVATE_MARKER".into());
        assert_eq!(
            download_error_sentence(&tampered),
            "The downloaded file does not match its signature. Nothing was installed."
        );
        let network = tauri_plugin_updater::Error::Network(
            "https://example.invalid/?token=PRIVATE_MARKER".into(),
        );
        let sentence = download_error_sentence(&network);
        assert!(!sentence.contains("PRIVATE_MARKER") && !sentence.contains("example.invalid"));
        assert!(sentence.ends_with("Nothing was installed."));
    }

    #[cfg(desktop)]
    #[test]
    fn updater_errors_are_classified_without_their_details() {
        let error = tauri_plugin_updater::Error::Network(
            "https://example.invalid/?token=PRIVATE_MARKER".into(),
        );
        assert_eq!(
            check_error_message(&error),
            "Could not reach the update server."
        );
        assert_eq!(
            check_error_message(&tauri_plugin_updater::Error::ReleaseNotFound),
            "The update server answer could not be read."
        );
        assert_eq!(
            check_error_message(&tauri_plugin_updater::Error::SignatureUtf8(
                "PRIVATE_MARKER".into()
            )),
            "The update signature could not be checked."
        );
    }

    fn fresh() -> Snapshot {
        Snapshot::new("0.6.105".into(), true, InstallMode::InApp)
    }

    /// Every desktop build reads the release feed now, Linux included; the
    /// snapshot says whether this installation installs in the app or only
    /// links to the release page (Linux DEB/RPM).
    #[test]
    fn every_desktop_build_reads_the_feed_and_says_how_it_installs() {
        const _: () = assert!(PLATFORM_SUPPORTED, "Linux desktop builds read the feed too");
        assert_eq!(fresh().to_json()["mode"], "in_app");
        let link_only = Snapshot::new("0.6.105".into(), true, InstallMode::LinkOnly);
        assert_eq!(link_only.status, Status::Idle);
        assert_eq!(link_only.to_json()["mode"], "link_only");
        assert_eq!(link_only.to_json()["supported"], true);
    }

    #[test]
    fn a_link_only_install_is_refused_before_any_download() {
        let reply = install_refusal(InstallMode::LinkOnly).expect("refused");
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["link_only"], true);
        assert_eq!(reply["error"], LINK_ONLY_REFUSAL);
        assert!(LINK_ONLY_REFUSAL.contains("package manager"));
        assert!(install_refusal(InstallMode::InApp).is_none());
    }

    #[test]
    fn an_older_linux_system_is_told_plainly_and_nothing_downloads() {
        assert_eq!(
            appimage_system_sentence("0.6.205", Ok(None), Some("2.43")),
            None
        );
        assert_eq!(
            appimage_system_sentence("0.6.205", Ok(Some("2.39".into())), Some("2.35")).as_deref(),
            Some("ShellX Cut 0.6.205 needs a newer Linux system (glibc 2.39 or newer; this computer has 2.35). Nothing was downloaded.")
        );
        assert_eq!(
            appimage_system_sentence("0.6.205", Err(()), Some("2.43")).as_deref(),
            Some("The update to 0.6.205 names a system requirement ShellX Cut cannot read. Nothing was downloaded.")
        );
    }

    #[test]
    fn a_found_update_becomes_available_with_version_and_timestamp() {
        let mut snap = fresh();
        assert_eq!(snap.status, Status::Idle);
        snap.apply_outcome(CheckOutcome::Available("0.7.0".into()), 1_000);
        assert_eq!(snap.status, Status::Available);
        assert_eq!(snap.version.as_deref(), Some("0.7.0"));
        assert_eq!(snap.checked_at, Some(1_000));
        assert_eq!(snap.error, None);
    }

    #[test]
    fn up_to_date_reports_none_and_clears_a_previously_offered_version() {
        let mut snap = fresh();
        snap.apply_outcome(CheckOutcome::Available("0.7.0".into()), 1_000);
        // Release pulled between checks → the button must disappear.
        snap.apply_outcome(CheckOutcome::UpToDate, 2_000);
        assert_eq!(snap.status, Status::UpToDate);
        assert_eq!(snap.version, None);
        assert_eq!(snap.checked_at, Some(2_000));
    }

    #[test]
    fn a_failed_first_check_is_an_honest_error_state() {
        let mut snap = fresh();
        snap.apply_outcome(
            CheckOutcome::Failed("update check failed: dns".into()),
            1_000,
        );
        assert_eq!(snap.status, Status::Error);
        assert_eq!(snap.version, None);
        assert_eq!(snap.error.as_deref(), Some("update check failed: dns"));
        assert_eq!(snap.checked_at, Some(1_000));
    }

    #[test]
    fn a_transient_failure_never_hides_an_already_found_update() {
        let mut snap = fresh();
        snap.apply_outcome(CheckOutcome::Available("0.7.0".into()), 1_000);
        snap.apply_outcome(
            CheckOutcome::Failed("update check failed: offline".into()),
            2_000,
        );
        // The release still exists — keep the button, surface the error too.
        assert_eq!(snap.status, Status::Available);
        assert_eq!(snap.version.as_deref(), Some("0.7.0"));
        assert_eq!(snap.error.as_deref(), Some("update check failed: offline"));
        assert_eq!(snap.checked_at, Some(2_000));
    }

    #[test]
    fn a_successful_check_clears_a_previous_error() {
        let mut snap = fresh();
        snap.apply_outcome(CheckOutcome::Failed("boom".into()), 1_000);
        snap.apply_outcome(CheckOutcome::UpToDate, 2_000);
        assert_eq!(snap.status, Status::UpToDate);
        assert_eq!(snap.error, None);
    }

    #[test]
    fn every_completed_check_finishes_the_in_flight_flag() {
        let mut snap = fresh();
        snap.checking = true;
        snap.apply_outcome(CheckOutcome::UpToDate, 1_000);
        assert!(!snap.checking);
    }

    #[test]
    fn the_preference_gates_automatic_checks_only() {
        // Automatic path: OFF means no launch and no periodic check.
        assert!(!should_auto_check(false));
        assert!(should_auto_check(true));
        // The manual command does not call should_auto_check at all — asserted
        // structurally by the disclosure contract test (update_check_now has
        // no check_on_launch read).
    }

    #[test]
    fn the_periodic_cadence_is_six_hours() {
        assert_eq!(AUTO_CHECK_INTERVAL, Duration::from_secs(21_600));
    }

    #[test]
    fn an_unsupported_platform_snapshot_is_honest_and_inert() {
        let snap = Snapshot::new("0.6.105".into(), false, InstallMode::InApp);
        assert_eq!(snap.status, Status::Unsupported);
        let v = snap.to_json();
        assert_eq!(v["status"], "unsupported");
        assert_eq!(v["supported"], false);
        assert_eq!(v["current"], "0.6.105");
    }

    #[test]
    fn the_snapshot_json_carries_the_full_bridge_contract() {
        let mut snap = fresh();
        snap.apply_outcome(CheckOutcome::Available("0.7.0".into()), 42);
        let v = snap.to_json();
        assert_eq!(v["schema"], "shellx-cut/update-state/1");
        assert_eq!(v["status"], "available");
        assert_eq!(v["version"], "0.7.0");
        assert_eq!(v["current"], "0.6.105");
        assert_eq!(v["checked_at"], 42);
        assert_eq!(v["error"], serde_json::Value::Null);
        assert_eq!(v["checking"], false);
        assert_eq!(v["installing"], false);
        assert_eq!(v["supported"], true);
        assert_eq!(v["mode"], "in_app");
    }
}
