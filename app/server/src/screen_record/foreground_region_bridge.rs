//! Child-only request handling shared by the AppKit and Win32 foreground pickers.
//! Only the native target conversion differs. Ordinary public Start consumes the ticket.

#[cfg(target_os = "macos")]
#[path = "macos_region_bridge.rs"]
mod native;
#[cfg(windows)]
#[path = "windows_region_bridge.rs"]
mod native;

// Exercise the shared handler with Unix requests in Linux tests. There is no
// native picker there and the production Linux server never installs this route.
#[cfg(all(test, target_os = "linux"))]
mod native {
    use super::{bridge_refused, CutError, WireRegionSelection};
    use crate::screen_record::region_selection::RegionSelectionValue;

    pub(super) fn selection_value(
        _: WireRegionSelection,
    ) -> Result<RegionSelectionValue, CutError> {
        Err(bridge_refused())
    }
}

use super::foreground_region_selection::{self, BeginContext};
use super::region_selection::NativeRegionCrop;
use super::region_target::RegionRect;
#[cfg(windows)]
use super::windows_region_parent::current_parent_pid;
use crate::state::AppState;
use axum::body::{to_bytes, Body};
use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::post;
use axum::{Json, Router};
use cut_core::{error_codes, CutError, VerbResult};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const ENV_BRIDGE_SECRET: &str = "SHELLX_CUT_REGION_BRIDGE_SECRET";
const ENV_DESKTOP_EPOCH: &str = "SHELLX_CUT_REGION_DESKTOP_EPOCH";
const ENV_CUTD_EPOCH: &str = "SHELLX_CUT_REGION_CUTD_EPOCH";
const ENV_DESKTOP_PID: &str = "SHELLX_CUT_REGION_DESKTOP_PID";

const BRIDGE_SECRET_HEADER: &str = "x-shellx-cut-region-bridge";
const DESKTOP_EPOCH_HEADER: &str = "x-shellx-cut-desktop-epoch";
const CUTD_EPOCH_HEADER: &str = "x-shellx-cut-cutd-epoch";
const CUTD_PID_HEADER: &str = "x-shellx-cut-cutd-pid";
const REQUEST_PREFIX: &str = "region_request_";
// One choice uses begin+select and later adjustment/cancel also carry fresh
// correlated requests. Keep a bounded replay window without blocking normal
// repeated area changes during its 90-second lifetime.
const CORRELATION_CAPACITY: usize = 256;
const CORRELATION_TTL: Duration = Duration::from_secs(90);
const MAX_REQUEST_BYTES: usize = 65_536;

static BRIDGE_CONFIGURATION: OnceLock<Option<BridgeConfiguration>> = OnceLock::new();

struct BridgeConfiguration {
    secret: String,
    desktop_epoch: String,
    cutd_epoch: String,
    desktop_pid: u32,
    correlations: Mutex<CorrelationRegistry>,
}

impl BridgeConfiguration {
    fn from_child_environment() -> Option<Self> {
        let secret = read_session_value(ENV_BRIDGE_SECRET, "region_bridge_")?;
        let desktop_epoch = read_session_value(ENV_DESKTOP_EPOCH, "desktop_epoch_")?;
        let cutd_epoch = read_session_value(ENV_CUTD_EPOCH, "cutd_epoch_")?;
        let desktop_pid = std::env::var(ENV_DESKTOP_PID).ok()?.parse::<u32>().ok()?;
        (desktop_pid != 0 && current_parent_pid() == Some(desktop_pid)).then_some(Self {
            secret,
            desktop_epoch,
            cutd_epoch,
            desktop_pid,
            correlations: Mutex::new(CorrelationRegistry::default()),
        })
    }

    async fn admit(&self, headers: &HeaderMap, body: Body) -> Result<BridgeOperation, CutError> {
        let request = self.authorize(headers, body).await?;
        self.reserve_correlation(&request.request_id)?;
        Ok(request.operation)
    }

    async fn authorize(&self, headers: &HeaderMap, body: Body) -> Result<BridgeRequest, CutError> {
        let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
        let child_pid = header(CUTD_PID_HEADER)
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|pid| *pid == std::process::id());
        let valid = current_parent_pid() == Some(self.desktop_pid)
            && child_pid.is_some()
            && header(BRIDGE_SECRET_HEADER)
                .is_some_and(|value| constant_time_eq(value, &self.secret))
            && header(DESKTOP_EPOCH_HEADER)
                .is_some_and(|value| constant_time_eq(value, &self.desktop_epoch))
            && header(CUTD_EPOCH_HEADER)
                .is_some_and(|value| constant_time_eq(value, &self.cutd_epoch));
        // Authenticate the desktop before polling the body. Bound the stream even
        // when a request carries no length or arrives in multiple chunks.
        valid.then_some(()).ok_or_else(bridge_refused)?;
        let bytes = to_bytes(body, MAX_REQUEST_BYTES)
            .await
            .map_err(|_| bridge_refused())?;
        let request: BridgeRequest =
            serde_json::from_slice(&bytes).map_err(|_| bridge_refused())?;
        if !constant_time_eq(&request.desktop_epoch, &self.desktop_epoch)
            || !constant_time_eq(&request.cutd_epoch, &self.cutd_epoch)
        {
            return Err(bridge_refused());
        }
        Ok(request)
    }

    fn reserve_correlation(&self, request_id: &str) -> Result<(), CutError> {
        self.correlations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .reserve(request_id)
            .map_err(|_| bridge_refused())
    }
}

/// Load the desktop handoff only for a non-headless `cutd serve` invocation.
/// This must run synchronously from `main` before Tokio exists: the values are
/// then retained only in this process's private configuration and scrubbed
/// before any runtime worker or sidecar could inherit them.
pub(crate) fn initialize_from_child_environment(allow_foreground_bridge: bool) {
    let configuration = allow_foreground_bridge
        .then(BridgeConfiguration::from_child_environment)
        .flatten();
    clear_child_environment();
    let _ = BRIDGE_CONFIGURATION.set(configuration);
}

pub(super) fn picker_configured() -> bool {
    BRIDGE_CONFIGURATION.get().is_some_and(Option::is_some)
}

fn clear_child_environment() {
    for name in [
        ENV_BRIDGE_SECRET,
        ENV_DESKTOP_EPOCH,
        ENV_CUTD_EPOCH,
        ENV_DESKTOP_PID,
    ] {
        // SAFETY: `initialize_from_child_environment` is called synchronously
        // by `main` before it constructs Tokio or starts any worker. We only
        // remove this process's private child-spawn environment values.
        unsafe { std::env::remove_var(name) };
    }
}

#[derive(Default)]
struct CorrelationRegistry {
    entries: HashMap<String, Instant>,
}

impl CorrelationRegistry {
    fn reserve(&mut self, request_id: &str) -> Result<(), ()> {
        if !well_formed_session_value(request_id, REQUEST_PREFIX) {
            return Err(());
        }
        let now = Instant::now();
        self.entries.retain(|_, expires_at| *expires_at > now);
        if self.entries.contains_key(request_id) || self.entries.len() >= CORRELATION_CAPACITY {
            return Err(());
        }
        self.entries
            .insert(request_id.to_owned(), now + CORRELATION_TTL);
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BridgeRequest {
    request_id: String,
    desktop_epoch: String,
    cutd_epoch: String,
    operation: BridgeOperation,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireRegionSelection {
    #[cfg(unix)]
    display_id: u32,
    #[cfg(windows)]
    source_gdi: String,
    #[cfg(windows)]
    target_path: String,
    #[cfg(windows)]
    topology_digest: [u8; 32],
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    parent_width: u32,
    parent_height: u32,
}

impl WireRegionSelection {
    fn crop(&self) -> Result<NativeRegionCrop, CutError> {
        NativeRegionCrop::new(
            self.left,
            self.top,
            self.width,
            self.height,
            self.parent_width,
            self.parent_height,
        )
        .ok_or_else(bridge_refused)
    }
}

/// The native picker result and browser-entered rectangle are distinct arms.
/// Only this spawned desktop can submit either arm through the authenticated lane.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum BridgeOperation {
    Begin {
        previous_selection_id: Option<String>,
        picker_claim: String,
        picker_generation: u64,
    },
    Select {
        context: BeginContext,
        selection: WireRegionSelection,
    },
    Cancel {
        selection_id: String,
    },
    Abort {
        picker_claim: String,
        picker_generation: u64,
    },
    Adjust {
        selection_id: String,
        rect: RegionRect,
    },
}

/// Only an admitted foreground desktop child can install this private route.
pub(crate) fn install_route(router: Router<AppState>) -> Router<AppState> {
    if configuration().is_some() {
        router.route(
            "/private/foreground-region-selection",
            post(select_from_foreground_desktop),
        )
    } else {
        router
    }
}

async fn select_from_foreground_desktop(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Json<VerbResult> {
    let Some(configuration) = configuration() else {
        return Json(VerbResult::err(bridge_refused()));
    };
    let operation = match configuration.admit(&headers, body).await {
        Ok(operation) => operation,
        Err(error) => return Json(VerbResult::err(error)),
    };
    let result = match operation {
        BridgeOperation::Begin {
            previous_selection_id,
            picker_claim,
            picker_generation,
        } => {
            foreground_region_selection::begin(
                &state,
                previous_selection_id.as_deref(),
                picker_claim,
                picker_generation,
            )
            .await
        }
        BridgeOperation::Select { context, selection } => {
            match native::selection_value(selection) {
                Ok(value) => foreground_region_selection::select(&state, context, value).await,
                Err(error) => {
                    let _ = foreground_region_selection::abort(
                        &state,
                        &context.picker_claim,
                        context.picker_generation,
                    )
                    .await;
                    Err(error)
                }
            }
        }
        BridgeOperation::Cancel { selection_id } => {
            foreground_region_selection::cancel(&state, &selection_id).await
        }
        BridgeOperation::Abort {
            picker_claim,
            picker_generation,
        } => foreground_region_selection::abort(&state, &picker_claim, picker_generation).await,
        BridgeOperation::Adjust { selection_id, rect } => {
            foreground_region_selection::adjust(&state, &selection_id, rect).await
        }
    };
    Json(result.unwrap_or_else(VerbResult::err))
}

fn configuration() -> Option<&'static BridgeConfiguration> {
    BRIDGE_CONFIGURATION.get().and_then(Option::as_ref)
}

fn read_session_value(name: &str, prefix: &str) -> Option<String> {
    let value = std::env::var(name).ok()?;
    well_formed_session_value(&value, prefix).then_some(value)
}

fn well_formed_session_value(value: &str, prefix: &str) -> bool {
    let hex = value.strip_prefix(prefix);
    hex.is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn constant_time_eq(left: &str, right: &str) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.bytes()
        .zip(right.bytes())
        .fold(0_u8, |difference, (left, right)| {
            difference | (left ^ right)
        })
        == 0
}

#[cfg(unix)]
fn current_parent_pid() -> Option<u32> {
    // SAFETY: getppid has no preconditions and returns the current process's
    // parent only; it neither allocates nor exposes credentials.
    Some(unsafe { libc::getppid() as u32 })
}

fn bridge_refused() -> CutError {
    CutError::new(
        error_codes::INVALID_ARGS,
        #[cfg(unix)]
        "macOS Region foreground admission was refused",
        #[cfg(windows)]
        "Windows Region foreground admission was refused",
        "the request was not bound to this foreground desktop and spawned cutd session",
    )
    .with_suggested_action("choose the region again from the foreground ShellX Cut desktop")
}
