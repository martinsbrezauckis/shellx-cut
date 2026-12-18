//! Media handles reuse the existing resource fences, MIME and Range behavior.
use crate::connection::{self, MediaGrant, MediaResource, Principal};
use crate::state::AppState;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, Uri};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MintRequest {
    resource: String,
}

pub(super) async fn mint(
    State(state): State<AppState>,
    principal: Option<Extension<Principal>>,
    Json(request): Json<MintRequest>,
) -> Response {
    let Some(Extension(principal)) = principal else {
        return policies(connection::refusal(connection::denied(
            "Open the Cut window to create a private media link.",
        )));
    };
    let response = match MediaResource::parse(&request.resource).and_then(|resource| {
        state
            .connections
            .mint_media(principal, state.frame_generation(), resource)
    }) {
        Ok(url) => {
            Json(serde_json::json!({"ok":true,"url":url,"expires_in_ms":60_000})).into_response()
        }
        Err(error) => connection::refusal(error),
    };
    policies(response)
}

pub(super) async fn serve(
    State(state): State<AppState>,
    Path(handle): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if uri.query().is_some() {
        return policies(connection::refusal(connection::denied(
            "A media link cannot select another resource.",
        )));
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let host = headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if origin.to_str().ok() != Some(format!("http://{host}").as_str()) {
            return policies(connection::refusal(connection::denied(
                "Open this media in the Cut window that created it.",
            )));
        }
    }
    // Resolve the current project and open the exact file as one transition.
    // A project switch then revokes the already-open body through its watch.
    let transition = state.connections.hold_project().await;
    let grant = match state
        .connections
        .resolve_media(&handle, state.frame_generation())
    {
        Ok(grant) => grant,
        Err(error) => return policies(connection::refusal(error)),
    };
    let response = match grant.resource.clone() {
        MediaResource::Proxy(file) => {
            super::serve_proxy(State(state.clone()), Path(file), headers).await
        }
        MediaResource::FrameFile(file) => {
            super::serve_frame_file(State(state.clone()), Path(file), headers).await
        }
        MediaResource::Filmstrip(file) => {
            super::serve_filmstrip(State(state.clone()), Path(file), headers).await
        }
        MediaResource::Export(path) => {
            super::serve_export_path(State(state.clone()), Path(path), headers).await
        }
        MediaResource::ExportFile(params) => {
            super::serve_export_file(State(state.clone()), Query(params), headers).await
        }
        MediaResource::Source(asset) => {
            let webkit = super::preview_color::webkit_video(&headers);
            super::preview_color::vary(
                super::serve_source_stream(state.clone(), asset, headers, webkit).await,
            )
        }
        MediaResource::LibraryBlob(file) => super::serve_library_blob(Path(file)).await,
        MediaResource::LibraryPoster(params) => super::serve_library_poster(Query(params)).await,
        MediaResource::Frame(params) => super::get_frame(State(state.clone()), Query(params)).await,
        MediaResource::Rehearsal(handle) => {
            super::serve_rehearsal_media(Path(handle), headers).await
        }
    };
    drop(transition);
    policies(revocable(response, grant, state))
}
fn policies(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
        .headers_mut()
        .insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    response
}
fn revocable(response: Response, grant: MediaGrant, state: AppState) -> Response {
    use axum::body::Body;
    use futures_util::StreamExt;
    let (parts, body) = response.into_parts();
    let stream = futures_util::stream::unfold(
        (body.into_data_stream(), grant, state, false),
        |(mut body, mut grant, state, done)| async move {
            if done {
                return None;
            }
            let invalid = || {
                std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Cut media connection ended",
                )
            };
            if !grant.principal.valid(state.frame_generation())
                || grant.generation != state.frame_generation()
                || *grant.revoked.borrow()
            {
                return Some((Err(invalid()), (body, grant, state, true)));
            }
            let chunk = tokio::select! {
                _ = grant.principal.revoked.changed() => Some(Err(invalid())),
                _ = grant.revoked.changed() => Some(Err(invalid())),
                item = body.next() => item.map(|item| item.map_err(std::io::Error::other)),
            }?;
            let done = chunk.is_err();
            Some((chunk, (body, grant, state, done)))
        },
    );
    Response::from_parts(parts, Body::from_stream(stream))
}
