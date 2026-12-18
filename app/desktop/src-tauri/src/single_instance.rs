//! One ShellX Cut window per user, as desktop editors do.
//!
//! Opening the app (a shortcut, the Start menu, the Dock, a command line)
//! while it already runs used to start a second window process that adopted
//! the first one's engine as an "external" engine: two windows on one
//! project, the second without the close guard or recording ownership. That
//! was never a designed feature (the engine's several UI clients are for a
//! browser tab next to the app and for tests). Now a second launch brings the
//! running window to the front and ends; a project path given to it
//! (`ShellX Cut <folder>.cutproj`) is opened in that window, the same way the
//! first launch opens one.
//!
//! An isolated state home (`SHELLX_CUT_HOME`, used by tests and portable
//! copies) is its own world: such a launch is not tied to the ordinary one.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager, Runtime, UserAttentionType};

const FOCUS_WAIT_LIMIT: Duration = Duration::from_millis(300);
const FOCUS_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The project path the app was started with, until the window takes it.
#[derive(Default)]
pub struct LaunchProject(Mutex<Option<String>>);

/// The first argument naming an existing `.cutproj` folder, resolved
/// against `base` and returned as an absolute path (the window hands it to
/// the engine, which runs in another folder).
pub(crate) fn project_argument_in<I, S>(base: &Path, args: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().find_map(|arg| {
        let path = base.join(arg.as_ref());
        let named = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cutproj"));
        (named && path.is_absolute() && path.is_dir()).then(|| path.display().to_string())
    })
}

/// As [`project_argument_in`], for this process's own arguments.
pub(crate) fn project_argument<I, S>(args: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let base = std::env::current_dir().ok()?;
    project_argument_in(&base, args)
}

/// The project a second launch named. A relative name means the folder that
/// launch ran in, not this process's: it is resolved there and passed on as
/// an absolute path.
pub(crate) fn second_launch_project(argv: &[String], cwd: &str) -> Option<String> {
    project_argument_in(Path::new(cwd), argv.iter().skip(1))
}

/// Whether this launch takes part in the one-window rule.
pub(crate) fn applies() -> bool {
    std::env::var_os("SHELLX_CUT_HOME").is_none_or(|home| home.is_empty())
}

/// The Mac plugin forwards ordinary launches, but socket errors let startup
/// continue. Forced launches can also share an isolated home that skips the
/// plugin. Lock the discovery directory itself, so alternate spellings of a
/// home agree and no stale lock file needs removal. Tauri has initialized
/// plugins at build time, but creates windows and runs setup only in run().
#[cfg(target_os = "macos")]
pub(crate) fn claim_desktop_home() -> Option<std::fs::File> {
    let discovery = crate::engine_stop::discovery_path();
    let Some(home) = discovery.as_deref().and_then(Path::parent) else {
        eprintln!("[shellx-cut] cannot identify the desktop state folder");
        return None;
    };
    match lock_desktop_home(home) {
        Ok(owner) => Some(owner),
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
            eprintln!("[shellx-cut] another window owns this desktop state folder");
            None
        }
        Err(error) => {
            eprintln!("[shellx-cut] cannot lock the desktop state folder: {error}");
            None
        }
    }
}

#[cfg(target_os = "macos")]
fn lock_desktop_home(home: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(home)?;
    let owner = std::fs::File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(home)?;
    owner.try_lock()?;
    Ok(owner)
}

/// The one shared path that asks the system to restore, show, and focus the
/// main window without moving, resizing, or closing anything.
pub(crate) fn ask_window_to_front<R: Runtime>(window: &tauri::WebviewWindow<R>) {
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowReadback {
    pub focused: bool,
    pub minimized: bool,
    pub visible: bool,
}

impl WindowReadback {
    fn is_in_front(self) -> bool {
        self.visible && !self.minimized && self.focused
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct FocusWindowReply {
    pub in_front: bool,
    pub attention_requested: bool,
    pub focused: Option<bool>,
    pub visible: Option<bool>,
    pub minimized: Option<bool>,
    pub reason: String,
}

pub(crate) trait WindowFrontOps {
    fn ask_to_front(&mut self);
    fn read_state(&self) -> Result<WindowReadback, String>;
    fn request_attention(&mut self) -> Result<(), String>;
}

struct TauriWindowFrontOps<'a> {
    window: &'a tauri::WebviewWindow,
}

impl WindowFrontOps for TauriWindowFrontOps<'_> {
    fn ask_to_front(&mut self) {
        ask_window_to_front(self.window);
    }

    fn read_state(&self) -> Result<WindowReadback, String> {
        let focused = self
            .window
            .is_focused()
            .map_err(|_| "The app window focus state is unavailable.".to_string())?;
        let minimized = self
            .window
            .is_minimized()
            .map_err(|_| "The app window minimized state is unavailable.".to_string())?;
        let visible = self
            .window
            .is_visible()
            .map_err(|_| "The app window visibility is unavailable.".to_string())?;
        Ok(WindowReadback {
            focused,
            minimized,
            visible,
        })
    }

    fn request_attention(&mut self) -> Result<(), String> {
        self.window
            .request_user_attention(Some(UserAttentionType::Informational))
            .map_err(|_| "Could not request user attention for the app window.".to_string())
    }
}

pub(crate) async fn focus_window_with_ops<W: WindowFrontOps>(
    ops: &mut W,
    max_wait: Duration,
    poll_interval: Duration,
) -> FocusWindowReply {
    let before = ops.read_state();
    let mut reask_after_restore = before
        .as_ref()
        .is_ok_and(|state| state.minimized || !state.visible);
    ops.ask_to_front();

    let deadline = Instant::now() + max_wait;
    loop {
        if let Ok(state) = ops.read_state() {
            if state.is_in_front() {
                return FocusWindowReply {
                    in_front: true,
                    attention_requested: false,
                    focused: Some(true),
                    visible: Some(true),
                    minimized: Some(false),
                    reason: "The ShellX Cut window is visible and focused in front.".to_string(),
                };
            }
            if reask_after_restore && state.visible && !state.minimized {
                reask_after_restore = false;
                ops.ask_to_front();
            }
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let step = if poll_interval.is_zero() {
            remaining
        } else {
            remaining.min(poll_interval)
        };
        tokio::time::sleep(step).await;
    }

    let final_state = ops.read_state();
    if let Ok(state) = final_state {
        if state.is_in_front() {
            return FocusWindowReply {
                in_front: true,
                attention_requested: false,
                focused: Some(true),
                visible: Some(true),
                minimized: Some(false),
                reason: "The ShellX Cut window is visible and focused in front.".to_string(),
            };
        }
        let attention_requested = ops.request_attention().is_ok();
        let attention_note = if attention_requested {
            "; attention was requested on the window."
        } else {
            "; attention could not be requested."
        };
        let reason = if state.minimized {
            format!("The ShellX Cut window remained minimized after asking the system to restore it{attention_note}")
        } else if !state.visible {
            format!("The ShellX Cut window remained hidden after asking the system to show it{attention_note}")
        } else {
            format!("The system kept another window in focus and did not bring the ShellX Cut window to the front{attention_note}")
        };
        FocusWindowReply {
            in_front: false,
            attention_requested,
            focused: Some(state.focused),
            visible: Some(state.visible),
            minimized: Some(state.minimized),
            reason,
        }
    } else {
        let attention_requested = ops.request_attention().is_ok();
        let attention_note = if attention_requested {
            " Attention was requested on the window."
        } else {
            ""
        };
        FocusWindowReply {
            in_front: false,
            attention_requested,
            focused: None,
            visible: None,
            minimized: None,
            reason: format!(
                "The ShellX Cut window state could not be read back after asking the system to focus it.{attention_note}"
            ),
        }
    }
}

fn authorize_main_window(window: &tauri::WebviewWindow) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Only the main app window can be brought to the front.".into());
    }
    let selected = {
        let state = window
            .try_state::<crate::EngineStatus>()
            .ok_or("The app connection is unavailable.")?;
        let state = state
            .0
            .lock()
            .map_err(|_| "The app connection is unavailable.")?;
        match &*state {
            crate::EngineState::Wired { url, ui: true, .. } => crate::validated_engine_origin(url)
                .map_err(|_| "The app connection is unavailable.")?,
            _ => return Err("The app connection is unavailable.".into()),
        }
    };
    let current = window.url().map_err(|_| "The app view is unavailable.")?;
    if current.origin().ascii_serialization() != selected {
        return Err("Only the connected app can bring the window to the front.".into());
    }
    Ok(())
}

/// Ask the desktop shell to bring the main window to the front and read back
/// honestly whether it became visible and focused.
#[tauri::command]
pub(crate) async fn focus_main_window(
    window: tauri::WebviewWindow,
) -> Result<FocusWindowReply, String> {
    authorize_main_window(&window)?;
    let mut ops = TauriWindowFrontOps { window: &window };
    Ok(focus_window_with_ops(&mut ops, FOCUS_WAIT_LIMIT, FOCUS_POLL_INTERVAL).await)
}

/// Bring the running window forward and hand it the project a second launch
/// named. Runs in the first process, called by the single-instance plugin.
pub(crate) fn on_second_launch<R: Runtime>(app: &AppHandle<R>, argv: Vec<String>, cwd: &str) {
    if let Some(window) = app.get_webview_window("main") {
        ask_window_to_front(&window);
    }
    if let Some(path) = second_launch_project(&argv, cwd) {
        let _ = app.emit_to(
            "main",
            "cut:open-project",
            serde_json::json!({ "path": path }),
        );
    }
}

/// Remember the project the first launch was given, for the window to open.
pub(crate) fn remember_launch_project<R: Runtime>(app: &AppHandle<R>) {
    let path = project_argument(std::env::args().skip(1));
    if let (Some(path), Some(state)) = (path, app.try_state::<LaunchProject>()) {
        *state.0.lock().unwrap() = Some(path);
    }
}

/// The window asks once at start which project the app was launched with.
#[tauri::command]
pub fn take_launch_project(state: tauri::State<'_, LaunchProject>) -> Option<String> {
    state.0.lock().unwrap().take()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_existing_project_folder_is_taken_from_the_arguments() {
        let root = std::env::temp_dir().join(format!("cut-single-instance-{}", std::process::id()));
        let project = root.join("Talk.cutproj");
        std::fs::create_dir_all(&project).unwrap();
        let missing = root.join("Gone.cutproj");
        let file = root.join("clip.mp4");
        std::fs::write(&file, b"x").unwrap();
        let project = project.display().to_string();
        assert_eq!(
            project_argument([
                "--flag",
                file.to_str().unwrap(),
                missing.to_str().unwrap(),
                &project
            ]),
            Some(project.clone())
        );
        assert_eq!(project_argument(["--version"]), None);
        assert_eq!(project_argument(Vec::<String>::new()), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_relative_project_of_a_second_launch_is_the_one_in_that_launch_folder() {
        // Two folders each hold a Demo.cutproj; the second launch runs in B.
        let root = std::env::temp_dir().join(format!("cut-second-launch-{}", std::process::id()));
        let a = root.join("A");
        let b = root.join("B");
        std::fs::create_dir_all(a.join("Demo.cutproj")).unwrap();
        std::fs::create_dir_all(b.join("Demo.cutproj")).unwrap();
        let argv = vec!["shellx-cut".to_string(), "Demo.cutproj".to_string()];
        let opened = second_launch_project(&argv, b.to_str().unwrap());
        assert_eq!(
            opened.as_deref().map(std::path::Path::new),
            Some(b.join("Demo.cutproj").as_path())
        );
        // A name that is not an existing project folder there is not passed on.
        let missing = vec!["shellx-cut".to_string(), "Gone.cutproj".to_string()];
        assert_eq!(second_launch_project(&missing, b.to_str().unwrap()), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_forced_launch_respects_the_engine_home() {
        const CASE: &str = "CUT_TEST_DESKTOP_HOME_CLAIM";
        if let Ok(case) = std::env::var(CASE) {
            assert_eq!(claim_desktop_home().is_some(), case == "owner");
            return;
        }
        let root = std::env::temp_dir().join(format!("cut-home-{}", std::process::id()));
        let normal = root.join("Library/Application Support/ShellX Cut");
        let isolated = root.join("portable");
        std::fs::create_dir_all(&isolated).unwrap();
        let launch = |home: &Path, expect: &str| {
            let output = crate::spawn_gate::output(
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "single_instance::tests::macos_forced_launch_respects_the_engine_home",
                        "--nocapture",
                    ])
                    .env("HOME", &root)
                    .env("SHELLX_CUT_HOME", home)
                    .env(CASE, expect),
            )
            .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
            assert_eq!(
                String::from_utf8_lossy(&output.stderr).contains("another window owns"),
                expect == "duplicate"
            );
        };
        let owner = lock_desktop_home(&normal).unwrap();
        launch(Path::new(""), "duplicate");
        launch(&normal, "duplicate");
        let alias = root.join("alias");
        std::os::unix::fs::symlink(normal.parent().unwrap(), &alias).unwrap();
        launch(&alias.join("ShellX Cut"), "duplicate");
        launch(&isolated, "owner");
        let portable = lock_desktop_home(&isolated).unwrap();
        launch(&isolated, "duplicate");
        owner.unlock().unwrap();
        launch(Path::new(""), "owner");
        drop(portable);
        launch(&isolated, "owner");
        std::fs::remove_dir_all(root).unwrap();
    }

    struct StubWindowOps {
        states: std::collections::VecDeque<Result<WindowReadback, String>>,
        last: Result<WindowReadback, String>,
        asked: usize,
        attention_calls: usize,
        attention_result: Result<(), String>,
    }

    impl StubWindowOps {
        fn sequence(states: Vec<Result<WindowReadback, String>>) -> Self {
            let mut deque: std::collections::VecDeque<_> = states.into_iter().collect();
            let first = deque.pop_front().unwrap_or(Ok(WindowReadback {
                focused: false,
                minimized: false,
                visible: true,
            }));
            Self {
                states: deque,
                last: first,
                asked: 0,
                attention_calls: 0,
                attention_result: Ok(()),
            }
        }
    }

    impl WindowFrontOps for StubWindowOps {
        fn ask_to_front(&mut self) {
            self.asked += 1;
            if let Some(next) = self.states.pop_front() {
                self.last = next;
            }
        }

        fn read_state(&self) -> Result<WindowReadback, String> {
            self.last.clone()
        }

        fn request_attention(&mut self) -> Result<(), String> {
            self.attention_calls += 1;
            self.attention_result.clone()
        }
    }

    #[test]
    fn focus_window_reports_in_front_only_after_readback_confirms_focus_and_visibility() {
        tauri::async_runtime::block_on(async {
            let mut ops = StubWindowOps::sequence(vec![
                Ok(WindowReadback {
                    focused: false,
                    minimized: true,
                    visible: false,
                }),
                Ok(WindowReadback {
                    focused: true,
                    minimized: false,
                    visible: true,
                }),
            ]);
            let reply = focus_window_with_ops(
                &mut ops,
                Duration::from_millis(20),
                Duration::from_millis(5),
            )
            .await;
            assert!(reply.in_front);
            assert!(!reply.attention_requested);
            assert_eq!(reply.focused, Some(true));
            assert_eq!(reply.visible, Some(true));
            assert_eq!(reply.minimized, Some(false));
            assert_eq!(ops.asked, 1);
            assert_eq!(ops.attention_calls, 0);
        });
    }

    #[test]
    fn focus_window_requests_attention_and_reports_not_in_front_when_system_refuses_focus() {
        tauri::async_runtime::block_on(async {
            let mut ops = StubWindowOps::sequence(vec![Ok(WindowReadback {
                focused: false,
                minimized: false,
                visible: true,
            })]);
            let reply = focus_window_with_ops(
                &mut ops,
                Duration::from_millis(10),
                Duration::from_millis(5),
            )
            .await;
            assert!(!reply.in_front);
            assert!(reply.attention_requested);
            assert_eq!(reply.focused, Some(false));
            assert_eq!(reply.visible, Some(true));
            assert_eq!(reply.minimized, Some(false));
            assert!(reply.reason.contains("attention was requested"));
            assert_eq!(ops.attention_calls, 1);
        });
    }

    #[test]
    fn focus_window_reports_unknown_state_when_readback_fails() {
        tauri::async_runtime::block_on(async {
            let mut ops = StubWindowOps::sequence(vec![Err("unavailable".into())]);
            let reply = focus_window_with_ops(
                &mut ops,
                Duration::from_millis(10),
                Duration::from_millis(5),
            )
            .await;
            let json = serde_json::to_value(&reply).unwrap();
            assert!(!reply.in_front);
            assert!(reply.attention_requested);
            assert!(reply.reason.contains("could not be read back"));
            assert!(json["focused"].is_null());
            assert!(json["visible"].is_null());
            assert!(json["minimized"].is_null());
        });
    }

    #[test]
    fn focus_window_reports_honestly_when_attention_request_fails_or_window_stays_minimized() {
        tauri::async_runtime::block_on(async {
            let mut ops = StubWindowOps::sequence(vec![Ok(WindowReadback {
                focused: false,
                minimized: true,
                visible: false,
            })]);
            ops.attention_result = Err("unsupported".into());
            let reply = focus_window_with_ops(
                &mut ops,
                Duration::from_millis(10),
                Duration::from_millis(5),
            )
            .await;
            assert!(!reply.in_front);
            assert!(!reply.attention_requested);
            assert_eq!(reply.minimized, Some(true));
            assert!(reply.reason.contains("remained minimized"));
            assert!(reply.reason.contains("attention could not be requested"));
        });
    }
}
