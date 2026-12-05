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
    let Ok(entries) = fs::read_dir(root) else {
        return done;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(number) = name.strip_prefix(PREFIX) else {
            continue;
        };
        let dir = entry.path();
        match fs::symlink_metadata(&dir) {
            Ok(metadata) if metadata.is_dir() => {}
            _ => continue,
        }
        let leaf = dir.join(LEAF);
        let leaf_is_file = fs::symlink_metadata(&leaf)
            .map(|metadata| metadata.file_type().is_file())
            .unwrap_or(false);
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
