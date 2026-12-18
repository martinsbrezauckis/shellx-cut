//! Native-encoder staging and immutable checkpoint publication.

use std::fs;
use std::path::Path;

use crate::contract::{Checkpoint, CheckpointFacts, ManifestError, MediaFacts, OpenCheckpoint};
use crate::journal::Entry;
use crate::manifest::{
    checkpoint_name, checkpoint_path, io, is_local_checkpoint_file, is_plain_dir,
    is_plain_regular_file, staging_name, ManifestOwner,
};
use crate::settings_cut::SettingsCut;
use crate::staging::{PrivateStaging, PrivateStagingGuard, SharedPrivateStaging};
use crate::stitch::plan::MAX_TAKE_MS;

impl ManifestOwner {
    /// Reserve one private, absent output leaf while retaining the fixed logical
    /// journal staging name. Native encoders may reject a pre-created file.
    pub fn begin_segment(
        &mut self,
        sequence: u64,
        start_ms: u64,
    ) -> Result<std::path::PathBuf, ManifestError> {
        self.ensure_can_begin(sequence, start_ms)?;
        let staging = PrivateStaging::create(
            &self.root,
            &format!("checkpoint-{sequence:06}"),
            "segment.mp4",
        )
        .map_err(|source| io(&self.root, source))?;
        self.begin_segment_with_staging(sequence, start_ms, staging)
    }

    /// Reserve the compact private stage required by the Windows Graphics
    /// Capture encoder. The logical journal entry intentionally remains the
    /// same platform-neutral checkpoint name.
    pub fn begin_windows_wgc_segment(
        &mut self,
        sequence: u64,
        start_ms: u64,
    ) -> Result<std::path::PathBuf, ManifestError> {
        self.ensure_can_begin(sequence, start_ms)?;
        let staging = PrivateStaging::create_windows_wgc(&self.root)
            .map_err(|source| io(&self.root, source))?;
        self.begin_segment_with_staging(sequence, start_ms, staging)
    }

    /// Close the current pause and reserve its resumed writer with one
    /// journal append. All fallible staging work precedes that append.
    pub fn resume_segment(
        &mut self,
        sequence: u64,
        at_ms: u64,
        windows_wgc: bool,
    ) -> Result<std::path::PathBuf, ManifestError> {
        self.resume_segment_with_settings(sequence, at_ms, windows_wgc, None)
    }

    pub fn resume_segment_with_settings(
        &mut self,
        sequence: u64,
        at_ms: u64,
        windows_wgc: bool,
        mut settings_cut: Option<SettingsCut>,
    ) -> Result<std::path::PathBuf, ManifestError> {
        self.ensure_writable()?;
        if self.manifest.receipt.is_some()
            || !self.manifest.openings.is_empty()
            || sequence != self.manifest.next_sequence()
        {
            return Err(ManifestError::Invalid(
                "invalid paused checkpoint reservation".into(),
            ));
        }
        let pauses = self.prepare_settings_cut(at_ms, &mut settings_cut)?;
        if self
            .manifest
            .settings_cuts
            .iter()
            .any(|cut| cut.screen_end.is_some())
            || settings_cut
                .as_ref()
                .is_some_and(|cut| cut.screen_end.is_some())
        {
            return Err(ManifestError::Invalid(
                "cannot reserve a retired screen".into(),
            ));
        }
        let staging = if windows_wgc {
            PrivateStaging::create_windows_wgc(&self.root)
        } else {
            PrivateStaging::create(
                &self.root,
                &format!("checkpoint-{sequence:06}"),
                "segment.mp4",
            )
        }
        .map_err(|source| io(&self.root, source))?;
        self.append(&Entry::PauseEnd {
            at_ms,
            resumed_sequence: Some(sequence),
            resumed_camera_generation: None,
            settings_cut: settings_cut.clone(),
        })?;
        self.manifest.pauses = pauses;
        self.manifest.settings_cuts.extend(settings_cut);
        self.manifest.openings.push(OpenCheckpoint {
            sequence,
            staging: staging_name(sequence),
            start_ms: at_ms,
        });
        let path = staging.path().to_path_buf();
        self.staging = Some(PrivateStagingGuard::new(staging));
        Ok(path)
    }

    fn begin_segment_with_staging(
        &mut self,
        sequence: u64,
        start_ms: u64,
        staging: PrivateStaging,
    ) -> Result<std::path::PathBuf, ManifestError> {
        let logical_staging = staging_name(sequence);
        if let Err(error) = self.append(&Entry::Open(OpenCheckpoint {
            sequence,
            staging: logical_staging.clone(),
            start_ms,
        })) {
            let _ = staging.cleanup();
            return Err(error);
        }
        self.manifest.openings.push(OpenCheckpoint {
            sequence,
            staging: logical_staging,
            start_ms,
        });
        let path = staging.path().to_path_buf();
        self.staging = Some(PrivateStagingGuard::new(staging));
        Ok(path)
    }

    /// Share ownership of the currently open private staging directory so a
    /// timed-out native writer can retain it in a background reaper.
    pub fn active_staging(&self) -> Option<SharedPrivateStaging> {
        self.staging.as_ref().map(PrivateStagingGuard::share)
    }

    fn ensure_can_begin(&self, sequence: u64, start_ms: u64) -> Result<(), ManifestError> {
        self.ensure_writable()?;
        if self.manifest.receipt.is_some() {
            return Err(ManifestError::Invalid("capture already completed".into()));
        }
        if !self.manifest.pauses.is_empty() {
            if self.manifest.pauses.open_start_ms().is_some() {
                return Err(ManifestError::Invalid(
                    "cannot open checkpoint while recording is paused".into(),
                ));
            }
            if start_ms > MAX_TAKE_MS {
                return Err(ManifestError::Invalid(format!(
                    "checkpoint start exceeds maximum recording duration ({MAX_TAKE_MS} ms)"
                )));
            }
            if self
                .manifest
                .pauses
                .last_end_ms()
                .is_some_and(|end| start_ms < end)
            {
                return Err(ManifestError::Invalid(
                    "checkpoint start precedes prior pause end".into(),
                ));
            }
        }
        if !self.manifest.openings.is_empty() {
            return Err(ManifestError::Invalid(
                "previous checkpoint is still open or unpublished".into(),
            ));
        }
        if sequence != self.manifest.checkpoints.len() as u64 {
            return Err(ManifestError::Invalid(
                "segment sequence is not contiguous".into(),
            ));
        }
        Ok(())
    }

    /// Validate the native encoder result, then atomically publish the logical
    /// checkpoint name only when no prior checkpoint already owns it.
    pub fn publish(
        &mut self,
        sequence: u64,
        staging: &Path,
        facts: CheckpointFacts,
        media: MediaFacts,
    ) -> Result<Checkpoint, ManifestError> {
        self.publish_with_held_tail(sequence, staging, facts, media, None)
    }

    /// Keep a closed GStreamer fragment when validation or publication fails.
    /// A failed move leaves the stage reservation alive on disk for inspection.
    #[cfg(target_os = "linux")]
    pub fn preserve_failed_gst_fragment(
        &mut self,
        sequence: u64,
    ) -> Result<Option<std::path::PathBuf>, ManifestError> {
        let Some(stage) = self.staging.take().and_then(|guard| guard.take()) else {
            // Publication may have moved the file before a later journal error.
            return Ok(None);
        };
        let source = stage.path().to_path_buf();
        let kept = self
            .root
            .join(format!("unpublished-fragment-{sequence:06}.mp4"));
        match crate::atomic::publish_new_synced(&source, &kept) {
            Ok(()) => {
                drop(stage);
                Ok(Some(kept))
            }
            Err(cause) => {
                // Dropping PrivateStaging would unlink the only copy.
                std::mem::forget(stage);
                Err(io(&source, cause))
            }
        }
    }

    /// Publish an explicitly marked held frame for a WGC span with zero
    /// accepted native frames. The media still passes normal verification.
    pub fn publish_held_tail(
        &mut self,
        sequence: u64,
        staging: &Path,
        facts: CheckpointFacts,
        media: MediaFacts,
    ) -> Result<Checkpoint, ManifestError> {
        let held_ms = facts.end_ms.saturating_sub(facts.start_ms);
        if held_ms == 0 || sequence == 0 {
            return Err(ManifestError::Invalid(
                "held tail needs an earlier checkpoint".into(),
            ));
        }
        self.publish_with_held_tail(sequence, staging, facts, media, Some(held_ms))
    }

    fn publish_with_held_tail(
        &mut self,
        sequence: u64,
        staging: &Path,
        facts: CheckpointFacts,
        mut media: MediaFacts,
        held_last_frame_ms: Option<u64>,
    ) -> Result<Checkpoint, ManifestError> {
        self.ensure_writable()?;
        if facts.end_ms <= facts.start_ms
            || (!self.manifest.pauses.is_empty()
                && (self.manifest.pauses.open_start_ms().is_some()
                    || facts.start_ms > MAX_TAKE_MS
                    || facts.end_ms > MAX_TAKE_MS
                    || facts.event_offset_ms > MAX_TAKE_MS
                    || self
                        .manifest
                        .pauses
                        .last_end_ms()
                        .is_some_and(|end| facts.start_ms < end)))
            || sequence != self.manifest.checkpoints.len() as u64
            || !self
                .manifest
                .openings
                .iter()
                .any(|open| open.sequence == sequence)
        {
            return Err(ManifestError::Invalid(
                "checkpoint facts or sequence are invalid".into(),
            ));
        }
        if self
            .staging
            .as_ref()
            .and_then(PrivateStagingGuard::path)
            .as_deref()
            != Some(staging)
            || !is_plain_regular_file(staging)?
        {
            return Err(ManifestError::Invalid(
                "staging segment is not the expected local regular file".into(),
            ));
        }
        let meta = fs::symlink_metadata(staging).map_err(|source| io(staging, source))?;
        if meta.len() == 0 || !is_plain_dir(&self.root.join("checkpoints"))? {
            return Err(ManifestError::Invalid(
                "staging segment or checkpoint directory is unsafe".into(),
            ));
        }
        let file = checkpoint_name(sequence);
        let final_path = checkpoint_path(&self.root, sequence);
        crate::atomic::publish_new_synced(staging, &final_path)
            .map_err(|source| io(&final_path, source))?;
        if let Some(staging) = self.staging.take() {
            let _ = staging.cleanup();
        }
        if !is_local_checkpoint_file(&self.root, sequence)? {
            return Err(ManifestError::Invalid(
                "published checkpoint is not a local regular file".into(),
            ));
        }
        let sha256 = crate::manifest::sha256(&final_path)?;
        // The origin record (outside the capture folder) is what lets this
        // engine's own Stop and recovery skip decoding this checkpoint again.
        cut_media::cache_trust::remember_hash(&final_path, &sha256);
        // What the verified bytes say about colour, and the system that made
        // them, are kept with the origin record too: Stop and recovery read a
        // trusted checkpoint by these, never by the journal's copy.
        if let Some(color) = media.color.as_mut() {
            color.platform = Some(cut_media::video_color::host_capture_platform().into());
        }
        cut_media::cache_trust::remember_facts(
            &final_path,
            &sha256,
            crate::color::BoundColor::of(&media)
                .and_then(|bound| serde_json::to_string(&bound).ok())
                .as_deref(),
        );
        let checkpoint = Checkpoint {
            sequence,
            file,
            bytes: meta.len(),
            sha256,
            facts,
            media: Some(media),
            held_last_frame_ms,
        };
        self.append(&Entry::Checkpoint(checkpoint.clone()))?;
        self.manifest.checkpoints.push(checkpoint.clone());
        self.manifest
            .openings
            .retain(|open| open.sequence != sequence);
        Ok(checkpoint)
    }
}
