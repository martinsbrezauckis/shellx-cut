//! Authenticate private credentials without installing the later CLI/MCP gate.
use super::{denied, Principal, SessionRole};
use crate::state::AppState;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use cut_core::CutError;

pub(crate) fn refusal(error: CutError) -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(serde_json::json!({"ok":false,"error":error})),
    )
        .into_response()
}
pub(crate) fn authenticate(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Option<Principal>, CutError> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(denied("Cut received more than one connection credential."));
    }
    let credential = value
        .to_str()
        .ok()
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or_else(|| denied("Cut could not read this private connection credential."))?;
    state
        .connections
        .authenticate(credential, state.frame_generation())
        .map(Some)
        .ok_or_else(|| denied("This private Cut connection has ended. Reconnect and try again."))
}
/// A credential's authority is checked again after body collection, just before
/// dispatch; actor headers can supply no role, permission or project grant.
pub(crate) fn authorize_verb(
    state: &AppState,
    principal: &Principal,
    name: &str,
) -> Result<(), CutError> {
    if !principal.valid(state.frame_generation()) {
        return Err(denied("This private Cut connection has ended."));
    }
    if principal.role == SessionRole::Chat
        && !state
            .registry
            .get(name)
            .is_some_and(crate::chat::capabilities::allows)
    {
        return Err(denied(&format!(
            "Agent Chat cannot use '{name}'. It can inspect and edit the open project."
        )));
    }
    Ok(())
}
fn authorize_path(state: &AppState, principal: &Principal, path: &str) -> Result<(), CutError> {
    if principal.role == SessionRole::Editor {
        return Ok(());
    }
    if let Some(name) = path.strip_prefix("/api/verb/") {
        return authorize_verb(state, principal, name);
    }
    if path == "/api/state" {
        return authorize_verb(state, principal, "project.state");
    }
    Err(denied(
        "Agent Chat cannot read this connection route. Use an allowed Cut tool.",
    ))
}

pub(crate) async fn private_admission(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    match authenticate(&state, request.headers()) {
        Err(error) => return refusal(error),
        Ok(Some(principal)) => {
            if let Some(origin) = request.headers().get(header::ORIGIN) {
                let host = request
                    .headers()
                    .get(header::HOST)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if origin.to_str().ok() != Some(format!("http://{host}").as_str()) {
                    return refusal(denied("This page does not belong to this Cut connection."));
                }
            }
            if let Err(error) = authorize_path(&state, &principal, request.uri().path()) {
                return refusal(error);
            }
            // Attribution is assigned from the authenticated role in post_verb.
            request.headers_mut().remove("x-cut-actor");
            request.extensions_mut().insert(principal);
        }
        // B0 intentionally preserves the existing anonymous transport until the
        // separately reviewed external CLI/MCP admission piece is installed.
        Ok(None) => {}
    }
    next.run(request).await
}
