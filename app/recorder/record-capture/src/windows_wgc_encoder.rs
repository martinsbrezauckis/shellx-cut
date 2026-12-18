//! Video-only WGC encoder with explicit input and output cadence.
//!
//! windows-capture's encoder sets only the output profile rate, leaving the
//! uncompressed input descriptor at Windows' implicit rate. Own this narrow
//! stream boundary so a requested 24 fps also reaches the input descriptor.

use std::path::Path;
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use windows::core::HSTRING;
use windows::Graphics::DirectX::Direct3D11::IDirect3DSurface;
use windows::Storage::{FileAccessMode, StorageFile};
use windows_capture::{d3d11::SendDirectX, frame::Frame};

type Error = Box<dyn std::error::Error + Send + Sync>;
type Sample = (SendDirectX<IDirect3DSurface>, i64, Option<i64>);

pub(crate) struct WgcVideoEncoder {
    sender: Option<mpsc::SyncSender<Sample>>,
    worker: Option<close::Worker>,
    source: Option<crate::windows_wgc_encoder_setup::SampleSource>,
    scheduling_failure: Arc<Mutex<Option<windows::core::Error>>>,
    stage: Option<record_recovery::SharedPrivateStaging>,
    #[cfg(test)]
    reaper_observer: Option<std::sync::mpsc::Sender<close::ReaperOutcome>>,
    clock: crate::windows_wgc_sample_clock::WgcSampleClock,
    timed_origin: Option<(Instant, crate::windows_wgc_clock_origin::QpcCaptureOrigin)>,
    last_accepted: Option<(SendDirectX<IDirect3DSurface>, i64, Instant)>,
    terminal_sample_duration: i64,
    width: u32,
    height: u32,
    window_fitter: Option<crate::windows_wgc_window_fit::WindowFrameFitter>,
    /// Samples that entered the queue. Only a segment that never received
    /// one may treat Media Foundation's empty-sink result as empty.
    offered_samples: u64,
    #[cfg(test)]
    pub(crate) codec: crate::video_encoder::WriterCodec,
    /// While a Resume is unadmitted the first picture is kept in memory
    /// and never offered to the encoder.
    holding: bool,
    held: Option<HeldSample>,
    /// The owner refused this Resume (Stop won or the append failed). Latched
    /// under the callback mutex: no later callback may hold or offer a picture,
    /// whatever the pending flag says by then.
    refused: bool,
}

/// The first picture of a Resume, between its capture and the journal edge.
struct HeldSample {
    surface: SendDirectX<IDirect3DSurface>,
    timestamp: i64,
    accepted_at: Instant,
}

impl WgcVideoEncoder {
    #[cfg(test)]
    pub(crate) fn new(width: u32, height: u32, fps: u32, path: &Path) -> Result<Self, Error> {
        Self::new_with_clock(width, height, fps, path, None, None)
    }

    pub(crate) fn new_with_clock(
        width: u32,
        height: u32,
        fps: u32,
        path: &Path,
        timed_clock: Option<(
            Instant,
            crate::windows_wgc_clock_origin::QpcCaptureOrigin,
            i64,
        )>,
        stage: Option<record_recovery::SharedPrivateStaging>,
    ) -> Result<Self, Error> {
        let reaper = close::Reaper::start()?;
        if fps == 0 {
            return Err("WGC video frame rate must be positive".into());
        }
        let (sender, receiver) =
            crate::windows_wgc_sample_queue::sample_queue::<Sample>(width, height)?;
        let receiver = Arc::new(Mutex::new(receiver));
        let scheduling_failure = Arc::new(Mutex::new(None));
        std::fs::File::create(path)?;
        let path = std::fs::canonicalize(path)?;
        let path = path.to_string_lossy();
        let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?.join()?;
        let stream = file.OpenAsync(FileAccessMode::ReadWrite)?.join()?;
        let crate::windows_wgc_encoder_setup::Prepared {
            transcoder,
            prepared,
            source: sample_source,
            #[cfg(test)]
            codec,
            ..
        } = crate::windows_wgc_encoder_setup::prepare(&stream, (width, height, fps), || {
            sample_source::new(width, height, fps, &receiver, &scheduling_failure)
        })?;
        // Only now may this source's requests take pictures from the queue.
        sample_source.feed.arm();
        crate::admit_windows_screen_capture()?;
        let worker = std::thread::Builder::new().spawn(move || {
            let result = prepared.TranscodeAsync()?.join();
            drop(transcoder);
            result
        })?;
        Ok(Self {
            sender: Some(sender),
            worker: Some(close::Worker {
                handle: worker,
                reaper,
            }),
            source: Some(sample_source),
            scheduling_failure,
            stage,
            #[cfg(test)]
            reaper_observer: None,
            clock: timed_clock.map_or_else(Default::default, |(_, _, boundary)| {
                crate::windows_wgc_sample_clock::WgcSampleClock::for_continuous_writer(boundary)
            }),
            timed_origin: timed_clock.map(|(start, origin, _)| (start, origin)),
            last_accepted: None,
            terminal_sample_duration: (10_000_000 / i64::from(fps)).max(1),
            width,
            height,
            window_fitter: None,
            offered_samples: 0,
            #[cfg(test)]
            codec,
            holding: false,
            held: None,
            refused: false,
        })
    }

    /// Set before every frame: true while the owner has not yet admitted the
    /// Resume that this writer belongs to.
    pub(crate) fn set_holding(&mut self, holding: bool) {
        self.holding = holding;
    }

    #[cfg(test)]
    pub(crate) fn has_held_picture(&self) -> bool {
        self.held.is_some()
    }

    /// The Resume edge is durable and admitted: the held picture enters the
    /// encoder exactly as if it had just arrived.
    pub(crate) fn release_held(&mut self) -> Result<(), Error> {
        self.holding = false;
        if let Some(held) = self.held.take() {
            self.offer_snapshot(held.surface.0, held.timestamp, held.accepted_at)?;
        }
        Ok(())
    }

    /// Make the next frame fail with this error, as a scheduling failure does.
    pub(crate) fn latch_failure(&mut self, error: Error) {
        *self
            .scheduling_failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(windows::core::Error::new(
            windows::core::HRESULT(-2147467259),
            error.to_string(),
        ));
    }

    /// Stop won or the append failed: the held picture is dropped unwritten.
    pub(crate) fn discard_held(&mut self) {
        self.held = None;
    }

    /// The Resume was refused: drop the held picture and take no more.
    pub(crate) fn refuse_pictures(&mut self) {
        self.held = None;
        self.refused = true;
    }

    pub(crate) fn timed_origin(
        &self,
    ) -> Option<(Instant, crate::windows_wgc_clock_origin::QpcCaptureOrigin)> {
        self.timed_origin
    }

    pub(crate) fn set_timed_origin(
        &mut self,
        start: Instant,
        origin: crate::windows_wgc_clock_origin::QpcCaptureOrigin,
    ) {
        self.timed_origin.get_or_insert((start, origin));
    }

    pub(crate) fn send_frame(
        &mut self,
        frame: &Frame<'_>,
        crop: Option<crate::region_geometry::NativePixelCrop>,
    ) -> Result<bool, Error> {
        let native = frame.timestamp()?.Duration;
        let surface =
            crate::windows_gpu_crop::snapshot_for_encoder(frame, self.width, self.height, crop)?;
        self.send_snapshot(surface, native, Instant::now())
    }

    fn send_snapshot(
        &mut self,
        surface: IDirect3DSurface,
        native: i64,
        accepted_at: Instant,
    ) -> Result<bool, Error> {
        if let Some(error) = self
            .scheduling_failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            return Err(error.clone().into());
        }
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.handle.is_finished())
        {
            return Err("WGC video encoder terminated before capture close".into());
        }
        if self.refused {
            return Ok(false);
        }
        let Some(timestamp) = self.clock.admit_timestamp(native)? else {
            return Ok(false);
        };
        if self.holding {
            // Only the first picture is kept; later ones wait for the verdict
            // no longer than the append and are not queued behind it.
            if self.held.is_none() && self.offered_samples == 0 {
                self.held = Some(HeldSample {
                    surface: SendDirectX::new(surface),
                    timestamp,
                    accepted_at,
                });
                return Ok(true);
            }
            return Ok(false);
        }
        // A picture held for a Resume that was never admitted is stale.
        self.held = None;
        self.offer_snapshot(surface, timestamp, accepted_at)?;
        Ok(true)
    }

    fn offer_snapshot(
        &mut self,
        surface: IDirect3DSurface,
        timestamp: i64,
        accepted_at: Instant,
    ) -> Result<(), Error> {
        let retained = crate::windows_wgc_surface::retained_copy(&surface)?;
        // Keep the native elapsed clock. No frame-count-derived timestamps or
        // forced durations may compress sparse callbacks or capture stalls.
        crate::windows_wgc_sample_queue::offer(
            self.sender
                .as_ref()
                .ok_or("WGC video encoder already closed")?,
            (SendDirectX::new(surface), timestamp, None),
        )?;
        self.offered_samples += 1;
        // Only the latest accepted independent copy remains owned. The queued
        // resource can be consumed without changing the eventual held pixels.
        self.last_accepted = Some((SendDirectX::new(retained), timestamp, accepted_at));
        Ok(())
    }

    /// Close after native Stop or after this writer left the serialized frame
    /// callback. Still pixels end at that owned boundary; source loss uses close.
    pub(crate) fn finish_after_control_stop(
        mut self,
        stop_at: Instant,
    ) -> Result<Option<u64>, Error> {
        let held_ms = self.append_held_sample(stop_at)?;
        self.close()?;
        Ok(held_ms)
    }

    fn append_held_sample(&mut self, stop_at: Instant) -> Result<Option<u64>, Error> {
        let Some((surface, last_timestamp, accepted_at)) = self.last_accepted.take() else {
            return Ok(None);
        };
        let Some((timestamp, elapsed_100ns)) = self.clock.closing_sample(
            (last_timestamp, accepted_at),
            stop_at,
            self.timed_origin,
            self.terminal_sample_duration,
            self.offered_samples == 1,
        )?
        else {
            return Ok(None);
        };
        if let Some(error) = self
            .scheduling_failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            return Err(error.clone().into());
        }
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.handle.is_finished())
        {
            return Err("WGC video encoder terminated before held sample".into());
        }
        crate::windows_wgc_sample_queue::offer(
            self.sender
                .as_ref()
                .ok_or("WGC video encoder already closed")?,
            (surface, timestamp, Some(self.terminal_sample_duration)),
        )?;
        self.offered_samples += 1;
        Ok(Some(
            u64::try_from(elapsed_100ns / 10_000).unwrap_or(u64::MAX),
        ))
    }

    pub(crate) fn finish(mut self) -> Result<(), Error> {
        self.close()
    }

    fn close(&mut self) -> Result<(), Error> {
        close::close_with_deadline(self, close::CLOSE_DEADLINE)
    }
}

impl Drop for WgcVideoEncoder {
    fn drop(&mut self) {
        if self.sender.is_some() || self.worker.is_some() {
            let _ = self.close();
        }
    }
}

mod close;
mod fit;
mod reaper_registry;
mod sample_source;
pub(crate) use reaper_registry::is_busy as is_reaper_active;
pub(crate) use reaper_registry::{reserve_capture_slot, writer_swap_guard, CaptureSlot};
#[cfg(test)]
#[path = "windows_wgc_encoder_tests.rs"]
mod tests;
