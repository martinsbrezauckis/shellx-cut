//! One setup boundary shared by the file writer and the in-memory preflight.

use crate::video_encoder::{SourceFeed, WriterCodec};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Media::Core::MediaStreamSource;
use windows::Media::MediaProperties::MediaEncodingProfile;
use windows::Media::Transcoding::{MediaTranscoder, PrepareTranscodeResult};
use windows::Storage::Streams::IRandomAccessStream;

#[derive(Debug)]
struct SetupFailure(String);
impl std::fmt::Display for SetupFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", crate::VIDEO_ENCODER_UNAVAILABLE, self.0)
    }
}
impl std::error::Error for SetupFailure {}

type Error = Box<dyn std::error::Error + Send + Sync>;
fn failure(error: impl std::fmt::Display) -> Error {
    Box::new(SetupFailure(error.to_string()))
}

/// A sample source and its event registrations. Dropping it, as a failed codec
/// attempt does, retires the source: its handlers are removed and a request it
/// left pending is never given a picture.
pub(crate) struct SampleSource {
    pub(crate) source: MediaStreamSource,
    /// The Starting and SampleRequested tokens; the readiness check has none.
    pub(crate) handlers: Option<(i64, i64)>,
    pub(crate) feed: Arc<SourceFeed>,
}

impl SampleSource {
    pub(crate) fn retire(&mut self) -> windows::core::Result<()> {
        self.feed.retire();
        let Some((starting, requested)) = self.handlers.take() else {
            return Ok(());
        };
        let starting = self.source.RemoveStarting(starting);
        let requested = self.source.RemoveSampleRequested(requested);
        starting.and(requested)
    }
}

impl Drop for SampleSource {
    fn drop(&mut self) {
        let _ = self.retire();
    }
}

pub(crate) struct Prepared {
    pub(crate) transcoder: MediaTranscoder,
    pub(crate) prepared: PrepareTranscodeResult,
    /// The source of the attempt that prepared.
    pub(crate) source: SampleSource,
    pub(crate) codec: WriterCodec,
}

/// How long preparing one codec may take. The readiness check and the file
/// writer share it, so both choose the same codec.
pub(crate) const PREPARE_LIMIT: Duration = Duration::from_secs(5);

/// Prepare the writer for this size and rate with the first codec this PC
/// can encode within [`PREPARE_LIMIT`].
pub(crate) fn prepare(
    stream: &IRandomAccessStream,
    (width, height, fps): (u32, u32, u32),
    mut new_source: impl FnMut() -> windows::core::Result<SampleSource>,
) -> Result<Prepared, Error> {
    crate::video_encoder::first_prepared_codec(|codec| {
        let profile = crate::windows_wgc_encoder_profile::output_profile(width, height, fps, codec)
            .map_err(failure)?;
        let source = new_source().map_err(failure)?;
        let (transcoder, prepared) = prepare_profile(&source.source, stream, &profile, codec)?;
        Ok(Prepared {
            transcoder,
            prepared,
            source,
            codec,
        })
    })
}

fn prepare_profile(
    source: &MediaStreamSource,
    stream: &IRandomAccessStream,
    profile: &MediaEncodingProfile,
    codec: WriterCodec,
) -> Result<(MediaTranscoder, PrepareTranscodeResult), Error> {
    let transcoder = MediaTranscoder::new().map_err(failure)?;
    transcoder
        .SetHardwareAccelerationEnabled(true)
        .map_err(failure)?;
    let started = Instant::now();
    let operation = transcoder
        .PrepareMediaStreamSourceTranscodeAsync(source, stream, profile)
        .map_err(failure)?;
    // WinRT AsyncStatus::Started has value zero.
    while operation.Status().map_err(failure)?.0 == 0 || held_back(codec, started) {
        if started.elapsed() >= PREPARE_LIMIT {
            let _ = operation.Cancel();
            return Err(failure(
                "video encoder setup did not finish within five seconds",
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let prepared = operation.GetResults().map_err(failure)?;
    if !prepared.CanTranscode().map_err(failure)? {
        return Err(failure(format!(
            "Media Foundation could not prepare this video profile: {:?}",
            prepared.FailureReason().map_err(failure)?
        )));
    }
    Ok((transcoder, prepared))
}

#[cfg(not(test))]
fn held_back(_codec: WriterCodec, _started: Instant) -> bool {
    false
}

/// Test seam: make one codec's preparation look unfinished for a while on this
/// thread, as a slow encoder would.
#[cfg(test)]
fn held_back(codec: WriterCodec, started: Instant) -> bool {
    SLOW.get()
        .is_some_and(|(slow, hold)| slow == codec && started.elapsed() < hold)
}

#[cfg(test)]
thread_local! {
    pub(crate) static SLOW: std::cell::Cell<Option<(WriterCodec, Duration)>> =
        const { std::cell::Cell::new(None) };
}
