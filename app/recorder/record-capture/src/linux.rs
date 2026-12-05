//! Linux screen and input capture through the XDG ScreenCast portal.
//!
//! Compiled for Linux with the `capture-linux` feature. The portal grants a
//! PipeWire node and may reuse a cached restore token. Wayland normally captures
//! frames and absolute cursor metadata with pipewire-rs; X11 and the explicit
//! GStreamer override use `pipewiresrc`. Wayland input uses the owned evdev
//! listener, while X11 uses rdevin RECORD. The mic uses shared cpal capture.
//! Sparse video is normalized to constant FPS and captured wall-clock duration
//! with ffmpeg `fps,tpad=clone` before publication.
//!
//! Runtime needs a logged-in desktop, xdg-desktop-portal, PipeWire, and the
//! session bus. The GStreamer route links the GStreamer libraries (1.24 or
//! newer) and needs the PipeWire plugin; Doctor probes the linked library in a child.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use record_core::{EventTrack, Monitor as RMonitor, Result, Settings};

use crate::active_capture_preview::{ControllerExclusionStatus, RecursionStatus};
use crate::linux_capture_state::{CapPhase, CapturedInput, RecordedInput};
use crate::linux_runtime::{cap_err, ffmpeg_bin, ffprobe_bin, shared_runtime};
use crate::{checkpoint::Checkpoints, cursor_correlation, Capture, CaptureConfig, CaptureOutput};

pub(crate) mod activation;
mod consumer;
mod empty;
mod microphone;
mod ordinary;
pub(crate) mod pause;
mod publication;
mod resume_consumer;
mod resume_failure;
mod segment;
mod tail;
pub(crate) mod timeline;
mod wayland;

/// Live Linux capture backend using the ScreenCast portal and owned input route.
pub struct LinuxCapture {
    region_grant: std::sync::Mutex<Option<crate::LinuxRegionCaptureGrant>>,
}

impl LinuxCapture {
    pub fn new() -> Self {
        Self {
            region_grant: std::sync::Mutex::new(None),
        }
    }

    pub(crate) fn with_region(grant: crate::LinuxRegionCaptureGrant) -> Self {
        Self {
            region_grant: std::sync::Mutex::new(Some(grant)),
        }
    }
}

impl Capture for LinuxCapture {
    fn capture(&self, cfg: &CaptureConfig, stop: Arc<AtomicBool>) -> Result<CaptureOutput> {
        crate::linux_region_guard::ensure(cfg.region)?;
        // Portal consent does not attest that Cut's controls were excluded.
        if let Some(placement) = cfg.controller_placement.as_ref() {
            placement.unavailable(
                "Linux portal capture does not provide a verifiable controller-exclusion or safe auto-hide state.",
            );
        }
        // Open-ended capture: `None` means "run until the external `stop` flag
        // is set" — represented as a huge cap (≈2.9e15 ms ≈ 92 000 years) so the
        // wayland-path deadline `start + dur` is effectively never reached and ONLY
        // `stop` ends it; the gst/x11 path polls `stop` directly (below). A concrete
        // `duration_ms` still acts as an upper bound (whichever fires first wins).
        let region_grant = self
            .region_grant
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(region) = cfg.region {
            crate::linux_region::validate_region(region)?;
            if region_grant.is_none() {
                return Err(crate::linux_region::region_error(
                    "No consented display belongs to this area.",
                ));
            }
        }
        let dur = cfg.duration_ms.unwrap_or(u64::MAX / 4);
        // All live backends share the v1 integer request policy. Keeping this
        // conversion in record-core prevents Linux's old `as u32` truncation
        // from diverging from Windows/macOS for fractional requests.
        let fps = record_core::backend_fps_v1(cfg.fps);

        let out_dir = cfg.out_dir.trim_end_matches('/').to_string();
        std::fs::create_dir_all(&out_dir).map_err(|e| cap_err("create output dir", e))?;
        let raw = format!("{out_dir}/raw.mp4");

        // The ScreenCast session must stay alive for the whole gst capture, so the
        // portal handshake AND the capture window run inside one async scope. The
        // input hook + mic are sync threads started AFTER consent (so their wall
        // clock aligns with the source's frame 0).
        //
        // Use the PROCESS-PERSISTENT runtime (not a fresh per-capture one) so the
        // ashpd-cached zbus connection's reader task survives between captures — see
        // `shared_runtime` for the full rationale. A fresh-then-dropped runtime per call
        // is exactly what wedged the 2nd capture.
        let rt = shared_runtime()?;

        let raw_for_async = raw.clone();
        let audio_wanted = cfg.audio;
        let capture_keys = cfg.capture_keys;
        let checkpoint_config = cfg.checkpoint.clone();
        let capture_clock = cfg.clock.clone();
        let out_dir_async = out_dir.clone();
        // The EXTERNAL stop flag (set by `screen_record.stop`) drives mic + input
        // + the capture loop. Moved into the async scope below.
        let stop_async = stop.clone();
        // Wayland → pipewire-rs unified capture (frames + absolute cursor metadata).
        let input_mode = cursor_correlation::session_input_mode();
        let wayland_pw = input_mode.use_pipewire_metadata;
        let ff_for_async = ffmpeg_bin();
        let active_preview = cfg.active_preview.clone();

        let phase: Result<CapPhase> = rt.block_on(async move {
            let mut portal = crate::linux_portal_capture::open(
                cfg.region,
                region_grant,
                stop_async.as_ref(),
                wayland_pw,
            )
            .await?;
            let outcome = async {
                let (sw, sh) = (portal.width, portal.height);
                let cursor_geometry = portal.cursor_geometry;

                let mut pw_fd = portal.take_remote();
                if let Some(preview) = active_preview.as_ref() {
                    preview.set_controller_safety(
                        RecursionStatus::Possible,
                        ControllerExclusionStatus::NotConfirmed,
                    );
                    preview.enable();
                }

                // Capture uses the external stop flag so `screen_record.stop` ends it.
                let stop = stop_async.clone();
                let _stop_on_exit =
                    wayland::StopOnExit(stop.clone(), capture_clock.clone().unwrap_or_default());
                // Mic in PARALLEL — never block the screen on it (an 8 s "ready" wait starved
                // the screen capture when no/slow input device was present; the Record surface
                // pre-warms via `mic::warm`). No device → mic thread Errs → audio None.
                let start = capture_clock
                    .as_ref()
                    .map(crate::CaptureClock::start)
                    .unwrap_or_else(Instant::now);
                let pause_control = if wayland_pw {
                    capture_clock
                        .as_ref()
                        .and_then(crate::CaptureClock::pause_gate)
                        .cloned()
                        .map(pause::WaylandPause::new)
                } else {
                    None
                };
                let _screen_owner = pause::FinishOnExit(pause_control.clone());
                if let (Some(clock), Some(control)) =
                    (capture_clock.as_ref(), pause_control.as_ref())
                {
                    clock
                        .register_pause_handle(Arc::new(control.clone()))
                        .map_err(|error| cap_err("register screen pause", error))?;
                }
                let started_input = crate::linux_input::start_with_clock(
                    (input_mode.use_evdev, capture_clock.as_ref()),
                    start,
                    stop.clone(),
                    capture_keys,
                    sw,
                    sh,
                    cfg.readiness.as_ref(),
                )?;
                let input_unavailable = started_input.input_unavailable();
                let mut input = Some(started_input);
                let mic = microphone::start(cfg, &out_dir_async, start, stop.clone())?;

                let mut checkpoints = Checkpoints::open(checkpoint_config.as_ref())?;
                let (duration_ms, meta_cursor) = if let Some(control) = pause_control {
                    let owner = checkpoints.as_mut().ok_or_else(|| {
                        cap_err(
                            "pause screen",
                            "Pause needs a recording with recoverable parts.",
                        )
                    })?;
                    wayland::record(
                        wayland::Request {
                            portal: &portal,
                            first_remote: pw_fd.take(),
                            cfg,
                            start,
                            stop: stop.clone(),
                            limit_ms: dur,
                            ffmpeg: ff_for_async.clone(),
                        },
                        owner,
                        control,
                    )
                    .await?
                } else if wayland_pw {
                    ordinary::record(
                        ordinary::Request {
                            portal: &portal,
                            cfg,
                            remote: pw_fd.take().expect("granted remote"),
                            start,
                            stop: stop.clone(),
                            dur,
                            raw: raw_for_async,
                            ffmpeg: ff_for_async.clone(),
                        },
                        &mut checkpoints,
                    )
                    .await?
                } else {
                    let fd = pw_fd.take().expect("GStreamer owns the granted remote");
                    let (ended_ms, published) = crate::linux_gst_capture::capture_portal_async(
                        crate::linux_gst_capture::PortalCapture {
                            clock: capture_clock.clone().unwrap_or_default(),
                            portal_remote: fd,
                            node: portal.node,
                            raw_path: raw_for_async,
                            out_dir: out_dir_async.clone(),
                            duration_ms: dur,
                            start,
                            stop: stop.clone(),
                            checkpoints,
                            readiness: cfg.readiness.clone(),
                            active_preview: active_preview.clone(),
                            region: cfg.region,
                            region_validity: portal.region_validity(),
                            source_serial: portal.source_serial(),
                        },
                    )
                    .await?;
                    checkpoints = published;
                    (ended_ms, None)
                };
                // End external mic/system-audio/input on the same capture clock before
                // any CPU-heavy stitch. The stitched timeline already includes measured
                // restart gaps, so post-capture publication time must not extend sidecars.
                crate::linux_input::stop(capture_clock.as_ref(), &stop);
                // X11's measured video boundary is final. Seal its RECORD listener
                // before stitch/audio finalization; retain the Wayland evdev ordering.
                let sealed_x11_input = if input_mode.use_evdev {
                    None
                } else {
                    Some(
                        input
                            .take()
                            .expect("X11 input owner remains live until video stops")
                            .finish(duration_ms)?,
                    )
                };
                if let Some(owner) = checkpoints.as_ref() {
                    let (_, _, notes) = owner.stitch(&ff_for_async, &ffprobe_bin(), "raw.mp4")?;
                    crate::capture_notes::publish(std::path::Path::new(&out_dir_async), &notes);
                }
                let (audio, microphone_outcome) = mic.finish(audio_wanted);
                let ((cursor, mut clicks, scrolls, keys), evdev_evidence) = match sealed_x11_input {
                    Some(snapshot) => snapshot,
                    None => input
                        .take()
                        .expect("Wayland evdev owner remains live through audio finalization")
                        .finish(duration_ms)?,
                };
                // rdevin supplies desktop-global coordinates. Its selected portal
                // surface must be scaled against the *finalized* video dimensions, not
                // `stream.size()` (which is logical under compositor scaling). Defer it
                // until the synchronous caller has probed source.mp4 below.
                let input = if input_mode.use_evdev {
                    let correlated = cursor_correlation::correlate_clicks(
                        input_mode,
                        &mut clicks,
                        cursor,
                        scrolls,
                        meta_cursor,
                        cursor_geometry,
                        None,
                        evdev_evidence.as_ref(),
                    );
                    CapturedInput::Correlated(RecordedInput {
                        cursor: correlated.cursor,
                        clicks,
                        scrolls: correlated.scrolls,
                        cursor_correlation: correlated.status,
                    })
                } else {
                    CapturedInput::RdevinPending {
                        mode: input_mode,
                        cursor,
                        clicks,
                        scrolls,
                        portal_geometry: cursor_geometry,
                    }
                };
                Ok(CapPhase {
                    w: sw,
                    h: sh,
                    duration_ms,
                    audio,
                    microphone_outcome,
                    input,
                    keys,
                    input_unavailable,
                })
            }
            .await;
            // Keep the grant alive through encoder closure, including on failure.
            capture_clock
                .clone()
                .unwrap_or_default()
                .stop_capture_at(&stop_async, Instant::now());
            portal.close().await;
            outcome
        });
        if let Some(preview) = cfg.active_preview.as_ref() {
            preview.clear_current_generation();
        }
        let phase = phase?;

        // A paused take is already compacted; normalization fills only encoder
        // gaps and never restores a paused span. Verify before naming the source.
        let capture_dir = Path::new(&out_dir);
        let (source_name, screen_cut_ms) =
            crate::checkpoint::pause::screen_source_extent(capture_dir);
        let final_source = capture_dir.join(source_name);
        let normalized = crate::linux_source_publication::normalize_and_publish(
            Path::new(&raw),
            &final_source,
            screen_cut_ms.unwrap_or(phase.duration_ms),
            fps,
            &ffmpeg_bin(),
            &ffprobe_bin(),
            cfg.quality.as_ref(),
        )
        .map_err(|error| cap_err("normalize and publish source", error))?;
        let path = final_source.to_string_lossy().into_owned();
        let verified_media = normalized.media;
        let capture_quality = normalized.quality;
        let _ = std::fs::remove_file(&raw); // drop the throwaway sparse capture

        // Reuse final verifier dimensions; a fallback has no proof that portal
        // logical size equals encoded video.
        let finalized_dimensions = verified_media.width.zip(verified_media.height);
        let (w, h) = finalized_dimensions.unwrap_or((phase.w, phase.h));
        let (mut cursor, mut clicks, mut scrolls, mut cursor_correlation) = match phase.input {
            CapturedInput::Correlated(input) => (
                input.cursor,
                input.clicks,
                input.scrolls,
                input.cursor_correlation,
            ),
            CapturedInput::RdevinPending {
                mode,
                cursor,
                mut clicks,
                scrolls,
                portal_geometry,
            } => {
                let correlated = cursor_correlation::correlate_clicks(
                    mode,
                    &mut clicks,
                    cursor,
                    scrolls,
                    None,
                    portal_geometry,
                    crate::linux_region_input::region_parent_dimensions(cfg.region)
                        .or(finalized_dimensions),
                    None,
                );
                (
                    correlated.cursor,
                    clicks,
                    correlated.scrolls,
                    correlated.status,
                )
            }
        };
        if let Some(region) = cfg.region {
            crate::linux_region_input::crop_input(
                region,
                (w, h),
                &mut cursor,
                &mut clicks,
                &mut scrolls,
                &mut cursor_correlation,
            );
        }
        if phase.input_unavailable {
            crate::linux_input::note_unavailable(&mut cursor_correlation);
        }
        let events = EventTrack {
            duration_ms: phase.duration_ms,
            screen_w: w,
            screen_h: h,
            monitors: vec![RMonitor {
                id: 0,
                x: 0,
                y: 0,
                w,
                h,
                primary: true,
            }],
            cursor,
            clicks,
            scrolls,
            keys: phase.keys,
            cursor_correlation,
        };
        Ok(CaptureOutput {
            source_video: path,
            events,
            camera_artifact: None,
            webcam_video: None,
            audio: phase.audio,
            microphone_outcome: phase.microphone_outcome,
            settings: Settings {
                width: w,
                height: h,
                fps: fps as f32,
                audio_rate: 48_000,
            },
            capture_quality,
            verified_media: Some(verified_media),
        })
    }
}
