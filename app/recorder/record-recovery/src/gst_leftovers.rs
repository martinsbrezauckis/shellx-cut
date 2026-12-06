//! The private staging folders the Linux GStreamer capture leaves behind when
//! the engine dies mid-take.
//!
//! The capture closes fragment N in `gst-fragment-00000N/segment.mp4` and only
//! afterwards publishes it into the manifest. A crash in between leaves either
//! a fragment that was still being written (no index yet, not playable) or one
//! that was fully closed but not yet published. Recovery keeps the closed one
//! as `unpublished-fragment-00000N.mp4` and removes the unplayable one, so
//! folders do not pile up take after take.

use std::fs;
use std::path::Path;

use crate::manifest::{is_plain_dir, is_plain_regular_file};
use crate::media::verify_media;

const PREFIX: &str = "gst-fragment-";
const LEAF: &str = "segment.mp4";

/// What the sweep did, for the recovery note.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Sweep {
    pub(crate) removed: usize,
    pub(crate) kept: Vec<String>,
}

/// Visit each `gst-fragment-*` folder directly under `root`. Only a plain
/// folder holding at most `segment.mp4` is touched; anything else is left.
pub(crate) fn sweep(root: &Path, ffmpeg: &str, ffprobe: &str) -> Sweep {
    let mut done = Sweep::default();
    if !is_plain_dir(root).unwrap_or(false) {
        return done;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return done;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(number) = name.strip_prefix(PREFIX) else {
            continue;
        };
        let dir = entry.path();
        // The folder name comes from a listing of the recording folder, but a
        // received recording can plant a link there: only a plain folder is
        // entered (the project's guard also refuses a Windows junction).
        if !is_plain_dir(&dir).unwrap_or(false) {
            continue;
        }
        let leaf = dir.join(LEAF);
        let leaf_is_file = is_plain_regular_file(&leaf).unwrap_or(false);
        if leaf_is_file {
            if verify_media(ffmpeg, ffprobe, &leaf).is_ok() {
                let kept = format!("unpublished-fragment-{number}.mp4");
                if crate::atomic::publish_new_synced(&leaf, &root.join(&kept)).is_ok() {
                    let _ = fs::remove_dir(&dir);
                    done.kept.push(kept);
                }
                continue;
            }
            if fs::remove_file(&leaf).is_err() {
                continue;
            }
        }
        // Empty now (or was empty): `remove_dir` refuses a folder with anything else in it.
        if fs::remove_dir(&dir).is_ok() {
            done.removed += 1;
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn playable_mp4(path: &Path) {
        let status = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=64x48:rate=30",
            ])
            .args(["-t", "0.5", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(path)
            .status()
            .expect("ffmpeg runs");
        assert!(status.success());
    }

    #[test]
    fn a_recovery_name_collision_keeps_both_playable_and_retained_fragments() {
        let root = tempfile::tempdir().unwrap();
        let staged = root.path().join("gst-fragment-000007");
        fs::create_dir(&staged).unwrap();
        let leaf = staged.join(LEAF);
        playable_mp4(&leaf);
        let retained = root.path().join("unpublished-fragment-000007.mp4");
        fs::write(&retained, b"older retained fragment").unwrap();

        let result = sweep(root.path(), "ffmpeg", "ffprobe");
        assert_eq!(fs::read(&retained).unwrap(), b"older retained fragment");
        assert!(verify_media("ffmpeg", "ffprobe", &leaf).is_ok());
        assert!(result.kept.is_empty());
        assert_eq!(result.removed, 0);
    }

    /// A received folder can hold `gst-fragment-N` as a link to a folder
    /// elsewhere; the sweep must neither enter nor remove anything through it.
    #[cfg(unix)]
    #[test]
    fn a_fragment_folder_that_is_a_link_is_not_followed() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("cap");
        let outside = parent.path().join("elsewhere");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join(LEAF), b"not an mp4").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("gst-fragment-000009")).unwrap();
        // A real folder whose leaf is a link to a file elsewhere.
        let real = root.join("gst-fragment-000010");
        fs::create_dir(&real).unwrap();
        fs::write(outside.join("other.mp4"), b"not an mp4").unwrap();
        std::os::unix::fs::symlink(outside.join("other.mp4"), real.join(LEAF)).unwrap();

        let done = sweep(&root, "ffmpeg", "ffprobe");

        assert_eq!((done.removed, done.kept.len()), (0, 0), "{done:?}");
        assert_eq!(fs::read(outside.join(LEAF)).unwrap(), b"not an mp4");
        assert_eq!(fs::read(outside.join("other.mp4")).unwrap(), b"not an mp4");
        assert!(fs::symlink_metadata(root.join("gst-fragment-000009"))
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(fs::symlink_metadata(real.join(LEAF)).is_ok());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
    }

    #[test]
    fn a_partial_fragment_folder_is_removed_and_a_closed_one_is_kept() {
        let root = tempfile::tempdir().unwrap();
        let partial = root.path().join("gst-fragment-000003");
        fs::create_dir(&partial).unwrap();
        fs::write(
            partial.join(LEAF),
            b"not an mp4: the index was never written",
        )
        .unwrap();
        let empty = root.path().join("gst-fragment-000004");
        fs::create_dir(&empty).unwrap();
        let closed = root.path().join("gst-fragment-000005");
        fs::create_dir(&closed).unwrap();
        playable_mp4(&closed.join(LEAF));
        // A folder with something else in it, and an unrelated name, stay.
        let odd = root.path().join("gst-fragment-000006");
        fs::create_dir(&odd).unwrap();
        fs::write(odd.join("notes.txt"), b"keep").unwrap();
        let other = root.path().join("other-folder");
        fs::create_dir(&other).unwrap();

        let done = sweep(root.path(), "ffmpeg", "ffprobe");

        assert_eq!(done.removed, 2, "{done:?}");
        assert_eq!(
            done.kept,
            vec!["unpublished-fragment-000005.mp4".to_string()]
        );
        assert!(!partial.exists() && !empty.exists() && !closed.exists());
        assert!(root
            .path()
            .join("unpublished-fragment-000005.mp4")
            .is_file());
        assert!(odd.join("notes.txt").is_file());
        assert!(other.is_dir());
    }
}
