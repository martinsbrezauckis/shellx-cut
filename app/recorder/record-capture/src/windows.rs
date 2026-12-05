//! windows.rs — live screen + input capture on Windows.
//!
//! Compiled ONLY for `cfg(windows)` + the `capture-windows` feature.
//! - SCREEN: windows-capture (Windows Graphics Capture) → MP4 via its built-in
//!   Media Foundation encoder (no ffmpeg). Monitor capture omits the OS cursor
//!   for synthetic polish; window capture keeps one native cursor while exact clicks
//!   use separately attested physical window geometry.
//! - INPUT: the shared rdevin hook (see input.rs).
//!
//! When running Windows capture tests from WSL, launch the built Windows app via
//! `cmd.exe /c "C:\…\cutd.exe …"`; a direct WSL-interop UNC working dir breaks
//! WGC dispatcher init (0x80070490).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use record_core::{EventTrack, Monitor as RMonitor, Result, Settings};

use windows_capture::{
    capture::GraphicsCaptureApiHandler,
    settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings as WcSettings,
    },
};

use crate::windows_wgc_handler::{
    EncFlags, Handler, HandlerEffects, LiveWgcControl, SessionEffects,
};
use crate::{
    checkpoint::Checkpoints,
    region_geometry::NativePixelCrop,
    surface_coordinates,
    windows_wgc_run::{WgcAcceptedCapture, WgcNativeControl, WgcStartedControl},
    Capture, CaptureConfig, CaptureOutput,
};

mod monitor;
mod source;
pub(crate) use monitor::{monitor_surface, wgc_monitor_range};
pub(crate) use source::validate_resume_source;
use source::Src;

mod util;
pub(crate) use util::{
    cap_err, even_capture_dimension, list_monitors, list_windows, observe_wgc_start,
};
use util::{capture_fps, ffmpeg_bin, ffprobe_bin};
use windows::Win32::Foundation::HWND;

/// Live Windows capture backend.
pub struct WindowsCapture;

impl WindowsCapture {
    pub fn new() -> Self {
        Self
    }
}

impl Capture for WindowsCapture {
    fn capture(&self, cfg: &CaptureConfig, stop: Arc<AtomicBool>) -> Result<CaptureOutput> {
        // WGC frames and the low-level mouse hook use physical per-monitor
        // coordinates. Hold this guard for every monitor lookup, Region crop,
        // and input-map calculation in this capture worker.
        let _dpi_context = crate::windows_runtime::enter_per_monitor_dpi_v2()
            .map_err(|error| cap_err("enter per-monitor DPI coordinate space", error))?;
        crate::windows_runtime::pin_process_mta()
            .map_err(|error| cap_err("initialize Windows capture runtime", error))?;
        // Open-ended capture: `None` = run until the external `stop` is set
        // (huge cap so only `stop` ends it); a concrete `duration_ms` is an upper
        // bound. The wait loop below polls `stop` 10×/s so `screen_record.stop` ends
        // the WGC capture promptly.
        let dur = cfg.duration_ms.unwrap_or(u64::MAX / 4);
        let fps = capture_fps(cfg.fps);

        let (src, parent_w, parent_h, parent_surface) = source::initial_source(cfg)?;
        source::configure_preview(cfg, src);

        let (w, h, surface, crop) = match cfg.region {
            Some(region) => {
                if !cfg.monitor_id.as_deref().is_some_and(|id| {
                    crate::region_display_source::region_guard_is_current(id, region)
                }) {
                    return Err(cap_err(
                        "capture the selected Region",
                        "the selected display changed before WGC started; choose the region again",
                    ));
                }
                if matches!(src, Src::Window(_)) {
                    return Err(cap_err(
                        "capture the selected Region",
                        "a Region must be bound to one exact monitor, not a window",
                    ));
                }
                let crop = NativePixelCrop::from_capture_region(region).ok_or_else(|| {
                    cap_err("capture the selected Region", "the native crop is invalid")
                })?;
                if crop.parent_size() != (parent_w, parent_h) {
                    return Err(cap_err(
                        "capture the selected Region",
                        "the selected display changed size before WGC started",
                    ));
                }
                let subsurface = parent_surface
                    .and_then(|surface| {
                        surface.subsurface_from_native_crop(crop, parent_w, parent_h)
                    })
                    .ok_or_else(|| {
                        cap_err(
                            "capture the selected Region",
                            "the selected display geometry no longer maps to the native crop",
                        )
                    })?;
                let (width, height) = crop.output_size();
                (
                    width,
                    height,
                    Some(subsurface.capture_surface()),
                    Some(crop),
                )
            }
            None => (parent_w, parent_h, parent_surface, None),
        };

        let out_dir = cfg.out_dir.trim_end_matches(['/', '\\']).to_string();
        std::fs::create_dir_all(&out_dir).map_err(|e| cap_err("create output dir", e))?;
        let path = format!("{out_dir}/source.mp4");

        // `stop` is the EXTERNAL flag passed in, not a fresh internal one:
        // it drives mic + input + the capture-window wait loop, so `screen_record.stop`
        // can end the capture before `dur`.

        // Start the mic in PARALLEL — it must NEVER gate the screen. Blocking up to 8 s
        // here for the mic to go "ready" starved the screen capture on a machine with no
        // input device (or a slow permission grant): a short clip captured nothing and a
        // long one lost its first ~8 s. The Record surface pre-warms the mic via `mic::warm`
        // so the first-frame audio race is handled up front; spawn and move on. No
        // input device → the mic thread returns Err → audio is None (handled at join).
        // The owner seals immediately after WGC's measured final-video boundary;
        // any early capture error drops it and performs best-effort native cleanup.
        let window_hwnd = match src {
            Src::Window(win) => Some(HWND(win.as_raw_hwnd())),
            Src::Monitor(_) => None,
        };
        let mic_gate = cfg
            .audio
            .then(|| Arc::new(crate::mic::MicRecordingGate::default()));
        let anchor = crate::windows_first_frame::WindowsFirstFrameAnchor::new(cfg.clock.clone())
            .with_mic_gate(mic_gate.clone());
        let (input, window_clicks) = crate::windows_input::start_deferred(
            cfg,
            window_hwnd,
            w,
            h,
            anchor.input_origin_cell(),
        )?;
        anchor.set_input_seed(input.seed_handle());
        let microphone_ready = Arc::new(AtomicBool::new(false));
        let mut mic_handle = if cfg.audio {
            let mic_path = format!("{out_dir}/mic.wav");
            Some(
                crate::mic_endpoint::spawn_microphone_capture_with_pause_gate(
                    mic_path,
                    cfg.microphone_source.clone(),
                    stop.clone(),
                    microphone_ready.clone(),
                    Instant::now(),
                    mic_gate,
                    cfg.microphone_level.clone(),
                    cfg.clock
                        .as_ref()
                        .and_then(|clock| clock.pause_gate().cloned()),
                ),
            )
        } else {
            None
        };
        let microphone_pause =
            crate::windows_continuous::microphone::MicrophonePauseOwner::register(
                cfg,
                &mut mic_handle,
                microphone_ready,
                stop.clone(),
            )?;

        let range = match src {
            Src::Monitor(_) => surface.and_then(wgc_monitor_range),
            Src::Window(_) => None,
        }
        .filter(|range| range.width == w && range.height == h);
        let accepted = WgcAcceptedCapture::new(
            Settings {
                width: w,
                height: h,
                fps: fps as f32,
                audio_rate: 48_000,
            },
            range,
        )?;
        let mut selected_window_segment_started = false;
        let current_wgc_timing = Arc::new(Mutex::new(None));
        let factory_wgc_timing = current_wgc_timing.clone();
        let mut start_wgc = |target: &Src,
                             destination: &Path,
                             reserved_start_ms: u64,
                             provisional: bool,
                             selected_crop: Option<NativePixelCrop>,
                             fit_to_recording: bool|
         -> Result<WgcStartedControl<LiveWgcControl>> {
            let started_origin = anchor.qpc_origin();
            let timed_clock = started_origin
                .map(|(start, origin)| {
                    origin
                        .reserved_boundary_hns(reserved_start_ms)
                        .map(|boundary| (start, origin, boundary))
                        .map_err(|error| cap_err("reserve WGC native sample clock", error))
                })
                .transpose()?;
            let first_frame = started_origin.is_none().then(|| anchor.clone());
            let source_lifecycle = cfg.source_lifecycle.clone();
            let timing = match started_origin {
                Some((start, _)) => {
                    crate::windows_wgc_timing::WgcTimingRecorder::new(start, fps, destination)
                }
                None => {
                    crate::windows_wgc_timing::WgcTimingRecorder::new_deferred(fps, destination)
                }
            };
            if !provisional {
                *factory_wgc_timing
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(timing.clone());
            }
            if !provisional && matches!(target, Src::Window(_)) {
                if let Some(lifecycle) = source_lifecycle.as_ref() {
                    if selected_window_segment_started {
                        lifecycle.arm_next_owned_segment(
                                "Windows Graphics Capture is watching the exact selected window for closure.",
                            );
                    } else {
                        lifecycle.arm_initial_selected_source(
                                "Windows Graphics Capture is watching the exact selected window for closure.",
                            );
                        selected_window_segment_started = true;
                    }
                }
            }
            let source_closed = Arc::new(AtomicBool::new(false));
            let source_epoch = source_lifecycle
                .as_ref()
                .map(|lifecycle| {
                    if provisional {
                        lifecycle.prepare_replacement().ok_or_else(|| {
                            cap_err(
                                "prepare replacement screen source",
                                "the recording ended before the new source was admitted",
                            )
                        })
                    } else {
                        Ok(lifecycle.current_epoch())
                    }
                })
                .transpose()?;
            let resume_activation_pending = Arc::new(AtomicBool::new(provisional));
            let picture_suspended = Arc::new(AtomicBool::new(false));
            let private_preview = provisional.then(|| {
                let preview = crate::active_capture_preview::ActiveCapturePreview::default();
                preview.enable();
                preview
            });
            let preview = if provisional {
                private_preview.as_ref()
            } else {
                cfg.active_preview.as_ref()
            };
            let effects = HandlerEffects {
                stop: stop.clone(),
                terminal_gate: cfg
                    .clock
                    .as_ref()
                    .and_then(|clock| clock.pause_gate().map(crate::PauseGate::closer)),
                readiness: cfg.readiness.clone(),
                source_lifecycle: source_lifecycle.clone(),
                window_clicks: (!fit_to_recording).then(|| window_clicks.clone()).flatten(),
                active_preview: cfg.active_preview.clone(),
                arm_window: !provisional && matches!(target, Src::Window(_)),
            };
            let flags = EncFlags {
                pause_gate: cfg
                    .clock
                    .as_ref()
                    .and_then(|clock| clock.pause_gate().cloned()),
                terminal_gate: (!provisional)
                    .then(|| {
                        cfg.clock
                            .as_ref()
                            .and_then(|clock| clock.pause_gate().map(crate::PauseGate::closer))
                    })
                    .flatten(),
                source_closed: source_closed.clone(),
                source_epoch,
                resume_activation_pending: resume_activation_pending.clone(),
                picture_suspended: picture_suspended.clone(),
                w,
                h,
                fps,
                path: destination.display().to_string(),
                crop: selected_crop,
                readiness: (!provisional).then(|| cfg.readiness.clone()).flatten(),
                source_lifecycle: (!provisional).then(|| source_lifecycle.clone()).flatten(),
                stop: if provisional {
                    Arc::new(AtomicBool::new(false))
                } else {
                    stop.clone()
                },
                timing: Some(timing.clone()),
                timed_clock,
                first_frame,
                window_clicks: (!provisional && !fit_to_recording)
                    .then(|| window_clicks.clone())
                    .flatten(),
                window_capture: matches!(target, Src::Window(_)),
                fit_to_recording,
                active_preview: preview.and_then(|preview| {
                    preview
                        .begin_segment()
                        .map(|generation| (preview.clone(), generation))
                }),
            };
            let preview_on_close = cfg.active_preview.clone();
            let control = match *target {
                Src::Monitor(m) => Handler::start_free_threaded(WcSettings::new(
                    m,
                    CursorCaptureSettings::WithoutCursor,
                    DrawBorderSettings::Default,
                    SecondaryWindowSettings::Default,
                    MinimumUpdateIntervalSettings::Default,
                    DirtyRegionSettings::Default,
                    ColorFormat::Rgba8,
                    flags,
                )),
                Src::Window(win) => Handler::start_free_threaded(WcSettings::new(
                    win,
                    CursorCaptureSettings::WithCursor,
                    DrawBorderSettings::Default,
                    SecondaryWindowSettings::Default,
                    MinimumUpdateIntervalSettings::Default,
                    DirtyRegionSettings::Default,
                    ColorFormat::Rgba8,
                    flags,
                )),
            }
            .map_err(|e| cap_err("start capture", e))?;
            if provisional {
                *factory_wgc_timing
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(timing.clone());
            }
            let skip_preview_clear = Arc::new(AtomicBool::new(provisional));
            let session_effects = if provisional {
                let callback = control.callback();
                let retirement_callback = control.callback();
                let halted = control.halt_handle();
                let activate_preview = skip_preview_clear.clone();
                let retire_preview = skip_preview_clear.clone();
                Some(SessionEffects::provisional(
                    move |retire_old| {
                        let mut handler = callback.lock();
                        if halted.load(Ordering::Acquire) {
                            return Err(cap_err("promote WGC session", "fresh capture stopped"));
                        }
                        handler.promote_effects(effects, retire_old)?;
                        activate_preview.store(false, Ordering::Release);
                        Ok(())
                    },
                    move |lifecycle| {
                        let mut handler = retirement_callback.lock();
                        if let Some(lifecycle) = lifecycle {
                            lifecycle.expect_segment_close();
                        }
                        handler.retire_effects();
                        retire_preview.store(true, Ordering::Release);
                    },
                    source_lifecycle.clone(),
                ))
            } else {
                let callback = control.callback();
                let skip = skip_preview_clear.clone();
                Some(SessionEffects::active(move |lifecycle| {
                    let mut handler = callback.lock();
                    if let Some(lifecycle) = lifecycle {
                        lifecycle.expect_segment_close();
                    }
                    handler.retire_effects();
                    skip.store(true, Ordering::Release);
                }))
            };
            let activation_callback = control.callback();
            let activation_closed = source_closed.clone();
            let activation_halted = control.halt_handle();
            let activation_pending = resume_activation_pending.clone();
            let activation_lifecycle = source_lifecycle.clone();
            let selected_window = matches!(target, Src::Window(_));
            let session_effects = session_effects.map(|effects| {
                effects.with_activation(move |report| {
                    let _handler = activation_callback.lock();
                    if activation_closed.load(Ordering::Acquire)
                        || activation_halted.load(Ordering::Acquire)
                    {
                        return Err(cap_err(
                            "finish Resume activation",
                            "the screen source closed",
                        ));
                    }
                    report()?;
                    if provisional {
                        if let (Some(lifecycle), Some(epoch)) =
                            (activation_lifecycle.as_ref(), source_epoch)
                        {
                            let _ = lifecycle.confirm_replacement(epoch, selected_window);
                        }
                    }
                    activation_pending.store(false, Ordering::Release);
                    Ok(())
                })
            });
            let rotation_callback = control.callback();
            let pause_callback = control.callback();
            let empty_callback = control.callback();
            let resume_callback = control.callback();
            let closing_callback = control.callback();
            let skip_on_close = skip_preview_clear.clone();
            Ok(WgcStartedControl::new(
                LiveWgcControl {
                    source_closed,
                    resume_activation_pending,
                    picture_suspended,
                    capture_halted: control.halt_handle(),
                    take_writer: Some(Box::new(move |at| pause_callback.lock().take_writer(at))),
                    take_empty_writer: Some(Box::new(move |at| {
                        empty_callback.lock().take_empty_writer(at)
                    })),
                    insert_writer: Some(Box::new(move |next| {
                        resume_callback.lock().insert_writer(next)
                    })),
                    rotate: Some(Box::new(move |next| {
                        rotation_callback.lock().rotate_writer(next)
                    })),
                    close: Some(Box::new(move |boundary| {
                        if !skip_on_close.load(Ordering::Acquire) {
                            if let Some(preview) = preview_on_close.as_ref() {
                                preview.clear_current_generation();
                            }
                        }
                        let timing = closing_callback.lock().current_timing();
                        let result = crate::windows_wgc_handler::stop_with_held_sample(
                            control,
                            boundary.unwrap_or_else(Instant::now),
                        );
                        if let Some(timing) = timing {
                            timing.control_stopped(Instant::now(), result.is_ok());
                            let _ = timing.persist();
                        }
                        result
                    })),
                    source_lifecycle: (!provisional).then_some(source_lifecycle).flatten(),
                    effects: session_effects,
                },
                accepted.clone(),
            ))
        };
        let (duration_ms, checkpoints, mut capture_warnings) =
            match Checkpoints::open(cfg.checkpoint.as_ref())? {
                Some(checkpoints) => {
                    let (duration, checkpoints, notes) = crate::windows_continuous::capture(
                        cfg,
                        &stop,
                        &anchor,
                        &accepted.settings,
                        checkpoints,
                        |destination, reserved_start_ms, fresh, selection| {
                            let (target, chosen_crop, fit_to_recording) =
                                source::select_for_wgc_start(
                                    cfg,
                                    src,
                                    (parent_w, parent_h),
                                    crop,
                                    fresh,
                                    selection,
                                )?;
                            let started = start_wgc(
                                &target,
                                destination,
                                reserved_start_ms,
                                fresh,
                                chosen_crop,
                                fit_to_recording,
                            )?;
                            let timing = current_wgc_timing
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .as_ref()
                                .cloned()
                                .ok_or_else(|| {
                                    cap_err("rotate recording writer", "capture timing missing")
                                })?;
                            Ok((started.control, timing))
                        },
                    )?;
                    (duration, Some(checkpoints), notes)
                }
                None => {
                    let mut control =
                        start_wgc(&src, Path::new(&path), 0, false, crop, false)?.control;
                    let Some((start, _)) = anchor.wait_started(&stop, || Ok(()))? else {
                        crate::windows_continuous::stop_capture(cfg, &stop, Instant::now());
                        let _ = control.close();
                        return Err(cap_err(
                            "capture screen",
                            "capture stopped before the first video frame arrived",
                        ));
                    };
                    while !stop.load(Ordering::Relaxed)
                        && start.elapsed() < Duration::from_millis(dur)
                    {
                        thread::sleep(Duration::from_millis(50));
                    }
                    let duration_ms =
                        u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
                    if let Some(lifecycle) = cfg.source_lifecycle.as_ref() {
                        lifecycle.expect_terminal_close();
                    }
                    control.close()?;
                    (duration_ms, None, Vec::new())
                }
            };
        crate::windows_continuous::stop_capture(cfg, &stop, Instant::now());
        let (cursor, mut clicks, scrolls, keys) = input.seal(duration_ms)?;
        let (source_path, verified_media) = if let Some(checkpoints) = checkpoints.as_ref() {
            let (source, media, mut notes) =
                checkpoints.stitch_after_screen_end(&ffmpeg_bin(), &ffprobe_bin())?;
            notes.append(&mut capture_warnings);
            crate::capture_notes::publish(std::path::Path::new(&out_dir), &notes);
            (source.display().to_string(), Some(media))
        } else {
            (path, None)
        };

        let mic_handle =
            mic_handle.or_else(|| microphone_pause.and_then(|owner| owner.take_worker()));
        let (audio, microphone_outcome) = crate::microphone_result::finish(cfg.audio, mic_handle);
        let coordinates = if let Some(window_clicks) = window_clicks {
            window_clicks.finish(duration_ms, &mut clicks)
        } else if cfg.window.is_some() {
            surface_coordinates::unavailable_window_rdevin_input(cursor, &mut clicks, scrolls)
        } else {
            surface_coordinates::map_rdevin_input(surface, w, h, cursor, &mut clicks, scrolls)
        };
        let events = EventTrack {
            duration_ms,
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
            cursor: coordinates.cursor,
            cursor_correlation: coordinates.correlation,
            clicks,
            scrolls: coordinates.scrolls,
            keys,
        };
        Ok(CaptureOutput {
            source_video: source_path,
            events,
            camera_artifact: None,
            webcam_video: None,
            audio,
            microphone_outcome,
            settings: Settings {
                width: w,
                height: h,
                fps: fps as f32,
                audio_rate: 48_000,
            },
            capture_quality: None,
            verified_media,
        })
    }
}
