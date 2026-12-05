//! Bounded, process-free inventory of published and privately staged camera movies.

use std::fs;
use std::io;
use std::path::Path;

use super::{
    camera_run_index, camera_run_leaf, inspect_entry, read_recovery_cache, sealed_camera_name,
    unreadable, UnsealedCameraFile, MAX_CAMERA_DIR_READS, MAX_CAMERA_ENTRIES,
};
use crate::camera_timing::camera_resume_pending;
use crate::manifest::is_plain_dir;

/// List both possible locations of an interrupted run. A staged movie is
/// reported as unfinalized; this inventory never treats it as a native seal.
pub fn list_unsealed_camera_files(capture_dir: &Path) -> Vec<UnsealedCameraFile> {
    let mut names = Vec::new();
    let mut remaining = MAX_CAMERA_DIR_READS;
    for (folder, prefix) in [("camera", ""), (".camera-staging", ".camera-staging/")] {
        let dir = capture_dir.join(folder);
        match fs::symlink_metadata(&dir) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => {
                names.push(folder.to_string());
                continue;
            }
            Ok(_) if !is_plain_dir(&dir).unwrap_or(false) => {
                names.push(folder.to_string());
                continue;
            }
            Ok(_) => {}
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            names.push(folder.to_string());
            continue;
        };
        for entry in entries {
            if remaining == 0 || names.len() > MAX_CAMERA_ENTRIES {
                break;
            }
            remaining -= 1;
            let Ok(entry) = entry else { continue };
            let Ok(leaf) = entry.file_name().into_string() else {
                continue;
            };
            if leaf.to_ascii_lowercase().ends_with(".mp4")
                && !camera_resume_pending(&dir.join(&leaf))
            {
                names.push(format!("{prefix}{leaf}"));
            }
        }
    }
    let sealed_name = sealed_camera_name(capture_dir);
    let keep_sealed_run_zero = sealed_name
        .as_deref()
        .and_then(camera_run_index)
        .is_some_and(|(stem, index)| {
            index == 0
                && names.iter().any(|name| {
                    camera_run_leaf(name)
                        .and_then(camera_run_index)
                        .is_some_and(|(other_stem, other_index)| {
                            other_stem == stem
                                && (other_index > 0 || name.starts_with(".camera-staging/"))
                        })
                })
        });
    if !keep_sealed_run_zero {
        names.retain(|name| sealed_name.as_deref() != Some(name.as_str()));
    }
    names.sort();
    names.truncate(MAX_CAMERA_ENTRIES);
    let cache = read_recovery_cache(capture_dir);
    names
        .into_iter()
        .map(|name| {
            let parent = if name.starts_with(".camera-staging/") {
                capture_dir.join(".camera-staging")
            } else {
                capture_dir.join("camera")
            };
            if name == "camera" || name == ".camera-staging" {
                unreadable(name)
            } else {
                inspect_entry(&parent, name, cache.as_ref())
            }
        })
        .collect()
}
