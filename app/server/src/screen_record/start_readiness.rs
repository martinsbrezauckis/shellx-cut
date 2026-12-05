//! Action-specific admission for `screen_record.start`.
//!
//! Doctor is deliberately non-consenting: on Linux it leaves a usable XDG
//! ScreenCast portal `unknown` rather than opening its source picker. Starting a
//! capture is the user-initiated path, so it may admit that one exact observation
//! while keeping the public Doctor rollup strictly non-ready.

use super::{required_capture_card, RecordCard, RecordStartAdmission};
use cut_core::{error_codes, CutError};

/// Whether Start may be attempted. A status read that did not check screen
/// delivery still admits the attempt, because Start runs that check itself.
pub(super) fn start_allowed(cards: &[RecordCard]) -> bool {
    start_allowed_for_platform(cards, cfg!(target_os = "linux"))
}

pub(super) fn ensure_start_ready(cards: &[RecordCard], keys: bool) -> Result<(), CutError> {
    ensure_start_ready_for_platform(cards, std::env::consts::OS, keys)
}

fn ensure_start_ready_for_platform(
    cards: &[RecordCard],
    platform: &str,
    keys: bool,
) -> Result<(), CutError> {
    // Admission always uses a full check, so a "checked at start" card never
    // admits here.
    let blocked = blocked_cards(cards, platform == "linux", false, keys);
    if blocked.is_empty() {
        return Ok(());
    }
    if blocked.len() == 1 && blocked[0].starts_with("gstreamer=") {
        if let Some(card) = cards.iter().find(|card| card.name == "gstreamer") {
            return Err(CutError::new(
                "capture",
                "The screen recording check did not pass",
                &card.detail,
            )
            .with_suggested_action("Try recording again after the check passes."));
        }
    }
    let input_blocked = blocked
        .iter()
        .any(|item| item.starts_with("wayland_input="));
    let ffmpeg_blocked = blocked.iter().any(|item| item.starts_with("ffmpeg="));
    let screen_blocked = blocked
        .iter()
        .any(|item| item.starts_with("screen_capture="));
    let action = if input_blocked {
        "Turn off Show keystrokes for a plain recording, or run sudo usermod -aG input $USER and log out and back in before recording keystrokes"
    } else if ffmpeg_blocked {
        "Install FFmpeg or check where ShellX Cut finds it, then try again."
    } else if screen_blocked {
        screen_permission_action(platform)
    } else {
        "Check the recording setup, then try again."
    };
    let error = CutError::new(
        error_codes::NOT_FOUND,
        "screen recording is not ready on this system",
        blocked.join("; "),
    )
    .with_suggested_action(action);
    if ffmpeg_blocked {
        Err(error.with_requirement("ffmpeg"))
    } else if screen_blocked {
        Err(error.with_requirement("screen_permission"))
    } else {
        Err(error)
    }
}

pub(super) fn screen_permission_action(platform: &str) -> &'static str {
    match platform {
        "linux" => "Allow the screen-sharing request from your desktop, then try again.",
        "windows" => "Check that the selected display or window is available in Windows, then try again.",
        "macos" => "Allow ShellX Cut in System Settings > Privacy & Security > Screen & System Audio Recording (Screen Recording on older macOS), then quit and reopen the app.",
        _ => "Check screen capture access for ShellX Cut, then try again.",
    }
}

fn start_allowed_for_platform(cards: &[RecordCard], is_linux: bool) -> bool {
    blocked_cards(cards, is_linux, true, false).is_empty()
}

fn blocked_cards(cards: &[RecordCard], is_linux: bool, attempt: bool, keys: bool) -> Vec<String> {
    [
        "ffmpeg",
        "screen_capture",
        "input_hook",
        "gstreamer",
        "wayland_input",
        "video_encoder",
    ]
    .into_iter()
    .filter(|name| required_capture_card(cards, name))
    // evdev feeds optional click/scroll polish and opt-in keystrokes, never video/audio.
    .filter(|name| !(*name == "wayland_input" && is_linux && !keys))
    .filter_map(|name| {
        let card = cards.iter().find(|card| card.name == name);
        match card {
            Some(card)
                if card.status == "ok"
                    || linux_portal_prompt_deferred(card, is_linux)
                    || (attempt && checked_at_start(card)) =>
            {
                None
            }
            Some(card) => Some(format!("{}={} ({})", card.name, card.status, card.detail)),
            None => Some(format!("{name}=missing")),
        }
    })
    .collect()
}

fn checked_at_start(card: &RecordCard) -> bool {
    matches!(card.name.as_str(), "screen_capture" | "video_encoder")
        && card.status == "unknown"
        && card.start_admission == RecordStartAdmission::CheckedAtStart
}

fn linux_portal_prompt_deferred(card: &RecordCard, is_linux: bool) -> bool {
    is_linux
        && card.name == "screen_capture"
        && card.status == "unknown"
        && card.start_admission == RecordStartAdmission::LinuxPortalPromptDeferred
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(name: &str, status: &str, admission: RecordStartAdmission) -> RecordCard {
        RecordCard {
            name: name.into(),
            status: status.into(),
            detail: String::new(),
            start_admission: admission,
        }
    }

    fn linux_cards(screen_status: &str, admission: RecordStartAdmission) -> Vec<RecordCard> {
        vec![
            card("ffmpeg", "ok", RecordStartAdmission::Strict),
            card("screen_capture", screen_status, admission),
            card("input_hook", "ok", RecordStartAdmission::Strict),
            card("gstreamer", "ok", RecordStartAdmission::Strict),
            card("wayland_input", "ok", RecordStartAdmission::Strict),
        ]
    }

    #[test]
    fn unavailable_video_encoder_blocks_readiness_even_after_a_screen_frame() {
        let mut cards = vec![
            card("ffmpeg", "ok", RecordStartAdmission::Strict),
            card("screen_capture", "ok", RecordStartAdmission::Strict),
            card("input_hook", "ok", RecordStartAdmission::Strict),
        ];
        cards.push(card(
            "video_encoder",
            "degraded",
            RecordStartAdmission::Strict,
        ));
        assert!(!super::super::ready_rollup(&cards));
        assert!(!start_allowed_for_platform(&cards, false));
        assert!(ensure_start_ready_for_platform(&cards, "macos", false).is_err());
        cards.last_mut().unwrap().status = "ok".into();
        assert!(super::super::ready_rollup(&cards));
        assert!(start_allowed_for_platform(&cards, false));
        assert!(ensure_start_ready_for_platform(&cards, "macos", false).is_ok());
    }

    #[test]
    fn an_unchecked_encoder_allows_the_action_but_never_claims_ready() {
        let mut cards = vec![
            card("ffmpeg", "ok", RecordStartAdmission::Strict),
            card("screen_capture", "ok", RecordStartAdmission::Strict),
            card("input_hook", "ok", RecordStartAdmission::Strict),
            card(
                "video_encoder",
                "unknown",
                RecordStartAdmission::CheckedAtStart,
            ),
        ];
        assert!(!super::super::ready_rollup(&cards));
        assert!(start_allowed_for_platform(&cards, false));
        assert!(ensure_start_ready_for_platform(&cards, "macos", false).is_err());
        cards.pop();
        assert!(super::super::ready_rollup(&cards));
        assert!(start_allowed_for_platform(&cards, false));
    }

    #[test]
    fn linux_prompt_deferred_portal_unknown_allows_only_start() {
        let cards = linux_cards("unknown", RecordStartAdmission::LinuxPortalPromptDeferred);
        assert!(start_allowed_for_platform(&cards, true));
        assert!(ensure_start_ready_for_platform(&cards, "linux", false).is_ok());
        assert!(!start_allowed_for_platform(&cards, false));
        assert!(!super::super::ready_rollup(&cards));
    }

    #[test]
    fn degraded_missing_and_arbitrary_unknown_screen_capture_remain_blocked() {
        for (status, admission) in [
            ("degraded", RecordStartAdmission::LinuxPortalPromptDeferred),
            ("missing", RecordStartAdmission::Strict),
            ("unknown", RecordStartAdmission::Strict),
        ] {
            let cards = linux_cards(status, admission);
            assert!(
                !start_allowed_for_platform(&cards, true),
                "screen_capture={status} must not reach native start"
            );
            assert!(ensure_start_ready_for_platform(&cards, "linux", false).is_err());
        }
    }

    #[test]
    fn another_required_unknown_still_blocks_linux_portal_start() {
        let mut cards = linux_cards("unknown", RecordStartAdmission::LinuxPortalPromptDeferred);
        cards[0].status = "unknown".into();
        assert!(!start_allowed_for_platform(&cards, true));
        assert!(ensure_start_ready_for_platform(&cards, "linux", false).is_err());
    }

    #[test]
    fn unchecked_screen_admits_an_attempt_but_never_a_start() {
        let cards = vec![
            card("ffmpeg", "ok", RecordStartAdmission::Strict),
            card(
                "screen_capture",
                "unknown",
                RecordStartAdmission::CheckedAtStart,
            ),
            card("input_hook", "ok", RecordStartAdmission::Strict),
        ];
        assert!(start_allowed_for_platform(&cards, false));
        for (platform, expected) in [
            (
                "linux",
                "Allow the screen-sharing request from your desktop",
            ),
            ("windows", "available in Windows"),
            (
                "macos",
                "System Settings > Privacy & Security > Screen & System Audio Recording",
            ),
        ] {
            let error = ensure_start_ready_for_platform(&cards, platform, false).unwrap_err();
            let action = error.suggested_action.unwrap();
            assert!(action.contains(expected), "{platform}: {action}");
            assert_eq!(action.contains("System Settings"), platform == "macos");
        }
    }

    #[test]
    fn wayland_without_input_admits_plain_portal_take() {
        let mut cards = linux_cards("unknown", RecordStartAdmission::LinuxPortalPromptDeferred);
        cards[4].status = "degraded".into();
        cards[4].detail = "sudo usermod -aG input $USER, then re-login".into();
        assert!(
            start_allowed_for_platform(&cards, true),
            "plain video must reach consent"
        );
        assert!(ensure_start_ready_for_platform(&cards, "linux", false).is_ok());
        assert!(
            !super::super::ready_rollup(&cards),
            "Doctor must retain the missing input fact"
        );
    }

    #[test]
    fn wayland_keys_still_refuse_with_action_and_other_requirements_stay_strict() {
        let mut cards = linux_cards("unknown", RecordStartAdmission::LinuxPortalPromptDeferred);
        cards[4].status = "degraded".into();
        cards[4].detail = "sudo usermod -aG input $USER, then re-login".into();
        let error = ensure_start_ready_for_platform(&cards, "linux", true).unwrap_err();
        assert!(error.cause.contains("wayland_input=degraded"));
        assert!(error
            .suggested_action
            .unwrap()
            .contains("sudo usermod -aG input $USER"));
        for index in 0..4 {
            let mut blocked = cards.clone();
            blocked[index].status = "missing".into();
            assert!(
                !start_allowed_for_platform(&blocked, true),
                "{}",
                blocked[index].name
            );
            assert!(ensure_start_ready_for_platform(&blocked, "linux", false).is_err());
        }
    }

    #[test]
    fn optional_system_audio_unknown_does_not_gate_screen_only_start() {
        let mut cards = linux_cards("ok", RecordStartAdmission::Strict);
        cards.push(card(
            "system_audio",
            "unknown",
            RecordStartAdmission::Strict,
        ));
        assert!(super::super::ready_rollup(&cards));
        assert!(start_allowed_for_platform(&cards, true));
    }
}
