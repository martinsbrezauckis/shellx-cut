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

pub(super) fn body(
    reader: impl AsyncRead + Send + Unpin + 'static,
    permit: OwnedSemaphorePermit,
) -> Body {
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
