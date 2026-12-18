//! Local checkpoint evidence classification before recovery may mutate anything.

use std::io::Read;
use std::path::Path;

use crate::color::BoundColor;
use crate::manifest::{
    checkpoint_name, checkpoint_path, io, is_local_checkpoint_file, is_plain_dir,
    is_plain_regular_file, sha256,
};
use crate::media::{matches_expected, verify_checkpoint_media};
use crate::{Checkpoint, ManifestError, PrivateStaging};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrefixIssue {
    /// The journal names a checkpoint that is absent, a link/reparse point, or
    /// another non-local file. It is not proof of corruption and cannot be moved.
    MissingEvidence,
    /// A local regular checkpoint was successfully verified and contradicted its
    /// immutable journal facts, so it may be quarantined.
    Corrupt(u64),
    /// A prior attempt atomically moved the proven-corrupt checkpoint but crashed
    /// before its receipt append. Preserve that durable fact on the retry.
    AlreadyQuarantined(u64),
}

/// Keep the received bytes alive alongside their verified facts until the
/// last stitch attempt finishes. Only a locally published checkpoint can
/// use its original path and the parts prepared during capture.
pub(crate) struct VerifiedCheckpoint {
    pub(crate) checkpoint: Checkpoint,
    snapshot: Option<PrivateStaging>,
}

impl VerifiedCheckpoint {
    pub(crate) fn snapshot_path(&self) -> Option<&Path> {
        self.snapshot.as_ref().map(PrivateStaging::path)
    }
}

/// A real copy outside the received folder, never a link. Bound the copy
/// to the opened file's size so a growing input cannot keep it running.
fn snapshot(path: &Path) -> Result<(PrivateStaging, u64), ManifestError> {
    let source = crate::single_name::open_readonly_nofollow(path).map_err(|e| io(path, e))?;
    let size = source.metadata().map_err(|e| io(path, e))?.len();
    let dir = cut_media::private_work::session_dir()
        .map_err(|e| ManifestError::Invalid(format!("cannot stage a checkpoint: {e}")))?;
    let stage = PrivateStaging::create(&dir, "checkpoint", "input.mp4").map_err(|e| io(&dir, e))?;
    let mut output = std::fs::File::create_new(stage.path()).map_err(|e| io(stage.path(), e))?;
    let copied =
        std::io::copy(&mut source.take(size), &mut output).map_err(|e| io(stage.path(), e))?;
    if copied != size {
        return Err(ManifestError::Invalid(
            "checkpoint changed during copying".into(),
        ));
    }
    Ok((stage, copied))
}

pub(crate) fn verified_prefix(
    root: &Path,
    segments: &[Checkpoint],
    ffmpeg: &str,
    ffprobe: &str,
) -> Result<(Vec<VerifiedCheckpoint>, Option<PrefixIssue>), ManifestError> {
    verify_segments(root, segments, ffmpeg, ffprobe, None)
}

pub(crate) fn verified_recovery_prefix(
    root: &Path,
    manifest: &crate::CaptureManifest,
    ffmpeg: &str,
    ffprobe: &str,
) -> Result<(Vec<VerifiedCheckpoint>, Option<PrefixIssue>), ManifestError> {
    verify_segments(
        root,
        &manifest.checkpoints,
        ffmpeg,
        ffprobe,
        Some(&manifest.start),
    )
}

fn verify_segments(
    root: &Path,
    segments: &[Checkpoint],
    ffmpeg: &str,
    ffprobe: &str,
    recovery: Option<&crate::CaptureStart>,
) -> Result<(Vec<VerifiedCheckpoint>, Option<PrefixIssue>), ManifestError> {
    let mut usable = Vec::new();
    for segment in segments {
        if segment.file != checkpoint_name(segment.sequence) {
            return Err(ManifestError::Invalid("checkpoint path mismatch".into()));
        }
        let path = checkpoint_path(root, segment.sequence);
        if !is_local_checkpoint_file(root, segment.sequence)? {
            if is_missing(&path)? && is_quarantined_checkpoint(root, segment.sequence)? {
                return Ok((
                    usable,
                    Some(PrefixIssue::AlreadyQuarantined(segment.sequence)),
                ));
            }
            return Ok((usable, Some(PrefixIssue::MissingEvidence)));
        }
        // A journal and segment can both come from the sender. Only a
        // matching outside origin record and the current file's digest
        // together allow Stop to skip another full decode.
        if let Some(trusted) = local_checkpoint(&path, segment)? {
            usable.push(VerifiedCheckpoint {
                checkpoint: trusted,
                snapshot: None,
            });
            continue;
        }
        let (snapshot, bytes) = snapshot(&path)?;
        let hash = sha256(snapshot.path())?;
        // Even a hash mismatch cannot trigger quarantine during a tool
        // outage. Propagate verification errors before classifying it.
        let Some(actual) = verify_checkpoint_media(ffmpeg, ffprobe, snapshot.path())? else {
            return Ok((usable, Some(PrefixIssue::Corrupt(segment.sequence))));
        };
        if hash != segment.sha256 {
            return Ok((usable, Some(PrefixIssue::Corrupt(segment.sequence))));
        }
        let mut verified = segment.clone();
        if let Some(recorded) = verified.media.as_mut() {
            if !matches_expected(recorded, &actual) {
                if bytes != segment.bytes
                    || segment.held_last_frame_ms.is_some()
                    || !crate::media::macos::matches_legacy(
                        recovery,
                        ffprobe,
                        snapshot.path(),
                        recorded,
                        &actual,
                    )?
                {
                    return Ok((usable, Some(PrefixIssue::Corrupt(segment.sequence))));
                }
                // Stitch only displayed frames. The original journal stays intact.
                recorded.decoded_video_frames = actual.decoded_video_frames;
            }
            // The journal's claim about the capturing system is a hint for an
            // untagged file only (a stitch ignores it for a named matrix).
            let platform = recorded
                .color
                .as_ref()
                .and_then(|color| color.platform.clone());
            recorded.color = actual.color;
            if let Some(color) = recorded.color.as_mut() {
                color.platform = platform;
            }
            recorded.width = actual.width;
            recorded.height = actual.height;
        } else {
            // Older journals lack media facts. Retain the single verified
            // decode instead of probing the received path again.
            verified.media = Some(actual);
        }
        usable.push(VerifiedCheckpoint {
            checkpoint: verified,
            snapshot: Some(snapshot),
        });
    }
    Ok((usable, None))
}

fn local_checkpoint(
    path: &Path,
    segment: &Checkpoint,
) -> Result<Option<Checkpoint>, ManifestError> {
    // Look up a candidate by its journal hash first so a received file
    // without an origin record is only ever read to make the snapshot.
    let Some(bound) = cut_media::cache_trust::trusted_facts(path, &segment.sha256)
        .and_then(|text| serde_json::from_str::<BoundColor>(&text).ok())
    else {
        return Ok(None);
    };
    let mut trusted = segment.clone();
    let Some(media) = trusted.media.as_mut() else {
        return Ok(None);
    };
    if sha256(path)? != segment.sha256 {
        return Ok(None);
    }
    bound.apply(media);
    Ok(Some(trusted))
}

pub(crate) fn quarantine(root: &Path, sequence: u64) -> Result<std::path::PathBuf, ManifestError> {
    if !is_local_checkpoint_file(root, sequence)? {
        return Err(ManifestError::Invalid(
            "unsafe checkpoint for quarantine".into(),
        ));
    }
    let bad = checkpoint_path(root, sequence);
    let dir = root.join("quarantine");
    std::fs::create_dir_all(&dir).map_err(|source| crate::manifest::io(&dir, source))?;
    if !is_plain_dir(&dir)? {
        return Err(ManifestError::Invalid("unsafe quarantine directory".into()));
    }
    let target = quarantine_path(root, sequence);
    match std::fs::symlink_metadata(&target) {
        Ok(_) => {
            return Err(ManifestError::Invalid(
                "quarantine target already exists".into(),
            ))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => return Err(crate::manifest::io(&target, source)),
    }
    std::fs::rename(&bad, &target).map_err(|source| crate::manifest::io(&target, source))?;
    Ok(target)
}

pub(crate) fn quarantine_path(root: &Path, sequence: u64) -> std::path::PathBuf {
    root.join("quarantine")
        .join(format!("segment-{sequence:06}.mp4.corrupt"))
}

fn is_quarantined_checkpoint(root: &Path, sequence: u64) -> Result<bool, ManifestError> {
    let dir = root.join("quarantine");
    Ok(is_plain_dir(&dir)? && is_plain_regular_file(&quarantine_path(root, sequence))?)
}

fn is_missing(path: &Path) -> Result<bool, ManifestError> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Ok(_) => Ok(false),
        Err(source) => Err(io(path, source)),
    }
}
