//! Types shared by the macOS checkpoint worker and its screen route.

use super::*;
use record_core::{error_codes, RecordError};

pub(crate) struct SegmentRun<'a> {
    pub(crate) stream: &'a mut SCStream,
    pub(crate) stream_admission: StreamAdmission,
    pub(crate) region_mode: Option<crate::macos_region_mode::RegionModeGuard>,
    pub(crate) writer: ScreenWriter,
    pub(crate) writer_stage: Option<record_recovery::PrivateStaging>,
    pub(crate) fresh_frame: FreshFrame,
    pub(crate) writer_size: (u32, u32, u32),
    pub(crate) segment: Option<(u64, PathBuf)>,
    pub(crate) checkpoints: &'a mut Option<Checkpoints>,
    pub(crate) start: Instant,
    pub(crate) cfg: &'a CaptureConfig,
    pub(crate) stop: &'a Arc<AtomicBool>,
    pub(crate) resume_monitor_id: Option<&'a str>,
    pub(crate) source: &'a SourceStatus,
    pub(crate) source_owner: &'a Arc<SourceStatus>,
    pub(crate) region_terminal: crate::macos_region_terminal::RegionTerminalSink,
    pub(crate) input_source_change: crate::macos_input::SourceInputChange,
    pub(crate) audio_ready: &'a dyn Fn(crate::RecordingStream) -> bool,
    pub(crate) sys_tap: &'a mut Option<SystemAudioTap>,
    pub(crate) input: InputListener,
    pub(crate) out_dir: &'a Path,
    pub(crate) clear_preview: &'a mut dyn FnMut(),
    pub(crate) ffmpeg: String,
    pub(crate) ffprobe: String,
}

pub(crate) struct SegmentsDone {
    pub(crate) duration_ms: u64,
    pub(crate) sealed_input: InputSnapshot,
    pub(crate) stopped_system_audio: Option<SystemAudioResult>,
    pub(crate) spool: SystemAudioSpool,
    pub(crate) notes: Vec<String>,
}

pub(super) struct Resumed {
    pub stage: record_recovery::PrivateStaging,
    pub segment: (u64, PathBuf),
    pub at_ms: u64,
}

pub(crate) fn finish_error(context: &str, cause: impl std::fmt::Display) -> RecordError {
    RecordError::new(error_codes::CAPTURE, context, cause.to_string()).with_action(
        "start the recording again; if it fails the same way, quit and reopen ShellX Cut, then record once more",
    )
}
