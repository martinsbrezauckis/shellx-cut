//! Colour facts of a trusted checkpoint come from the record this engine kept
//! outside the project, and a received untagged file is read by the capture
//! system its journal declares. Every comparison is on decoded pixels
//! (CIEDE2000 below 3).

use cut_media::video_color::Matrix;
use tempfile::tempdir;

use crate::stitch_color_tests::{
    assert_colours, policy_matrix, received_copy, set_journal_color, stitch, take, HD, SMALL,
};

fn other(matrix: Matrix) -> Matrix {
    match matrix {
        Matrix::Bt709 => Matrix::Bt601,
        _ => Matrix::Bt709,
    }
}

fn named(matrix: Matrix) -> &'static str {
    if matrix == Matrix::Bt601 {
        "smpte170m"
    } else {
        "bt709"
    }
}

/// The edit of one journal field of every checkpoint's `media`.
fn set_journal_media(root: &std::path::Path, field: &str, value: serde_json::Value) {
    let path = root.join(crate::MANIFEST_FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    let mut rewritten = String::new();
    for line in text.lines() {
        let mut entry: serde_json::Value = serde_json::from_str(line).unwrap();
        if entry["kind"] == "checkpoint" {
            entry["media"][field] = value.clone();
        }
        rewritten.push_str(&entry.to_string());
        rewritten.push('\n');
    }
    std::fs::write(path, rewritten).unwrap();
}

/// A system whose rule for an untagged file of this size differs from the one
/// this host applies, with the matrix that rule gives.
fn foreign(size: (u32, u32)) -> (&'static str, Matrix) {
    let host = policy_matrix(size);
    if host == Matrix::Bt601 {
        ("macos", Matrix::Bt709)
    } else {
        ("linux", Matrix::Bt601)
    }
}

/// Only the colour entry of the journal is edited, at the path this engine
/// published the checkpoint to: the bound facts decide, the edit changes nothing.
#[test]
fn an_edited_journal_colour_does_not_change_a_trusted_checkpoint() {
    let host = policy_matrix(HD);
    let edits = [
        // A tagged file of the other matrix; the journal names no matrix.
        (
            true,
            other(host),
            serde_json::json!({ "pix_fmt": "yuv420p", "range": "tv" }),
        ),
        // An untagged file; the journal names the other matrix.
        (
            false,
            host,
            serde_json::json!({ "pix_fmt": "yuv420p", "range": "tv", "matrix": named(other(host)) }),
        ),
    ];
    for (tagged, samples, claim) in edits {
        let dir = tempdir().unwrap();
        let own = dir.path().join("own");
        take(&own, 1, HD, samples, tagged);
        set_journal_color(&own, Some(claim));
        let stitched = stitch(&own, "ffprobe").unwrap();
        assert_colours(&stitched.path, HD, 1, &format!("trusted, tagged {tagged}"));
    }
}

/// The picture size is a colour fact too (Windows reads an untagged capture by
/// its size): an edit of only the journal's size changes nothing either.
#[test]
fn an_edited_journal_size_does_not_change_a_trusted_checkpoint() {
    let dir = tempdir().unwrap();
    let own = dir.path().join("own");
    take(&own, 1, SMALL, policy_matrix(SMALL), false);
    set_journal_media(&own, "width", serde_json::json!(1920));
    set_journal_media(&own, "height", serde_json::json!(1080));
    let stitched = stitch(&own, "ffprobe").unwrap();
    assert_colours(&stitched.path, SMALL, 1, "trusted, journal size edited");
}

/// An untagged capture's journal can name the system that made it (new
/// captures record it; a received legacy folder may carry it): a trusted file
/// ignores an edit of that claim.
#[test]
fn an_edited_journal_platform_does_not_change_a_trusted_checkpoint() {
    let dir = tempdir().unwrap();
    let own = dir.path().join("own");
    take(&own, 1, HD, policy_matrix(HD), false);
    let (platform, _) = foreign(HD);
    set_journal_color(
        &own,
        Some(serde_json::json!({ "pix_fmt": "yuv420p", "range": "tv", "platform": platform })),
    );
    let stitched = stitch(&own, "ffprobe").unwrap();
    assert_colours(&stitched.path, HD, 1, "trusted, journal platform edited");
}

#[test]
fn a_new_capture_records_the_system_that_made_it() {
    let dir = tempdir().unwrap();
    let own = dir.path().join("own");
    take(&own, 1, HD, policy_matrix(HD), false);
    let text = std::fs::read_to_string(own.join(crate::MANIFEST_FILE)).unwrap();
    let platform = text
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|entry| entry["kind"] == "checkpoint")
        .map(|entry| entry["media"]["color"]["platform"].clone())
        .unwrap();
    let expected = if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "windows"
    };
    assert_eq!(platform, serde_json::json!(expected));
}

/// An untagged checkpoint received from another system, its journal declaring
/// that system, is read by that system's rule; a named matrix wins over it.
#[test]
fn a_received_untagged_capture_is_read_by_the_platform_its_journal_declares() {
    let (platform, matrix) = foreign(HD);
    let host = policy_matrix(HD);
    for (tagged, samples, declared) in [
        (false, matrix, Some(platform)),
        // Nothing declared: this host's own rule, as before.
        (false, host, None),
        // A tagged file: its tags, whatever the journal declares.
        (true, other(host), Some(platform)),
    ] {
        let dir = tempdir().unwrap();
        let own = dir.path().join("own");
        take(&own, 1, HD, samples, tagged);
        let received = dir.path().join("received");
        received_copy(&own, &received);
        let mut claim = serde_json::json!({ "pix_fmt": "yuv420p", "range": "tv" });
        if let Some(declared) = declared {
            claim["platform"] = declared.into();
        }
        set_journal_color(&received, Some(claim));
        let stitched = stitch(&received, "ffprobe").unwrap();
        assert_colours(
            &stitched.path,
            HD,
            1,
            &format!("received, tagged {tagged}, declared {declared:?}"),
        );
    }
}
