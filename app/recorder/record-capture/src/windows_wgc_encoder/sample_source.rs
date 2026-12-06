//! The sample source behind one writer. Media Foundation shuts a source down
//! when it cannot prepare a profile, so every codec attempt takes a new one.

use super::Sample;
use crate::video_encoder::SourceFeed;
use crate::windows_wgc_encoder_setup::SampleSource;
use std::sync::mpsc::{Receiver, RecvError};
use std::sync::{Arc, Mutex};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Media::Core::{
    MediaStreamSample, MediaStreamSource, MediaStreamSourceSampleRequestedEventArgs,
    MediaStreamSourceStartingEventArgs,
};
use windows::System::Threading::{ThreadPool, WorkItemHandler, WorkItemOptions, WorkItemPriority};

pub(super) fn new(
    width: u32,
    height: u32,
    fps: u32,
    receiver: &Arc<Mutex<Receiver<Sample>>>,
    scheduling_failure: &Arc<Mutex<Option<windows::core::Error>>>,
) -> windows::core::Result<SampleSource> {
    let descriptor = crate::windows_wgc_encoder_profile::input_descriptor(width, height, fps)?;
    let source = MediaStreamSource::CreateFromDescriptor(&descriptor)?;
    source.SetBufferTime(TimeSpan { Duration: 300_000 })?;
    let starting = source.Starting(&TypedEventHandler::<
        MediaStreamSource,
        MediaStreamSourceStartingEventArgs,
    >::new(|_, args| {
        let args = args.as_ref().ok_or_else(windows::core::Error::empty)?;
        args.Request()?
            .SetActualStartPosition(TimeSpan { Duration: 0 })
    }))?;
    let feed = Arc::new(SourceFeed::default());
    let request_feed = feed.clone();
    let callback_failure = scheduling_failure.clone();
    let receiver = receiver.clone();
    let requested = source.SampleRequested(&TypedEventHandler::<
        MediaStreamSource,
        MediaStreamSourceSampleRequestedEventArgs,
    >::new(move |_, args| {
        let args = args.as_ref().ok_or_else(windows::core::Error::empty)?;
        let request = args.Request()?;
        let deferral = request.GetDeferral()?;
        let receiver = receiver.clone();
        let feed = request_feed.clone();
        let sample_request = request.clone();
        let sample_deferral = deferral.clone();
        let scheduled = ThreadPool::RunWithPriorityAndOptionsAsync(
            &WorkItemHandler::new(move |_| {
                let sample = if feed.admits_request() {
                    receiver
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .recv()
                } else {
                    Err(RecvError)
                };
                let delivered = match sample {
                    Ok((surface, timestamp, duration)) => {
                        MediaStreamSample::CreateFromDirect3D11Surface(
                            &surface.0,
                            TimeSpan {
                                Duration: timestamp,
                            },
                        )
                        .and_then(|sample| {
                            if let Some(duration) = duration {
                                sample.SetDuration(TimeSpan { Duration: duration })?;
                            }
                            sample_request.SetSample(&sample)
                        })
                    }
                    Err(_) => sample_request.SetSample(None),
                };
                // Always release the async request, including API errors.
                let completed = sample_deferral.Complete();
                delivered.and(completed)
            }),
            WorkItemPriority::Normal,
            WorkItemOptions::None,
        );
        if let Err(error) = scheduled {
            // No closure owns this request when scheduling fails. Supply
            // EOS and release its deferral before reporting the failure,
            // so terminal flush never waits on an abandoned request.
            let _ = request.SetSample(None);
            let _ = deferral.Complete();
            *callback_failure
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(error.clone());
            return Err(error);
        }
        Ok(())
    }))?;
    Ok(SampleSource {
        source,
        handlers: Some((starting, requested)),
        feed,
    })
}
