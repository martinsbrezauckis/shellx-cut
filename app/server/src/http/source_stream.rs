use axum::body::{Body, Bytes};
use futures_util::{stream, StreamExt};
use std::{io, time::Duration};
use tokio::{
    io::AsyncRead,
    sync::{mpsc, OwnedSemaphorePermit},
    time::timeout,
};
use tokio_util::io::ReaderStream;

#[cfg(test)]
#[path = "source_stream_tests.rs"]
mod tests;

const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Keep the same media prefix for all requests. A preview video element
/// can receive a new final moov whose bytes participate in the HTTP range.
pub(super) async fn response(
    mut file: tokio::fs::File,
    len: u64,
    ct: &'static str,
    color: Option<super::preview_color::PreviewColor>,
    headers: &axum::http::HeaderMap,
    stream_permit: OwnedSemaphorePermit,
) -> axum::response::Response {
    use axum::{http::StatusCode, response::IntoResponse};
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let (len, trailer) = match color {
        Some(mode) => super::preview_color::trailer(&mut file, len, mode).await,
        None => None,
    }
    .unwrap_or_else(|| (len, Vec::new()));
    let mut trailer = std::io::Cursor::new(trailer);
    let prefix = len - trailer.get_ref().len() as u64;
    // Resolve the requested range (synthesize `bytes=0-` when absent).
    let (start, end) = match headers
        .get(axum::http::header::RANGE)
        .and_then(|v| v.to_str().ok())
    {
        Some(spec) => match super::parse_single_range(spec, len) {
            Some(r) => r,
            None => {
                return (
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    [
                        (axum::http::header::ACCEPT_RANGES, "bytes".to_string()),
                        (axum::http::header::CONTENT_RANGE, format!("bytes */{len}")),
                    ],
                )
                    .into_response();
            }
        },
        None => (0, len - 1),
    };
    if file
        .seek(std::io::SeekFrom::Start(start.min(prefix)))
        .await
        .is_err()
    {
        return (StatusCode::INTERNAL_SERVER_ERROR, "seek failed").into_response();
    }
    trailer.set_position(start.saturating_sub(prefix));
    let length = end - start + 1;
    (
        StatusCode::PARTIAL_CONTENT,
        [
            (axum::http::header::CONTENT_TYPE, ct.to_string()),
            (axum::http::header::ACCEPT_RANGES, "bytes".to_string()),
            (axum::http::header::CONTENT_LENGTH, length.to_string()),
            (
                axum::http::header::CONTENT_RANGE,
                format!("bytes {start}-{end}/{len}"),
            ),
        ],
        body(
            file.take(prefix.saturating_sub(start))
                .chain(trailer)
                .take(length),
            stream_permit,
        ),
    )
        .into_response()
}

fn body(reader: impl AsyncRead + Send + Unpin + 'static, permit: OwnedSemaphorePermit) -> Body {
    body_with_idle_timeout(reader, permit, IDLE_TIMEOUT)
}

fn body_with_idle_timeout(
    reader: impl AsyncRead + Send + Unpin + 'static,
    permit: OwnedSemaphorePermit,
    idle_timeout: Duration,
) -> Body {
    let (writer, reader_side) = mpsc::channel(1);
    // The producer owns the file and slot. The channel closes when the body
    // drops, and the producer's deadline runs even while HTTP stops polling.
    let producer = tokio::spawn(async move {
        let _permit = permit;
        pump(
            ReaderStream::with_capacity(reader, super::MEDIA_STREAM_CHUNK),
            writer,
            idle_timeout,
        )
        .await
    });
    Body::from_stream(stream::try_unfold(
        (reader_side, producer),
        |(mut reader_side, producer)| async move {
            if let Some(chunk) = reader_side.recv().await {
                return Ok(Some((chunk, (reader_side, producer))));
            }
            producer.await.map_err(io::Error::other)??;
            Ok::<_, io::Error>(None)
        },
    ))
}

async fn pump(
    mut reader: ReaderStream<impl AsyncRead + Unpin>,
    writer: mpsc::Sender<Bytes>,
    idle_timeout: Duration,
) -> io::Result<()> {
    loop {
        let progressing = timeout(idle_timeout, async {
            // Wait for space before reading so a stalled body queues one chunk.
            let Ok(slot) = writer.reserve().await else {
                return Ok(false);
            };
            let next = tokio::select! {
                _ = writer.closed() => return Ok(false),
                next = reader.next() => next,
            };
            let Some(chunk) = next.transpose()? else {
                return Ok(false);
            };
            slot.send(chunk);
            Ok::<_, io::Error>(true)
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Cut media stream went idle"))??;
        if !progressing {
            return Ok(());
        }
    }
}
