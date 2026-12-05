//! What is wrong with a saved take, for the person and the agent.
//!
//! A recorder that saved a take with a problem (a part of the screen that could
//! not be read back, a duration that does not match the recording) keeps the
//! take and writes these sentences to `capture-notes.json` in the capture
//! folder. Stop returns them and the app shows them with the take.
#![cfg_attr(
    not(any(
        all(windows, feature = "capture-windows"),
        all(target_os = "macos", feature = "capture-macos"),
        all(target_os = "linux", feature = "capture-linux")
    )),
    allow(dead_code)
)]

use std::path::Path;

pub const CAPTURE_NOTES_FILE: &str = "capture-notes.json";
pub const CAPTURE_NOTES_SCHEMA: &str = "shellx-cut/capture-notes/1";

pub(crate) const MICROPHONE_RESUME_SOUND_SKIPPED: &str =
    "Some microphone sound was skipped after Resume because Cut could not confirm when it was captured.";
pub(crate) const SYSTEM_RESUME_SOUND_SKIPPED: &str =
    "Some system sound was skipped after Resume because Cut could not confirm when it was captured.";

pub const CAMERA_START_NOTICE: &str =
    "The camera could not start. Screen and sound recording can continue. Check the camera before your next take.";
pub const CAMERA_LIVE_NOTICE: &str =
    "The camera stopped sending picture. Screen and sound recording can continue. Check the camera before your next take.";

/// Capture folders can contain notes from older builds. Only Cut's fixed
/// sentences may be republished or returned by Stop.
pub fn public_capture_note(note: &str) -> String {
    match note {
        "One screen part could not be saved. The previous picture is shown in its place."
        | "One screen part could not be read back, so the preceding picture is shown for that time."
        | "The camera stopped early and its picture could not be saved. The screen recording was kept."
        | "The camera stopped early. Its recorded part and the screen recording were kept."
        | "The camera was turned off at the cut. The screen recording was kept."
        | "The camera stopped early because you turned it off at the cut. Its recorded part was kept."
        | "The paused screen stream could not close cleanly."
        | "The earlier part could not be saved."
        | "The replaced screen writer could not close cleanly."
        | "The unused screen refresh could not close cleanly (native capture close error)."
        | "The unused screen writer could not close cleanly."
        | "The screen source closed. The recording before it closed was saved."
        | "Screen sharing ended outside Cut. The recording ends there."
        | "The shared display closed or changed. The cropped part was saved. Choose the area again."
        | "The shared screen changed size. This recording ends there. Start a new recording for the new size."
        | "The shared display could not continue. The cropped part was saved."
        | "The saved screen video unexpectedly contains a sound track."
        | "The saved video's frame timing is uneven."
        | "The saved video's frame count differs from its parts."
        | "The saved video's duration differs from its parts."
        | "The saved video's duration differs from the recorded screen time."
        | "The saved recording needs review."
        | CAMERA_START_NOTICE
        | CAMERA_LIVE_NOTICE
        | MICROPHONE_RESUME_SOUND_SKIPPED
        | SYSTEM_RESUME_SOUND_SKIPPED
        | "The microphone did not give capture times. Sound without capture times was skipped for the first half second after each Resume."
        | "The system sound device did not give capture times. Sound without capture times was skipped for the first half second after each Resume."
        | "The selected area stopped recording early. Any saved part is kept. Screen Recording permission was denied or revoked. Allow it for ShellX Cut in macOS Privacy settings, then choose the area again."
        | "The selected area stopped recording early. Any saved part is kept. The selected display became unavailable. Reconnect it or restore its display mode, then choose the area again."
        | "The selected area stopped recording early. Any saved part is kept. The selected area could no longer be recorded. Check Screen Recording permission and choose the area again." => note.into(),
        _ => "The recording was saved with a problem. Check the recording folder.".into(),
    }
}

/// Write the notes; nothing is written for an exact take. Notes already in the
/// folder (the capture itself says how a take ended, then the stitch adds its
/// own) are kept and not repeated. A failure to write them is never fatal:
/// the take itself is already saved.
pub(crate) fn publish(out_dir: &Path, notes: &[String]) {
    if notes.is_empty() {
        return;
    }
    let mut all = read_existing(out_dir);
    for note in notes {
        let note = public_capture_note(note);
        if !all.contains(&note) {
            all.push(note);
        }
    }
    let body = serde_json::json!({ "schema": CAPTURE_NOTES_SCHEMA, "notes": all });
    if let Ok(bytes) = serde_json::to_vec_pretty(&body) {
        let _ = record_recovery::replace_synced(&out_dir.join(CAPTURE_NOTES_FILE), &bytes);
    }
}

fn read_existing(out_dir: &Path) -> Vec<String> {
    std::fs::read(out_dir.join(CAPTURE_NOTES_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .filter(|body| body["schema"] == CAPTURE_NOTES_SCHEMA)
        .and_then(|body| {
            body["notes"].as_array().map(|notes| {
                notes
                    .iter()
                    .filter_map(|note| note.as_str().map(public_capture_note))
                    .collect()
            })
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn notes_are_written_only_for_a_take_with_a_problem() {
        let dir = tempfile::tempdir().unwrap();
        super::publish(dir.path(), &[]);
        assert!(!dir.path().join(super::CAPTURE_NOTES_FILE).exists());
        super::publish(
            dir.path(),
            &["The paused screen stream could not close cleanly.".into()],
        );
        let written: serde_json::Value = serde_json::from_slice(
            &std::fs::read(dir.path().join(super::CAPTURE_NOTES_FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(written["schema"], super::CAPTURE_NOTES_SCHEMA);
        assert_eq!(written["notes"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn notes_published_twice_are_joined_without_repeats() {
        let dir = tempfile::tempdir().unwrap();
        super::publish(
            dir.path(),
            &["The paused screen stream could not close cleanly.".into()],
        );
        super::publish(
            dir.path(),
            &[
                "The paused screen stream could not close cleanly.".into(),
                "One screen part could not be saved. The previous picture is shown in its place."
                    .into(),
            ],
        );
        let written: serde_json::Value = serde_json::from_slice(
            &std::fs::read(dir.path().join(super::CAPTURE_NOTES_FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(
            written["notes"],
            serde_json::json!([
                "The paused screen stream could not close cleanly.",
                "One screen part could not be saved. The previous picture is shown in its place."
            ])
        );
    }

    #[test]
    fn legacy_raw_note_is_reduced_before_a_new_note_is_published() {
        let dir = tempfile::tempdir().unwrap();
        let marker = "PRIVATE-LEGACY-MARKER /private/recording/root";
        std::fs::write(
            dir.path().join(super::CAPTURE_NOTES_FILE),
            serde_json::to_vec(&serde_json::json!({
                "schema": super::CAPTURE_NOTES_SCHEMA,
                "notes": [format!("The screen part failed: {marker}")],
            }))
            .unwrap(),
        )
        .unwrap();
        super::publish(
            dir.path(),
            &["The paused screen stream could not close cleanly.".into()],
        );
        let written = std::fs::read_to_string(dir.path().join(super::CAPTURE_NOTES_FILE)).unwrap();
        assert!(!written.contains(marker));
        let value: serde_json::Value = serde_json::from_str(&written).unwrap();
        assert_eq!(
            value["notes"],
            serde_json::json!([
                "The recording was saved with a problem. Check the recording folder.",
                "The paused screen stream could not close cleanly."
            ])
        );
    }

    #[test]
    fn current_fixed_notes_keep_their_meaning() {
        for note in [
            "The paused screen stream could not close cleanly.",
            "The replaced screen writer could not close cleanly.",
            "The shared display could not continue. The cropped part was saved.",
            "The saved video's duration differs from the recorded screen time.",
            super::MICROPHONE_RESUME_SOUND_SKIPPED,
            super::SYSTEM_RESUME_SOUND_SKIPPED,
            "The microphone did not give capture times. Sound without capture times was skipped for the first half second after each Resume.",
            "The system sound device did not give capture times. Sound without capture times was skipped for the first half second after each Resume.",
        ] {
            assert_eq!(super::public_capture_note(note), note);
        }
    }
}
