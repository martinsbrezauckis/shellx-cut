use super::{body_with_idle_timeout, IDLE_TIMEOUT};
use crate::{
    connection::MediaResource,
    dispatch::dispatch,
    http::{media_handles, serve_source, MEDIA_STREAM_CHUNK},
    state::{AppState, SOURCE_STREAM_CONCURRENCY},
};
use axum::{
    body::to_bytes,
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
};
use cut_core::{types::Asset, Actor};
use futures_util::StreamExt;
use serde_json::json;
use std::{
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    fs::File,
    io::{AsyncRead, ReadBuf},
    sync::{oneshot, Semaphore},
    time::timeout,
};

const SAMPLE: &[u8] = include_bytes!("../../assets/first-edit-sample.mp4");
const TEST_WAIT: Duration = Duration::from_secs(3);

#[tokio::test]
async fn source_stream_limit_is_shared_by_direct_and_scoped_responses() {
    let state = AppState::new();
    let fixture = tempfile::tempdir().unwrap();
    let project = fixture.path().join("streams.cutproj");
    let reply = dispatch(
        &state,
        "project.create",
        json!({"name": "streams", "dir": project}),
        Actor::system(),
    )
    .await;
    assert!(reply.ok);

    let file = fixture.path().join("clip.mp4");
    std::fs::write(&file, SAMPLE).unwrap();
    state
        .project
        .write()
        .await
        .as_mut()
        .unwrap()
        .project
        .assets
        .insert(
            "a1".into(),
            Asset {
                path: file.to_string_lossy().into_owned(),
                hash: cut_core::hash_file(&file).unwrap(),
                full_file_digest: None,
                probe: None,
                transcript: None,
                perception: None,
                proxy: None,
                filmstrip: None,
            },
        );

    let credential = "9a".repeat(32);
    state
        .connections
        .install_editor_session(credential.clone())
        .unwrap();
    let generation = state.frame_generation();
    let principal = state
        .connections
        .authenticate(&credential, generation)
        .unwrap();
    let ticket = state
        .connections
        .mint_media(principal, generation, MediaResource::Source("a1".into()))
        .unwrap();
    let (direct, scoped) = (
        || serve_source(State(state.clone()), Path("a1".into()), HeaderMap::new()),
        || {
            media_handles::serve(
                State(state.clone()),
                Path(ticket.trim_start_matches("/api/media/").into()),
                ticket.parse().unwrap(),
                HeaderMap::new(),
            )
        },
    );

    let mut held = Vec::new();
    for index in 0..SOURCE_STREAM_CONCURRENCY {
        let response = if index % 2 == 0 {
            direct().await
        } else {
            scoped().await
        };
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        held.push(response);
    }
    for response in timeout(TEST_WAIT, async { [direct().await, scoped().await] })
        .await
        .unwrap()
    {
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()[header::RETRY_AFTER], "1");
    }

    drop(held.pop());
    drop(
        timeout(TEST_WAIT, state.source_stream_limiter.acquire())
            .await
            .unwrap()
            .unwrap(),
    );
    let response = scoped().await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        response.headers()[header::CONTENT_LENGTH],
        SAMPLE.len().to_string()
    );
    assert_eq!(
        to_bytes(response.into_body(), SAMPLE.len())
            .await
            .unwrap()
            .as_ref(),
        SAMPLE
    );

    let response = scoped().await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    state
        .connections
        .install_editor_session("8b".repeat(32))
        .unwrap();
    let mut revoked = response.into_body().into_data_stream();
    assert!(timeout(TEST_WAIT, revoked.next())
        .await
        .unwrap()
        .unwrap()
        .is_err());
}

struct TrackedFile {
    file: Option<File>,
    closed: Option<oneshot::Sender<()>>,
}

impl AsyncRead for TrackedFile {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(self.file.as_mut().unwrap()).poll_read(context, buffer)
    }
}

impl Drop for TrackedFile {
    fn drop(&mut self) {
        drop(self.file.take());
        let _ = self.closed.take().unwrap().send(());
    }
}

#[tokio::test]
async fn source_stream_closes_file_on_body_drop_and_unpolled_idle() {
    let fixture = tempfile::tempdir().unwrap();
    let path = fixture.path().join("clip.mp4");
    std::fs::write(&path, SAMPLE).unwrap();
    let limiter = Arc::new(Semaphore::new(1));
    for drop_body in [true, false] {
        let (closed, file_closed) = oneshot::channel();
        let reader = TrackedFile {
            file: Some(File::open(&path).await.unwrap()),
            closed: Some(closed),
        };
        let permit = limiter.clone().try_acquire_owned().unwrap();
        let idle = if drop_body {
            IDLE_TIMEOUT
        } else {
            Duration::from_millis(100)
        };
        let mut body = body_with_idle_timeout(reader, permit, idle).into_data_stream();
        let first = timeout(TEST_WAIT, body.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(!first.is_empty() && first.len() <= MEDIA_STREAM_CHUNK);

        if drop_body {
            drop(body);
            timeout(TEST_WAIT, file_closed).await.unwrap().unwrap();
        } else {
            // Keep the body alive without polling until the real file closes.
            timeout(TEST_WAIT, file_closed).await.unwrap().unwrap();
            loop {
                match timeout(TEST_WAIT, body.next()).await.unwrap() {
                    Some(Ok(_)) => {}
                    Some(Err(error)) => {
                        assert!(error.to_string().contains("went idle"));
                        break;
                    }
                    None => panic!("idle response ended without reporting its timeout"),
                }
            }
        }
        drop(
            timeout(TEST_WAIT, limiter.acquire())
                .await
                .unwrap()
                .unwrap(),
        );
    }
}
