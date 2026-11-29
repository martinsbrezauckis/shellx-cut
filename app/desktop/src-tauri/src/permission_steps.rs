use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};

static SCREEN_REQUESTED: AtomicBool = AtomicBool::new(false);

#[derive(Serialize)]
pub struct PermissionReply {
    status: &'static str,
    cause: &'static str,
    suggested_action: &'static str,
}

fn refused(cause: &'static str, suggested_action: &'static str) -> PermissionReply {
    PermissionReply {
        status: "refused",
        cause,
        suggested_action,
    }
}

fn open_for<P, R, F>(
    system: &str,
    kind: &str,
    requested: &AtomicBool,
    preflight: P,
    request: R,
    opener: F,
) -> PermissionReply
where
    P: FnOnce() -> bool,
    R: FnOnce(),
    F: FnOnce(&'static str) -> Result<(), ()>,
{
    if !matches!(kind, "microphone" | "camera" | "screen") {
        return refused(
            "That permission is not supported.",
            "Choose microphone, camera, or screen recording.",
        );
    }
    let address = match (system, kind) {
        ("windows", "microphone") => "ms-settings:privacy-microphone",
        ("windows", "camera") => "ms-settings:privacy-webcam",
        ("windows", "screen") => "ms-settings:privacy-graphicscaptureprogrammatic",
        ("macos", "microphone") => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        }
        ("macos", "camera") => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera"
        }
        ("macos", "screen") => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
        }
        _ => {
            return refused(
                "This system has no matching settings page available here.",
                "Open your system settings and check the recording permissions there.",
            )
        }
    };
    if system == "macos"
        && kind == "screen"
        && !requested.load(Ordering::Acquire)
        && !preflight()
        && !requested.swap(true, Ordering::AcqRel)
    {
        request();
    }
    match opener(address) {
        Ok(()) => PermissionReply {
            status: "opened",
            cause: "",
            suggested_action: "",
        },
        Err(()) => refused(
            "System settings could not be opened.",
            "Open your system privacy settings and check the recording permission there.",
        ),
    }
}

#[cfg(target_os = "macos")]
#[path = "../../../recorder/record-capture/src/screen_permission_request.rs"]
mod screen_permission_request;

#[tauri::command]
pub async fn open_permission_settings(kind: String) -> PermissionReply {
    match tauri::async_runtime::spawn_blocking(move || {
        open_for(
            std::env::consts::OS,
            &kind,
            &SCREEN_REQUESTED,
            || {
                #[cfg(target_os = "macos")]
                {
                    screen_permission_request::screen_permission_granted()
                }
                #[cfg(not(target_os = "macos"))]
                {
                    true
                }
            },
            || {
                #[cfg(target_os = "macos")]
                screen_permission_request::request_screen_permission();
            },
            |address| tauri_plugin_opener::open_url(address, None::<&str>).map_err(|_| ()),
        )
    })
    .await
    {
        Ok(reply) => reply,
        Err(_) => refused(
            "System settings could not be opened.",
            "Open your system privacy settings and check the recording permission there.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_addresses_only_reach_opener() {
        let cases = [
            ("windows", "microphone", "ms-settings:privacy-microphone"),
            ("windows", "camera", "ms-settings:privacy-webcam"),
            (
                "windows",
                "screen",
                "ms-settings:privacy-graphicscaptureprogrammatic",
            ),
            (
                "macos",
                "microphone",
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
            ),
            (
                "macos",
                "camera",
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera",
            ),
            (
                "macos",
                "screen",
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
            ),
        ];
        for (system, kind, expected) in cases {
            let mut seen = Vec::new();
            let requested = AtomicBool::new(false);
            let result = open_for(
                system,
                kind,
                &requested,
                || false,
                || {},
                |url| {
                    seen.push(url.to_owned());
                    Ok(())
                },
            );
            assert_eq!(result.status, "opened");
            assert_eq!(seen, [expected]);
        }
        for system in ["windows", "macos", "linux", "other"] {
            for kind in [
                "",
                "MICROPHONE",
                "screen ",
                "https://example.com",
                "camera;open",
                "unknown",
            ] {
                let result = open_for(
                    system,
                    kind,
                    &AtomicBool::new(false),
                    || panic!("invalid kind reached permission check"),
                    || panic!("unexpected request"),
                    |_| panic!("invalid kind reached opener"),
                );
                assert_eq!(result.status, "refused");
                assert!(!result.cause.is_empty() && !result.suggested_action.is_empty());
            }
        }
        for kind in ["microphone", "camera", "screen"] {
            let result = open_for(
                "linux",
                kind,
                &AtomicBool::new(false),
                || panic!("linux reached permission check"),
                || panic!("unexpected request"),
                |_| panic!("linux reached opener"),
            );
            assert_eq!(result.status, "refused");
            assert!(!result.cause.is_empty() && !result.suggested_action.is_empty());
        }
    }

    #[test]
    fn only_macos_screen_requests_before_opening() {
        for system in ["macos", "windows", "linux"] {
            for kind in ["screen", "camera", "microphone", "invalid"] {
                let events = std::cell::RefCell::new(Vec::new());
                let requested = AtomicBool::new(false);
                let _ = open_for(
                    system,
                    kind,
                    &requested,
                    || {
                        events.borrow_mut().push("check");
                        false
                    },
                    || events.borrow_mut().push("request"),
                    |_| {
                        events.borrow_mut().push("open");
                        Ok(())
                    },
                );
                let expected: &[&str] = match (system, kind) {
                    ("macos", "screen") => &["check", "request", "open"],
                    ("macos" | "windows", "screen" | "camera" | "microphone") => &["open"],
                    _ => &[],
                };
                assert_eq!(&*events.borrow(), expected, "{system} {kind}");
            }
        }
    }

    #[test]
    fn screen_request_happens_once_per_run_and_only_when_not_granted() {
        let requested = AtomicBool::new(false);
        let events = std::cell::RefCell::new(Vec::new());
        for _ in 0..2 {
            let result = open_for(
                "macos",
                "screen",
                &requested,
                || {
                    events.borrow_mut().push("check");
                    false
                },
                || events.borrow_mut().push("request"),
                |_| {
                    events.borrow_mut().push("open");
                    Ok(())
                },
            );
            assert_eq!(result.status, "opened");
        }
        assert_eq!(
            &*events.borrow(),
            &["check", "request", "open", "open"][..]
        );
        assert!(requested.load(Ordering::Acquire));

        let granted = AtomicBool::new(false);
        let mut requests = 0;
        let result = open_for(
            "macos",
            "screen",
            &granted,
            || true,
            || requests += 1,
            |_| Ok(()),
        );
        assert_eq!(result.status, "opened");
        assert_eq!(requests, 0);
        assert!(!granted.load(Ordering::Acquire));
    }

    #[test]
    fn simultaneous_screen_page_calls_request_once() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::{Arc, Barrier};

        let requested = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(AtomicUsize::new(0));
        let start = Arc::new(Barrier::new(8));
        let mut calls = Vec::new();
        for _ in 0..8 {
            let requested = requested.clone();
            let requests = requests.clone();
            let start = start.clone();
            calls.push(std::thread::spawn(move || {
                start.wait();
                let result = open_for(
                    "macos",
                    "screen",
                    &requested,
                    || false,
                    || {
                        requests.fetch_add(1, Ordering::SeqCst);
                    },
                    |_| Ok(()),
                );
                assert_eq!(result.status, "opened");
            }));
        }
        for call in calls {
            call.join().unwrap();
        }
        assert_eq!(requests.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn non_screen_pages_never_check_or_request_screen_access() {
        for (system, kind) in [
            ("macos", "microphone"),
            ("macos", "camera"),
            ("windows", "screen"),
            ("windows", "camera"),
        ] {
            let result = open_for(
                system,
                kind,
                &AtomicBool::new(false),
                || panic!("{system} {kind} checked screen access"),
                || panic!("{system} {kind} requested screen access"),
                |_| Ok(()),
            );
            assert_eq!(result.status, "opened");
        }
    }

    #[test]
    fn recording_readiness_paths_do_not_request_permission() {
        let probe = include_str!("../../../recorder/record-capture/src/macos_probe.rs");
        let doctor = include_str!("../../../recorder/record-capture/src/doctor_probe.rs");
        let access = include_str!("../../../recorder/record-capture/src/screen_access.rs");
        for source in [probe, doctor, access] {
            assert!(!source.contains("request_screen_permission("));
            assert!(!source.contains("CGRequestScreenCaptureAccess("));
        }
        assert!(probe.contains("CGPreflightScreenCaptureAccess()"));
    }

    #[test]
    fn opener_failure_is_actionable() {
        let result = open_for(
            "macos",
            "camera",
            &AtomicBool::new(false),
            || panic!("unexpected permission check"),
            || panic!("unexpected request"),
            |_| Err(()),
        );
        assert_eq!(result.status, "refused");
        assert!(!result.cause.is_empty() && !result.suggested_action.is_empty());
    }
}
