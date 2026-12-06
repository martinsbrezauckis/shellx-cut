//! ScreenCaptureKit video and rdevin input; region pixels and input share one native crop.
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use record_core::{error_codes, EventTrack, Monitor as RMonitor, RecordError, Result, Settings};

use crate::active_capture_preview::{
    ActiveCapturePreview, ControllerExclusionStatus, RecursionStatus,
};
use crate::macos_output_probe::probe_dims;
use crate::macos_region_capture::verified_region_output_size;
use crate::macos_region_terminal::RegionTerminalNote;
use crate::macos_screen_writer::{private_stage, NativeSegment, ScreenWriter};
use crate::macos_system_tap::SystemAudioTap;
use crate::{
    checkpoint::Checkpoints, Capture, CaptureConfig, CaptureOutput, MonitorInfo, WindowInfo,
};

// ScreenCaptureKit (the Mac counterpart to windows-capture/WGC). The whole module is
// cfg(all(target_os="macos", feature="capture-macos")) so the screencapturekit dep is
// always present here — no per-item cfg needed.
use screencapturekit::error::{SCError, SCStreamErrorCode};
use screencapturekit::prelude::*;

/// A failed start or early return must not leave an old frame attached to a
/// live capture reservation. Explicit Stop clears before output finalization.
struct PreviewClearGuard(Option<ActiveCapturePreview>);

impl PreviewClearGuard {
    fn clear(&mut self) {
        if let Some(preview) = self.0.take() {
            preview.clear_current_generation();
        }
    }
}

impl Drop for PreviewClearGuard {
    fn drop(&mut self) {
        self.clear();
    }
}

/// SCK requires CoreGraphics to be initialised before `SCShareableContent` is touched
/// off the main thread, else it aborts with CGS_REQUIRE_INIT. The crate ships a tiny
/// C shim for exactly this; call it once at the top of every SCK entry point.
pub(crate) fn sck_init_cg() {
    extern "C" {
        fn sc_initialize_core_graphics();
    }
    // SAFETY: the shim takes no arguments, retains no Rust state, and is designed
    // to be called repeatedly before ScreenCaptureKit entry points.
    unsafe { sc_initialize_core_graphics() }
}

fn one_based_index(position: usize) -> Option<u32> {
    u32::try_from(position).ok()?.checked_add(1)
}

/// Enumerate on-screen application windows for the in-app picker (the Mac arm of
/// [`crate::list_windows`], mirroring windows.rs). Real top-level app windows only:
/// titled, layer 0 (skips the menubar/Dock/desktop overlays), not our own process.
/// Minimized windows are KEPT because SCWindow still lists them. Needs
/// Screen-Recording TCC consent, else SCK returns an empty/partial set.
pub(crate) fn list_windows() -> Vec<WindowInfo> {
    sck_init_cg();
    let Ok(content) = SCShareableContent::get() else {
        return Vec::new();
    };
    // Per-element accessors, NOT the batched .snapshot() — snapshot() in screencapturekit
    // v8.0.0 indexes a zero-len Vec and PANICS the moment there is any real content (i.e.
    // once Screen-Recording TCC is granted).
    // Only an explicit marker from the immediate Tauri parent admits a parent
    // as our controller. An adopted engine must not hide its Terminal or an
    // unrelated launcher merely because it happens to be the OS parent.
    let self_pid = std::process::id() as i32;
    let controller_owner_pid = crate::macos_capture_target::admitted_controller_owner_pid();
    let mut out: Vec<WindowInfo> = Vec::new();
    for w in content.windows() {
        if w.window_layer() != 0 {
            continue; // normal app windows live on layer 0
        }
        let title = match w.title() {
            Some(t) if !t.trim().is_empty() => t.trim().to_string(),
            _ => continue,
        };
        let app = w.owning_application();
        if app
            .as_ref()
            .map(|a| a.process_id())
            .is_some_and(|p| p == self_pid || Some(p) == controller_owner_pid)
        {
            continue; // never offer cutd or the admitted owning Tauri shell
        }
        let app_name = app.map(|a| a.application_name()).unwrap_or_default();
        out.push(WindowInfo {
            id: crate::window_target::macos_window_id(w.window_id()),
            title,
            app: app_name,
        });
    }
    out
}

/// Enumerate displays for the in-app monitor picker (the Mac arm of
/// [`crate::list_monitors`]). 1-based index matches `CaptureConfig.monitor`; the
/// capture path maps that back to the same SCShareableContent display ordering.
pub(crate) fn list_monitors_checked() -> Result<Vec<MonitorInfo>> {
    sck_init_cg();
    let content = SCShareableContent::get()
        .map_err(|e| cap_err("SCShareableContent::get", format!("{e:?}")))?;
    // Per-element accessors, NOT .snapshot() (panics on real content in v8.0.0 — see
    // list_windows).
    Ok(content
        .displays()
        .iter()
        .enumerate()
        .filter_map(|(pos, d)| {
            // A later region picker must bind the exact native ScreenCaptureKit
            // display id. Keep the legacy picker row, but never substitute an
            // ordinal/title/geometry value if that identity is unavailable.
            let id = crate::macos_monitor_target::monitor_id(d);
            let index = one_based_index(pos)?;
            let (width, height) = (d.width(), d.height());
            Some(MonitorInfo {
                id,
                index,
                name: format!("Display {index} ({width}×{height})"),
                width,
                height,
                primary: pos == 0, // SCK lists the main display first (best-effort)
            })
        })
        .collect())
}

fn ffprobe_bin() -> String {
    std::env::var("SHELLX_RECORD_FFPROBE").unwrap_or_else(|_| "ffprobe".to_string())
}
fn ffmpeg_bin() -> String {
    std::env::var("SHELLX_RECORD_FFMPEG").unwrap_or_else(|_| "ffmpeg".to_string())
}

pub(super) fn cap_err(ctx: &str, e: impl std::fmt::Display) -> RecordError {
    RecordError::new(error_codes::CAPTURE, ctx, e.to_string()).with_action(
        "grant Screen Recording + Accessibility in System Settings; check \
         `ffmpeg -f avfoundation -list_devices true -i \"\"`",
    )
}

fn requested_fps(fps: f64) -> u32 {
    record_core::backend_fps_v1(fps)
}

/// ScreenCaptureKit reports many terminal conditions through one error
/// callback. Only these typed variants identify the exact selected window as
/// gone; permission, user Stop, system teardown, encoder, and disk errors are
/// intentionally not source loss.
pub(super) fn selected_window_source_lost(error: &SCError) -> bool {
    matches!(
        error,
        SCError::WindowNotFound(_)
            | SCError::SCStreamError {
                code: SCStreamErrorCode::NoCaptureSource,
                ..
            }
    )
}

pub(super) fn recording_stream_config(
    width: u32,
    height: u32,
    fps: u32,
    capture_cursor: bool,
) -> SCStreamConfiguration {
    SCStreamConfiguration::new()
        .with_width(width)
        .with_height(height)
        .with_shows_cursor(capture_cursor)
        // Without a minimum frame interval, macOS 26 can emit only a short
        // initial burst for a static desktop. The checkpoint journal then
        // truthfully rejects the mismatched wall-clock interval on stitch.
        .with_fps(fps)
}

/// RAII guard that keeps the display awake + powered ON for a screen capture.
///
/// ScreenCaptureKit fails the recording with "failure to process first sample
/// buffer" (surfaced earlier as a bogus "no output file") when the display is
/// asleep/blanked — exactly what happens when the machine has been idle or the user
/// walks away mid-recording. A screen recorder must not depend on someone watching
/// the screen, so for the whole capture we hold an IOKit display-sleep assertion via
/// the always-present `/usr/bin/caffeinate` (no extra crate): `-u` wakes a dimmed
/// display (and the synchronous `-t 1` doubles as a settle so the panel is up before
/// SCK grabs frame 0), then a held `caffeinate -d -w <this pid>` child prevents it
/// sleeping again until this guard drops, or this process ends even by kill -9.
struct DisplayAwake(Option<std::process::Child>);

impl Drop for DisplayAwake {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn keep_display_awake() -> DisplayAwake {
    // Wake the display synchronously (turns it back on if it had blanked); the brief
    // 1 s blocks until the assertion is in effect, giving the panel time to come up.
    let _ = start_caffeinate(&["-u", "-t", "1"]).map(|mut wake| wake.wait());
    let pid = std::process::id().to_string();
    DisplayAwake(start_caffeinate(&["-d", "-w", &pid]).ok())
}

/// Start `caffeinate` under the engine's start lock (`process_start`).
#[allow(clippy::disallowed_methods)]
fn start_caffeinate(args: &[&str]) -> std::io::Result<std::process::Child> {
    let mut command = Command::new("caffeinate");
    command.args(args);
    cut_media::process_start::exclusive(|| command.spawn())
}

/// Live macOS capture backend.
pub struct MacCapture;

impl MacCapture {
    pub fn new() -> Self {
        Self
    }
}

impl Capture for MacCapture {
    fn capture(&self, cfg: &CaptureConfig, stop: Arc<AtomicBool>) -> Result<CaptureOutput> {
        // The external `stop` flag is shared with screen, mic, and input capture.
        // With no duration, capture remains open until that flag is set. A bounded
        // capture stops at its deadline. The spawned screen process is interrupted
        // and finalized on either path, matching the Linux capture lifecycle.
        let fps = requested_fps(cfg.fps);

        let out_dir = cfg.out_dir.trim_end_matches('/').to_string();
        let path = format!("{out_dir}/source.mp4");

        // Keep the screen awake + on for the entire capture (held until this fn returns)
        // so SCK always has frames to record — see [`DisplayAwake`]. This is the fix for
        // the "recording produced an error" seen when the machine had gone idle.
        let _display_awake = keep_display_awake();

        // The capture stream delivers samples for the whole take. File writers
        // rotate independently, so checkpoint completion cannot freeze capture.
        sck_init_cg();
        // The active screen writer stays video-only. The target
        // owner builds the exact display/window filter without opening a
        // second ScreenCaptureKit stream for controller state or metering.
        let (
            filter,
            requested_w,
            requested_h,
            surface,
            stream_config,
            region_output,
            window_clicks,
            selected_monitor_id,
            region_mode,
        ) = crate::macos_capture_target::prepare_capture_target(cfg, fps)?;
        std::fs::create_dir_all(&out_dir).map_err(|e| cap_err("create output dir", e))?;

        let preview = cfg.active_preview.clone();
        if let Some(preview) = preview.as_ref() {
            preview.set_controller_safety(
                RecursionStatus::Possible,
                if cfg.window.is_some() {
                    ControllerExclusionStatus::NotApplicable
                } else {
                    ControllerExclusionStatus::NotConfirmed
                },
            );
            preview.enable();
        }
        let preview_generation = preview
            .as_ref()
            .and_then(ActiveCapturePreview::begin_segment);
        let mut preview_clear = PreviewClearGuard(preview.clone());

        let source = Arc::new(crate::macos_segments::SourceStatus::new());
        let pause_gate = cfg
            .clock
            .as_ref()
            .and_then(crate::CaptureClock::pause_gate)
            .cloned();
        // A later explicit Resume may choose Region even when Start did not.
        let mut region_terminal = RegionTerminalNote::new(&out_dir);
        let stream_admission = Arc::new(std::sync::RwLock::new(true));
        let delegate = crate::macos_segments::stream_callbacks(
            cfg,
            &stop,
            &source,
            &window_clicks,
            cfg.region.map(|_| region_terminal.sink()),
            stream_admission.clone(),
            cfg.source_lifecycle
                .as_ref()
                .map(|lifecycle| lifecycle.current_epoch()),
        );
        let mut stream = SCStream::new_with_delegate(&filter, &stream_config, delegate);
        let mut checkpoints = Checkpoints::open(cfg.checkpoint.as_ref())?;
        let segment = checkpoints
            .as_mut()
            .map(|owner| owner.begin(0))
            .transpose()?;
        let writer_stage = cfg
            .checkpoint
            .as_ref()
            .map(private_stage)
            .transpose()
            .map_err(|e| cap_err("reserve screen writer", e))?;
        let segment_path = writer_stage
            .as_ref()
            .map(|stage| stage.path())
            .unwrap_or(std::path::Path::new(&path));
        let native = NativeSegment::new(segment_path, requested_w, requested_h, fps)
            .map_err(|e| cap_err("create screen writer", e))?;
        let writer = match pause_gate.clone() {
            Some(gate) => ScreenWriter::with_pause_gate(native, Some(gate)),
            None => ScreenWriter::new(native),
        };
        writer.set_recording_limit_ms(cfg.duration_ms);
        let region_mode = region_mode.map(|mode| {
            crate::macos_region_mode::RegionModeGuard::new(
                mode,
                stop.clone(),
                writer.clone(),
                region_terminal.sink(),
            )
            .with_pause_gate(pause_gate.clone())
        });
        crate::macos_readiness::attach_screen_writer_observer_with_clock(
            &mut stream,
            cfg.readiness.clone(),
            preview
                .clone()
                .zip(preview_generation)
                .map(|(preview, generation)| (preview, generation, Instant::now())),
            window_clicks.clone(),
            region_mode.clone(),
            writer.clone(),
            cfg.clock.clone(),
            source.clone(),
            stream_admission.clone(),
        )
        .map_err(|error| cap_err("attach ScreenCaptureKit frame observer", error))?;
        // Arm Window input before SCK can synchronously deliver its first sample.
        let window_start = crate::macos_input::arm_window_start(window_clicks.as_ref(), cfg);
        let input_source_change = crate::macos_input::SourceInputChange::new(cfg.window.is_some());
        let current = region_mode.as_ref().is_none_or(|m| m.prestart_current());
        if !current {
            region_terminal.discard_without_take();
            return Err(cap_err("start selected area recording", "the selected display changed before ScreenCaptureKit started; choose the area again"));
        }
        stream
            .start_capture()
            .map_err(|e| {
                if cfg.region.is_some() {
                    RecordError::new(
                        error_codes::CAPTURE,
                        "start selected area recording",
                        format!("{e:?}"),
                    )
                    .with_action("allow Screen Recording for ShellX Cut in macOS Privacy settings, then choose the area again")
                } else {
                    cap_err("start ScreenCaptureKit capture", format!("{e:?}"))
                }
            })?;
        // Display/Region retain their post-acceptance clock policy. Window
        // input does not open until start_capture successfully accepts output.
        let (start, listener) = crate::macos_input::start(
            &mut stream,
            cfg,
            window_clicks.clone(),
            window_start,
            &input_source_change,
        )?;
        writer.set_origin(start);
        let mic_ready = Arc::new(AtomicBool::new(false));
        let mic_handle = cfg.audio.then(|| {
            crate::macos_segments::spawn_microphone(
                cfg,
                &out_dir,
                stop.clone(),
                mic_ready.clone(),
                start,
                pause_gate.clone(),
            )
        });
        // Desktop/system audio runs through the Core Audio process tap (mac_systemaudio.mm),
        // started in parallel with the video. Returns an opaque ctx pointer (null on failure). A
        // failure must NOT take down the running video capture — we just log + carry on mic-only.
        // The pointer is used + freed on THIS thread only (raw, not Send — never moved off-thread).
        let mut sys_tap = if cfg.system_audio {
            let tap = SystemAudioTap::start_with_pause_gate(start, pause_gate.clone());
            let _ = std::fs::write(
                format!("{out_dir}/sysaudio.debug"),
                format!("coreaudio_tap_started={}\n", tap.is_some()),
            );
            tap
        } else {
            None
        };

        let system_ready = sys_tap.is_some();
        let done = crate::macos_segments::record(crate::macos_segments::SegmentRun {
            stream: &mut stream,
            stream_admission,
            fresh_frame: crate::macos_segments::FreshFrame::new(
                filter.clone(),
                stream_config.clone(),
                writer.clone(),
                cfg.clock.clone(),
                source.clone(),
                region_mode.clone(),
            ),
            region_mode,
            writer,
            writer_stage,
            writer_size: (requested_w, requested_h, fps),
            segment,
            checkpoints: &mut checkpoints,
            start,
            cfg,
            stop: &stop,
            source: &source,
            source_owner: &source,
            region_terminal: region_terminal.sink(),
            input_source_change: input_source_change.clone(),
            resume_monitor_id: selected_monitor_id.as_deref(),
            audio_ready: &|stream| match stream {
                crate::RecordingStream::MicrophoneAudio => {
                    mic_ready.load(Ordering::Acquire)
                        && mic_handle
                            .as_ref()
                            .is_some_and(|handle| !handle.is_finished())
                }
                crate::RecordingStream::SystemAudio => system_ready,
                _ => false,
            },
            sys_tap: &mut sys_tap,
            input: listener,
            out_dir: std::path::Path::new(&out_dir),
            clear_preview: &mut || preview_clear.clear(),
            ffmpeg: ffmpeg_bin(),
            ffprobe: ffprobe_bin(),
        })?;
        let (duration_ms, sealed_input) = (done.duration_ms, done.sealed_input);
        let mut notes = done.notes;
        // The sound is frozen at the video boundary; publish it before the
        // stitch so a stitch failure cannot take the system sound with it.
        crate::macos_system_audio::publish_stopped_tap(
            std::path::Path::new(&out_dir),
            done.stopped_system_audio,
            done.spool,
        );
        let (source_path, verified_media) = if let Some(owner) = checkpoints.as_ref() {
            let (source, media, stitch_notes) =
                owner.stitch_after_screen_end(&ffmpeg_bin(), &ffprobe_bin())?;
            notes.extend(stitch_notes);
            (source.display().to_string(), Some(media))
        } else {
            (path.clone(), None)
        };
        if let Some(note) = region_terminal.note() {
            notes.push(note);
        }
        crate::capture_notes::publish(std::path::Path::new(&out_dir), &notes);
        region_terminal.published_with_take();

        let (audio, microphone_outcome) = crate::microphone_result::finish(cfg.audio, mic_handle);
        // Region must measure its saved frame. Legacy display/window retain their
        // configured-size fallback if ffprobe is unavailable.
        let observed_dimensions = probe_dims(&source_path, &ffprobe_bin());
        let (w, h) = if region_output {
            verified_region_output_size((requested_w, requested_h), observed_dimensions)?
        } else {
            observed_dimensions.unwrap_or((requested_w, requested_h))
        };
        let (coordinates, clicks, keys) = crate::macos_input::map_finished(
            sealed_input,
            window_clicks.as_ref(),
            surface,
            &input_source_change,
            (w, h),
            duration_ms,
        );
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

#[cfg(test)]
mod tests {
    use super::{recording_stream_config, requested_fps, selected_window_source_lost};
    use screencapturekit::error::{SCError, SCStreamErrorCode};

    #[test]
    fn recording_stream_config_preserves_requested_static_desktop_rate() {
        let config = recording_stream_config(1920, 1080, requested_fps(29.6), false);
        assert_eq!(config.fps(), 30);
        assert!(!config.shows_cursor());
        assert!(recording_stream_config(1920, 1080, 30, true).shows_cursor());
        assert_eq!(requested_fps(0.0), 1);
    }

    #[test]
    fn only_typed_selected_window_disappearance_is_source_loss() {
        assert!(selected_window_source_lost(&SCError::WindowNotFound(
            "fixture window".into()
        )));
        assert!(selected_window_source_lost(&SCError::SCStreamError {
            code: SCStreamErrorCode::NoCaptureSource,
            message: None,
        }));
        assert!(!selected_window_source_lost(&SCError::SCStreamError {
            code: SCStreamErrorCode::UserStopped,
            message: None,
        }));
        assert!(!selected_window_source_lost(&SCError::CaptureStartFailed(
            "encoder failure".into()
        )));
    }
}
