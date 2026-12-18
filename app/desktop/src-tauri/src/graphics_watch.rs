//! A native timer survives a stalled editor. Check that the view can run a
//! frame and draw a fresh pixel, without sampling any project or screen data.
//! This detects a stalled drawing path, not every compositor or display fault.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;
use tauri::{AppHandle, Manager, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use crate::{close_guard, engine_watch, update_state, EngineState, EngineStatus};

const INTERVAL: Duration = Duration::from_secs(5);
const MISSED_LIMIT: u8 = 6;

// Use the next poll to read the result. A timer or a JS reply alone could
// keep working even if frames never run. One outstanding frame per document.
const PROBE: &str = r#"(() => {
    if (document.hidden) return "hidden";
    if (location.protocol !== "http:") return "waiting";
    const key = Symbol.for("shellx-cut.draw-check");
    const previous = window[key];
    if (previous === "waiting") return previous;
    window[key] = "waiting";
    requestAnimationFrame(() => {
        window[key] = "failed";
        const canvas = document.createElement("canvas");
        canvas.width = canvas.height = 1;
        const pen = canvas.getContext("2d");
        if (!pen) return;
        pen.fillRect(0, 0, 1, 1);
        if (pen.getImageData(0, 0, 1, 1).data[3] === 255) window[key] = "drawn";
    });
    return previous === "drawn" ? "drawn" : "waiting";
})()"#;

#[derive(Default)]
struct Watch {
    missed: u8,
    offered: bool,
}

impl Watch {
    fn check(&mut self, reply: &str) -> bool {
        match reply {
            r#""drawn""# => *self = Self::default(),
            r#""hidden""# => self.missed = 0,
            _ => {
                self.missed = self.missed.saturating_add(1);
                if self.missed >= MISSED_LIMIT && !self.offered {
                    self.offered = true;
                    return true;
                }
            }
        }
        false
    }
}

fn ready(app: &AppHandle) -> bool {
    !engine_watch::ending()
        && !close_guard::closing(app)
        && app
            .state::<EngineStatus>()
            .0
            .lock()
            .is_ok_and(|status| matches!(*status, EngineState::Wired { ui: true, .. }))
        && !app.state::<update_state::UpdateService>().installing()
}

fn active(window: &WebviewWindow) -> bool {
    #[cfg(windows)]
    let focused = crate::windows_quit::require_active_main(window).is_ok();
    #[cfg(not(windows))]
    let focused = window.is_focused().unwrap_or(false);
    focused
        && ready(window.app_handle())
        && window.is_visible().unwrap_or(false)
        && !window.is_minimized().unwrap_or(true)
}

// Keep at most one evaluation outstanding, including when a web process
// stops answering. A late reply can still report recovery on a later tick.
fn probe(window: &WebviewWindow, pending: &mut Option<Receiver<String>>) -> String {
    let rx = if let Some(rx) = pending.take() {
        rx
    } else {
        let (tx, rx) = mpsc::channel();
        if window
            .eval_with_callback(PROBE, move |result| {
                let _ = tx.send(result);
            })
            .is_err()
        {
            return String::new();
        }
        rx
    };
    match rx.recv_timeout(Duration::from_millis(250)) {
        Ok(reply) => reply,
        Err(RecvTimeoutError::Disconnected) => String::new(),
        Err(RecvTimeoutError::Timeout) => {
            *pending = Some(rx);
            String::new()
        }
    }
}

pub(crate) fn start(window: WebviewWindow) {
    let spawned = std::thread::Builder::new()
        .name("graphics-watch".into())
        .spawn(move || {
            let app = window.app_handle();
            let mut watch = Watch::default();
            let mut pending: Option<Receiver<String>> = None;
            while !engine_watch::ending() {
                std::thread::sleep(INTERVAL);
                if !active(&window) {
                    watch.missed = 0;
                    continue;
                }
                let reply = probe(&window, &mut pending);
                if watch.check(&reply) {
                    if !active(&window) {
                        watch = Watch::default();
                        continue;
                    }
                    offer_restart(app);
                }
            }
        });
    if let Err(error) = spawned {
        eprintln!("[shellx-cut] cannot watch the editor window: {error}");
    }
}

fn offer_restart(app: &AppHandle) {
    eprintln!("[shellx-cut] no drawing response from the active editor window");
    let accepted = app.dialog()
        .message("The editor window may be blank or frozen. You can wait for it to respond or restart ShellX Cut. Unsaved changes may be lost.")
        .title("ShellX Cut is not drawing")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom("Restart ShellX Cut".into(), "Keep waiting".into()))
        .blocking_show();
    if accepted {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            // Tauri cannot veto a restart in ExitRequested. Complete the same
            // recording save and export questions as Quit *before* requesting it.
            if ready(&handle)
                && close_guard::guard_close(&handle, restart) == close_guard::Decision::Close
            {
                close_guard::release_and_close(&handle, restart);
            }
        });
    }
}

fn restart(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    crate::update_appimage::stop_descriptor_inheritance();
    app.request_restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_question_per_stall_until_a_frame_draws() {
        let mut watch = Watch::default();
        for failure in ["", r#""waiting""#, "null"] {
            for _ in 1..MISSED_LIMIT {
                assert!(!watch.check(failure));
            }
            assert!(watch.check(failure));
            assert!(!watch.check(r#""hidden""#));
            for _ in 0..300 {
                assert!(!watch.check(failure));
            }
            assert!(!watch.check(r#""drawn""#));
        }
    }

    #[test]
    fn background_time_and_short_stalls_do_not_accumulate() {
        let mut watch = Watch::default();
        for reply in [r#""hidden""#, r#""drawn""#].into_iter().cycle().take(6) {
            for _ in 1..MISSED_LIMIT {
                assert!(!watch.check(""));
            }
            assert!(!watch.check(reply));
        }
    }
}
