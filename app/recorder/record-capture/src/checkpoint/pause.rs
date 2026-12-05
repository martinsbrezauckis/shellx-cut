//! The checkpoint owner's durable pause entries, shared by native routes.

use record_core::{error_codes, RecordError, Result};
#[cfg(any(
    all(windows, feature = "capture-windows"),
    all(target_os = "macos", feature = "capture-macos")
))]
use record_recovery::MediaFacts;
use record_recovery::{EmptyOpenPart, ManifestError, PauseSpans, SettingsCut};
use std::path::Path;
#[cfg(any(
    all(windows, feature = "capture-windows"),
    all(target_os = "macos", feature = "capture-macos")
))]
use std::path::PathBuf;

use super::Checkpoints;

/// A camera-only cut leaves a verified screen prefix. The final source name
/// remains reserved until camera finalization has passed its content check.
pub(crate) fn screen_source_extent(root: &Path) -> (&'static str, Option<u64>) {
    let camera_cut = record_recovery::read_manifest(root)
        .ok()
        .and_then(|manifest| {
            manifest
                .settings_cuts()
                .iter()
                .find(|cut| cut.screen_end.is_some())
                .map(|cut| cut.recorded_ms)
        });
    match camera_cut {
        Some(at) => ("screen-prefix.mp4", Some(at)),
        None => ("source.mp4", None),
    }
}

impl Checkpoints {
    #[cfg(any(
        all(windows, feature = "capture-windows"),
        all(target_os = "macos", feature = "capture-macos")
    ))]
    pub(crate) fn stitch_after_screen_end(
        &self,
        ffmpeg: &str,
        ffprobe: &str,
    ) -> Result<(PathBuf, MediaFacts, Vec<String>)> {
        self.stitch(ffmpeg, ffprobe, screen_source_extent(&self.root).0)
    }
    /// Append the press boundary only after the current writer is sealed and
    /// its checkpoint has been published. No new writer is reserved here.
    #[allow(
        dead_code,
        reason = "shared by native pause adapters during staged integration"
    )]
    pub(crate) fn pause_start(&mut self, at_ms: u64) -> Result<()> {
        self.owner
            .pause_start(at_ms)
            .map_err(|cause| pause_storage_error("The paused recording could not be saved.", cause))
    }

    /// A frame-free open writer contributes no media. P0 drops its journal
    /// reservation and the next writer reuses that same sequence.
    #[allow(
        dead_code,
        reason = "shared by native pause adapters during staged integration"
    )]
    pub(crate) fn pause_start_dropping_empty(
        &mut self,
        at_ms: u64,
        sequence: u64,
        open_part: EmptyOpenPart<'_>,
    ) -> Result<()> {
        self.owner
            .pause_start_dropping_empty(at_ms, sequence, open_part)
            .map_err(|cause| {
                pause_storage_error("The paused recording could not be saved.", cause)
            })?;
        self.next = self.owner.manifest().next_sequence();
        Ok(())
    }

    /// Durably end the pause and reserve its resumed writer together.
    #[allow(
        dead_code,
        reason = "only native routes with linked pause controls use this"
    )]
    pub(crate) fn resume_segment(
        &mut self,
        at_ms: u64,
        windows_wgc: bool,
    ) -> Result<(u64, std::path::PathBuf)> {
        self.resume_segment_with_settings(at_ms, windows_wgc, None)
    }

    pub(crate) fn resume_segment_with_settings(
        &mut self,
        at_ms: u64,
        windows_wgc: bool,
        settings_cut: Option<SettingsCut>,
    ) -> Result<(u64, std::path::PathBuf)> {
        let sequence = self.next;
        let path = self
            .owner
            .resume_segment_with_settings(sequence, at_ms, windows_wgc, settings_cut)
            .map_err(|cause| {
                pause_storage_error("The resumed recording could not be saved.", cause)
            })?;
        self.next = self.next.saturating_add(1);
        Ok((sequence, path))
    }

    /// The matching Resume boundary is durable before a new writer opens.
    #[allow(
        dead_code,
        reason = "shared by native pause adapters during staged integration"
    )]
    pub(crate) fn pause_end(&mut self, at_ms: u64) -> Result<()> {
        self.owner.pause_end(at_ms).map_err(|cause| {
            pause_storage_error("The resumed recording could not be saved.", cause)
        })
    }

    #[cfg(any(
        test,
        all(target_os = "linux", feature = "capture-linux"),
        all(target_os = "macos", feature = "capture-macos"),
        all(windows, feature = "capture-windows")
    ))]
    pub(crate) fn resume_camera_segment(
        &mut self,
        at_ms: u64,
        generation: u64,
        settings_cut: Option<SettingsCut>,
    ) -> Result<()> {
        self.owner
            .resume_camera_segment(at_ms, generation, settings_cut)
            .map_err(|cause| {
                pause_storage_error("The resumed recording could not be saved.", cause)
            })
    }

    /// Remove only a closed, zero-time empty terminal reservation. This is
    /// neither a Pause nor permission to change the recorded time.
    #[allow(
        dead_code,
        reason = "shared by native pause adapters during staged integration"
    )]
    pub(crate) fn discard_empty_open_at_stop(
        &mut self,
        sequence: u64,
        at_ms: u64,
        open_part: EmptyOpenPart<'_>,
    ) -> Result<()> {
        self.owner
            .discard_empty_open_at_stop(sequence, at_ms, open_part)
            .map_err(|cause| {
                pause_storage_error("The recording checkpoint could not be saved.", cause)
            })?;
        self.next = self.owner.manifest().next_sequence();
        Ok(())
    }

    #[allow(
        dead_code,
        reason = "shared by native pause adapters during staged integration"
    )]
    pub(crate) fn pause_spans(&self) -> &PauseSpans {
        self.owner.manifest().pause_spans()
    }

    #[cfg(any(
        test,
        all(windows, feature = "capture-windows"),
        all(target_os = "macos", feature = "capture-macos")
    ))]
    pub(crate) fn compact_screen_stop_ms(
        &self,
        native_end_ms: u64,
        shared_stop_ms: Option<u64>,
    ) -> u64 {
        let pauses = self.pause_spans();
        let compact_end_ms = pauses.compact(native_end_ms);
        if pauses.is_empty() {
            return compact_end_ms;
        }
        // Journal edges are recorded in whole milliseconds while the shared
        // clock keeps exact instants. Compaction can round past the Stop edge.
        compact_end_ms.min(shared_stop_ms.unwrap_or(compact_end_ms))
    }
}

// Runs on the error path of the gate-held Resume commit. Classify the
// error without formatting its data or touching the filesystem.
pub(super) fn pause_storage_error(message: &str, cause: ManifestError) -> RecordError {
    let (code, kind) = match cause {
        ManifestError::Io { source, .. } => (
            error_codes::IO,
            format!("Recording journal I/O ({:?}).", source.kind()),
        ),
        ManifestError::Corrupt(_) => (
            error_codes::CAPTURE,
            "The recording journal is damaged.".into(),
        ),
        ManifestError::Json(_) => (
            error_codes::CAPTURE,
            "The recording journal entry could not be encoded.".into(),
        ),
        ManifestError::Invalid(_) => (
            error_codes::CAPTURE,
            "The recording journal rejected this transition.".into(),
        ),
        ManifestError::StitchLimit(_) => (
            error_codes::CAPTURE,
            "The recording journal reached a limit.".into(),
        ),
    };
    RecordError::new(code, message, kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn screen_normalization_uses_the_committed_camera_cut_instead_of_the_take_end() {
        let root = tempfile::tempdir().unwrap();
        let mut owner = record_recovery::ManifestOwner::begin(
            root.path(),
            record_recovery::CaptureStart::new("camera-only", 15_000),
        )
        .unwrap();
        owner.pause_start(1_000).unwrap();
        owner.pause_end(2_000).unwrap();
        owner.pause_start(4_000).unwrap();
        assert_eq!(screen_source_extent(root.path()), ("source.mp4", None));

        let cut = SettingsCut {
            generation: 4,
            recorded_ms: 0,
            screen_source: None,
            screen_end: Some(record_recovery::ScreenEndCause::ChoseCameraOnly),
            camera_presentation: Some(record_recovery::RecordedCameraPresentation::Separate),
            camera_layout: None,
            camera_ended: false,
            microphone_enabled: None,
            system_audio_enabled: None,
        };
        owner.resume_camera_segment(5_000, 4, Some(cut)).unwrap();
        owner.pause_start(8_000).unwrap();
        assert_eq!(
            screen_source_extent(root.path()),
            ("screen-prefix.mp4", Some(3_000))
        );
    }

    #[test]
    fn resumed_screen_stop_uses_the_shared_clock_after_rounding() {
        let root = tempfile::tempdir().unwrap();
        let mut owner = record_recovery::ManifestOwner::begin(
            root.path(),
            record_recovery::CaptureStart::new("resumed-stop-clock", 15_000),
        )
        .unwrap();
        let mut clock = crate::LogicalSessionClock::default();
        let origin = Instant::now();
        let pause = Duration::from_micros(4_861_100);
        let resume = Duration::from_micros(11_638_900);
        let stop = Duration::from_micros(17_690_200);

        clock.apply_at(crate::SessionTransition::Start, origin);
        clock.apply_at(crate::SessionTransition::PauseRequested, origin + pause);
        owner.pause_start(pause.as_millis() as u64).unwrap();
        clock.apply_at(crate::SessionTransition::PauseCompleted, origin + pause);
        clock.apply_at(crate::SessionTransition::ResumeRequested, origin + resume);
        owner.pause_end(resume.as_millis() as u64).unwrap();
        clock.apply_at(crate::SessionTransition::ResumeCompleted, origin + resume);
        clock.apply_at(crate::SessionTransition::Stop, origin + stop);

        let checkpoints = Checkpoints {
            root: root.path().to_path_buf(),
            owner,
            interval_ms: 15_000,
            next: 0,
        };
        let native_end_ms = stop.as_millis() as u64;
        let shared_stop_ms = clock.logical_elapsed_at(origin + stop).as_millis() as u64;
        assert_eq!(checkpoints.pause_spans().compact(native_end_ms), 10_913);
        assert_eq!(shared_stop_ms, 10_912);
        assert_eq!(
            checkpoints.compact_screen_stop_ms(native_end_ms, Some(shared_stop_ms)),
            shared_stop_ms
        );
        assert_eq!(
            checkpoints.compact_screen_stop_ms(native_end_ms - 2, Some(shared_stop_ms)),
            10_911,
            "a shorter native prefix stays short"
        );
        assert_eq!(
            checkpoints.compact_screen_stop_ms(native_end_ms, None),
            10_913
        );
    }
}
