//! Small engine fixes of 0.6.200: refusals that must tell the truth.

use super::*;

/// `assemble.broll` only retrieves; `source:"generate"` is refused with a cause
/// that is true today and an action that names the verbs that do work.
#[tokio::test]
async fn assemble_broll_generate_refusal_names_the_working_route() {
    let state = AppState::new();
    let r = dispatch(
        &state,
        "assemble.broll",
        json!({"slots":[{"query":"city","at_ms":0,"duration_ms":1000}],"source":"generate"}),
        test_actor(),
    )
    .await;
    let e = r.error.expect("generate must be refused");
    assert_eq!(e.code, "invalid_args");
    assert!(
        !e.message.contains("not built yet") && !e.cause.contains("not built yet"),
        "stale claim: {} / {}",
        e.message,
        e.cause
    );
    let action = e.suggested_action.as_deref().unwrap_or("");
    for needle in ["assets.generate", "edit.insert", "source:\"search\""] {
        assert!(action.contains(needle), "action lacks {needle}: {action}");
    }
}

/// Pitch always follows the render's pitch-preserving path: `preserve_pitch:false`
/// is refused, and the refusal does not promise a future version.
#[tokio::test]
async fn speed_verbs_refuse_varispeed_without_promising_a_later_version() {
    let state = AppState::new();
    for (verb, args) in [
        (
            "edit.speed",
            json!({"clip":"c1","factor":2,"preserve_pitch":false}),
        ),
        (
            "edit.speed_ramp",
            json!({"clip":"c1","points":[{"at_ms":0,"factor":1},{"at_ms":1000,"factor":2}],"preserve_pitch":false}),
        ),
    ] {
        let r = dispatch(&state, verb, args, test_actor()).await;
        let e = r.error.expect("varispeed must be refused");
        assert_eq!(e.code, "invalid_args", "{verb}");
        let all = format!(
            "{} {} {}",
            e.message,
            e.cause,
            e.suggested_action.as_deref().unwrap_or("")
        );
        assert!(!all.contains("v2") && !all.contains("v1"), "{verb}: {all}");
        assert!(all.contains("omit preserve_pitch"), "{verb}: {all}");
    }
}

/// A stale FFmpeg choice that cannot be cleared after a download is said in the
/// job's warnings; a clean clear says nothing.
#[test]
fn a_stale_ffmpeg_choice_that_cannot_be_cleared_is_warned() {
    assert!(crate::dispatch::ui_system::stale_ffmpeg_choice_warning(Ok(())).is_none());
    let denied = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "read-only folder");
    let warning = crate::dispatch::ui_system::stale_ffmpeg_choice_warning(Err(denied))
        .expect("a failed clear must be reported");
    assert_eq!(warning.code, "ffmpeg_choice_not_cleared");
    assert!(warning.message.contains("read-only folder"));
    assert!(warning.message.contains("automatic"), "names the action");
}
