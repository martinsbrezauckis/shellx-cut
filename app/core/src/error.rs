//! error.rs — actionable error type + the universal verb envelope (public verb contract).
//!
//! Role: every verb returns `VerbResult` — `{ok, result?, op_ids?, error?}`.
//! Errors MUST be actionable: code + message + clip/timecode context + cause
//! (errors contract: "errors that tell the agent what to do next").
//! Dependencies: serde, serde_json, thiserror. Primary callers: all crates;
//! the server serializes VerbResult verbatim as the REST/MCP response body.

use serde::{Deserialize, Serialize};

/// Stable machine-readable error codes. String-typed in JSON; this enum-like
/// module keeps the canon in one place so agents can match on them.
pub mod codes {
    pub const NOT_FOUND: &str = "not_found";
    /// The recording has no playable video, sound or camera to recover.
    pub const NOTHING_RECOVERABLE: &str = "nothing_recoverable";
    pub const INVALID_ARGS: &str = "invalid_args";
    pub const CONFLICT: &str = "conflict";
    pub const NO_PROJECT: &str = "no_project";
    pub const IO: &str = "io";
    pub const FFMPEG: &str = "ffmpeg";
    pub const SIDECAR: &str = "sidecar";
    /// A required external tool (ffmpeg or ffprobe) is not installed where
    /// Cut looks. The step was refused before it changed anything; the
    /// suggested_action says how to get the tool (system.fetch_tool where a
    /// built-in download exists, otherwise the platform's install steps or
    /// system.set_ffmpeg).
    pub const TOOL_MISSING: &str = "tool_missing";
    /// The file exists but is not a video, audio or image file that Cut can
    /// read (a renamed text file, an empty file, a damaged file). Nothing was
    /// added to the project; the suggested_action says how to get a usable copy.
    pub const UNREADABLE_MEDIA: &str = "unreadable_media";
    /// The project's frame size is odd (an older project), and a video export
    /// at the project size needs even sides. Refused before anything runs;
    /// the suggested_action is the exact `project.format` call to fix it.
    pub const ODD_PROJECT_SIZE: &str = "odd_project_size";
    /// The request is valid but this platform has no built-in way to do it
    /// (e.g. no built-in FFmpeg download for this OS/architecture).
    pub const UNSUPPORTED_PLATFORM: &str = "unsupported_platform";
    /// ShellX Motion stopped a render at the caller's or user's request. This
    /// is terminal and must never be treated as a retryable render failure.
    pub const RENDER_CANCELLED: &str = "render_cancelled";
    /// ShellX Motion could not admit the work before its machine-wide queue
    /// deadline. The render never started and may be retried later.
    pub const JOB_QUEUE_TIMEOUT: &str = "job_queue_timeout";
    /// No Motion job exists for the supplied id in the active workspace scope.
    pub const JOB_UNKNOWN: &str = "job_unknown";
    /// The Motion job existed, but its terminal record has left retention.
    pub const JOB_EXPIRED: &str = "job_expired";
    /// The Motion job exists but belongs to another caller scope.
    pub const JOB_NOT_VISIBLE: &str = "job_not_visible";
    pub const JOB_FAILED: &str = "job_failed";
    pub const UNIMPLEMENTED: &str = "unimplemented";
    pub const NO_UI_CLIENT: &str = "no_ui_client";
    /// A safety guard refused an operation that is probably a mistake (e.g.
    /// transcript.remove_silences deleting >80% of the timeline — regression
    /// the totality guard: on fully-silent footage it removed 99.4%). The error's
    /// suggested_action names the explicit override arg to proceed anyway.
    pub const GUARDRAIL: &str = "guardrail";
    /// A render could not get the memory it needs: the system stopped ffmpeg
    /// (out-of-memory kill) or an allocation failed, or the render plan needs
    /// more memory than this computer has. The suggested_action lists the
    /// ways to make the render lighter.
    pub const OUT_OF_MEMORY: &str = "out_of_memory";
    /// The output drive has less free space than the render needs, or it
    /// filled up while writing. The suggested_action says how much to free.
    pub const NOT_ENOUGH_SPACE: &str = "not_enough_space";
    /// A render's ffmpeg stopped working: for the stall time it wrote no new
    /// output and used almost no processor time, so the engine ended it
    /// instead of letting the job read "running" for ever. The message names
    /// the part of the timeline (and the clip) it was making; the cause says
    /// whether it was held at its memory limit; the suggested_action says
    /// what to change before exporting again.
    pub const RENDER_STALLED: &str = "render_stalled";
}

/// The actionable error (public verb contract:
/// `error{code,message,clip_id?,at_ms?,cause,suggested_action?}`).
/// `cause` is required by the contract: the underlying reason in plain words
/// (e.g. the ffmpeg stderr tail, the missing path) so the agent can act.
#[derive(Debug, Clone, Serialize, Deserialize, thiserror::Error)]
#[error("{code}: {message} (cause: {cause})")]
pub struct CutError {
    pub code: String,
    pub message: String,
    /// Clip the error pertains to, when known — lets the agent jump there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_id: Option<String>,
    /// Timeline position the error pertains to, when known (ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<u64>,
    /// Underlying cause in plain words. Required.
    pub cause: String,
    /// What the agent should do next, when a clear next step exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_action: Option<String>,
    /// The tool or condition this refusal is about (an id of
    /// schema/requirements.json). The server fills its name and where to get
    /// it from the registry before the answer leaves the engine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Boxed so an error stays small inside the many enums that carry one.
    pub requirement: Option<Box<MissingRequirement>>,
    /// Numeric I/O diagnostics for callers that replace the wire text.
    #[serde(skip)]
    pub io_diagnostic: Option<IoDiagnostic>,
    /// What this error is, for callers that act on it. Callers match this,
    /// never the wording of `message` or `cause`. It never leaves the process.
    #[serde(skip)]
    pub marker: Option<ErrorMarker>,
}

/// Equality is about what the error says, as serialized: the in-process
/// [`ErrorMarker`] is provenance and is not compared, so an error equals its
/// copy that went through a file or the wire and lost the marker.
impl PartialEq for CutError {
    fn eq(&self, other: &Self) -> bool {
        self.code == other.code
            && self.message == other.message
            && self.clip_id == other.clip_id
            && self.at_ms == other.at_ms
            && self.cause == other.cause
            && self.suggested_action == other.suggested_action
            && self.requirement == other.requirement
            && self.io_diagnostic == other.io_diagnostic
    }
}

/// A typed marker on a [`CutError`] that code can rely on while the wording
/// stays free to change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorMarker {
    /// The media inspector ran and rejected the file. `message` and `cause`
    /// are fixed Cut sentences (no path, no tool output).
    ProbeRejected,
    /// An `unreadable_media` error whose `cause` names this full file path (the
    /// import verbs show it; a failed-job notice replaces it, keeping the rest).
    FilePathInCause(Box<str>),
    /// `message` and/or `cause` of this error embed words that did NOT come
    /// from Cut: a tool's stderr, an operating-system error, helper or sidecar
    /// output, a parser's text. The failed-job boundary replaces them with a
    /// fixed Cut sentence. An error without this marker is Cut's own text and
    /// passes that boundary unchanged. Set it where the outside text is put in.
    OutsideText,
    /// Only `cause` embeds outside words; `message` is Cut's own sentence and
    /// stays. The failed-job boundary replaces the cause with a fixed sentence.
    OutsideCause,
    /// `message` and/or `cause` are Cut's own sentences but name this full
    /// file path. The failed-job boundary replaces only the path (by "the
    /// file") in both fields and keeps Cut's words around it.
    PathInText(Box<str>),
    /// Cut's `message` names this full file path and the `cause` is outside
    /// words (an operating-system error, tool stderr). The failed-job boundary
    /// keeps Cut's message with the path replaced by "the file" and replaces
    /// the cause with a fixed sentence.
    PathInTextOutsideCause(Box<str>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IoDiagnostic {
    pub kind: std::io::ErrorKind,
    pub native_code: Option<i32>,
    /// The operation whose journal append was attempted.
    pub journal_op_id: Option<Box<str>>,
}

/// The missing tool or condition named by a refusal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MissingRequirement {
    /// Registry id, e.g. "ffmpeg", "captions_runtime", "open_project".
    pub id: String,
    /// Plain name, e.g. "Video processing (FFmpeg)".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Where to get it: the Settings entry, the button, the verb and what a
    /// person must do (`get` of the registry entry).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub get: Option<serde_json::Value>,
}

/// Keep received values concise and free of control characters in refusal text.
pub fn refusal_value(value: &str, limit: usize) -> String {
    let mut chars = value.chars().filter(|c| !c.is_control());
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() && limit > 0 {
        result.pop();
        result.push('…');
    }
    result
}

impl CutError {
    /// Build an error with code + message + cause (the required trio).
    pub fn new(code: &str, message: impl Into<String>, cause: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            clip_id: None,
            at_ms: None,
            cause: cause.into(),
            suggested_action: None,
            requirement: None,
            io_diagnostic: None,
            marker: None,
        }
    }

    /// Mark what this error is (builder-style).
    pub fn with_marker(mut self, marker: ErrorMarker) -> Self {
        self.marker = Some(marker);
        self
    }

    /// Mark that this error's text embeds words from outside Cut
    /// ([`ErrorMarker::OutsideText`]).
    pub fn with_outside_text(self) -> Self {
        self.with_marker(ErrorMarker::OutsideText)
    }

    /// Mark that only this error's `cause` embeds words from outside Cut
    /// ([`ErrorMarker::OutsideCause`]).
    pub fn with_outside_cause(self) -> Self {
        self.with_marker(ErrorMarker::OutsideCause)
    }

    /// Mark that this error's text names `path` ([`ErrorMarker::PathInText`]).
    pub fn with_path_in_text(self, path: &std::path::Path) -> Self {
        self.with_marker(ErrorMarker::PathInText(
            path.display().to_string().into_boxed_str(),
        ))
    }

    /// Mark that this error's message names `path` and its cause is outside
    /// words ([`ErrorMarker::PathInTextOutsideCause`]).
    pub fn with_path_in_text_outside_cause(self, path: &std::path::Path) -> Self {
        self.with_marker(ErrorMarker::PathInTextOutsideCause(
            path.display().to_string().into_boxed_str(),
        ))
    }

    /// Name the missing tool or condition (a schema/requirements.json id).
    pub fn with_requirement(mut self, id: &str) -> Self {
        self.requirement = Some(Box::new(MissingRequirement {
            id: id.to_string(),
            name: None,
            get: None,
        }));
        self
    }

    /// Attach a suggested next step (builder-style).
    pub fn with_suggested_action(mut self, action: impl Into<String>) -> Self {
        self.suggested_action = Some(action.into());
        self
    }

    /// Attach clip context (builder-style).
    pub fn with_clip(mut self, clip_id: impl Into<String>) -> Self {
        self.clip_id = Some(clip_id.into());
        self
    }

    /// Attach timeline-position context (builder-style).
    pub fn with_at_ms(mut self, at_ms: u64) -> Self {
        self.at_ms = Some(at_ms);
        self
    }

    /// True when this error's internal marker indicates outside text or a file
    /// path that fixed-text boundaries must replace by provenance.
    pub fn carries_outside_text(&self) -> bool {
        matches!(
            self.marker,
            Some(
                ErrorMarker::OutsideText
                    | ErrorMarker::OutsideCause
                    | ErrorMarker::PathInText(_)
                    | ErrorMarker::PathInTextOutsideCause(_)
                    | ErrorMarker::FilePathInCause(_)
            )
        )
    }

    /// Shorthand for a capability declared by a compatibility surface but absent
    /// from this build.
    pub fn unimplemented(what: &str) -> Self {
        Self::new(
            codes::UNIMPLEMENTED,
            format!("{what} is not available in this build"),
            "the requested capability is unavailable in this build",
        )
    }
}

impl CutError {
    pub(crate) fn with_journal_op_id(mut self, op_id: impl FnOnce() -> String) -> Self {
        if let Some(io) = &mut self.io_diagnostic {
            io.journal_op_id = Some(op_id().into_boxed_str());
        }
        self
    }

    /// Keep the operation and file in direct replies. Failed jobs remove the
    /// quoted path but keep the reason, even on surfaces showing only the message.
    pub fn file_operation(operation: &str, path: &std::path::Path, error: std::io::Error) -> Self {
        let mut result = Self::from(error);
        result.message = format!(
            "Could not {operation} '{}'. {}",
            path.display(),
            result.message
        );
        result.with_path_in_text(path)
    }
}

/// Fixed Cut phrase for a file-system failure kind. Warnings that travel in a
/// successful reply use it instead of the operating system's own text.
pub fn io_kind_phrase(kind: std::io::ErrorKind) -> &'static str {
    use std::io::ErrorKind;
    match kind {
        ErrorKind::NotFound => "the file or folder was not found",
        ErrorKind::PermissionDenied => "access was denied",
        ErrorKind::StorageFull => "the disk is full",
        _ => "an unexpected file error occurred",
    }
}

impl CutError {
    /// Warning detail for an in-band warning about this failure: a fixed Cut
    /// sentence (`cause`) and the error code (`error_code`). It
    /// never carries the error's own message or cause (operating-system,
    /// parser or journal text, or a path); only the failure kind or code,
    /// which Cut chose, selects the sentence.
    pub fn warning_detail(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut detail = serde_json::Map::new();
        detail.insert("cause".into(), self.warning_cause().into());
        detail.insert("error_code".into(), self.code.clone().into());
        detail
    }

    fn warning_cause(&self) -> String {
        match &self.io_diagnostic {
            Some(io) => format!(
                "Cut could not finish a project file write: {}.",
                io_kind_phrase(io.kind)
            ),
            None if self.code == codes::CONFLICT => {
                "Cut found the saved request record did not match the project history.".into()
            }
            None => "Cut could not finish a project file write.".into(),
        }
    }
}

impl From<std::io::Error> for CutError {
    fn from(e: std::io::Error) -> Self {
        use std::io::ErrorKind;
        let diagnostic = IoDiagnostic {
            kind: e.kind(),
            native_code: e.raw_os_error(),
            journal_op_id: None,
        };
        // A notice shows only the message and next step. Keep the specific
        // reason there, and reserve the native code for in-process diagnostics.
        let (message, cause, action) = match diagnostic.kind {
            ErrorKind::NotFound => (
                "The file or folder was not found",
                "It may have moved or its drive may be disconnected.",
                "Check the file or folder location, then try again.",
            ),
            ErrorKind::PermissionDenied => (
                "Cut was denied access to the file or folder",
                "Cut does not have permission to use this location.",
                "Check the file and folder permissions, then try again.",
            ),
            ErrorKind::StorageFull => (
                "The disk is full",
                "There is no space left to save the data.",
                "Free disk space, then try again.",
            ),
            ErrorKind::InvalidData | ErrorKind::UnexpectedEof => (
                "The file may be incomplete or damaged",
                "Cut could not read the expected data.",
                "Check that the file is complete or try another copy.",
            ),
            ErrorKind::ReadOnlyFilesystem => (
                "The drive is read-only",
                "Cut cannot save changes on this drive.",
                "Choose a location where you can save files, then try again.",
            ),
            ErrorKind::AlreadyExists => (
                "A file or folder with that name already exists",
                "Cut could not create another item with the same name.",
                "Choose a different name or location, then try again.",
            ),
            _ => (
                "Cut could not finish the file operation",
                "The computer reported an unexpected file error.",
                "Try again. If the problem continues, report it to support.",
            ),
        };
        let mut error = CutError::new(codes::IO, message, cause).with_suggested_action(action);
        error.io_diagnostic = Some(diagnostic);
        error
    }
}

impl From<serde_json::Error> for CutError {
    fn from(e: serde_json::Error) -> Self {
        use serde_json::error::Category;
        let reason = match e.classify() {
            Category::Io => {
                // A reader or writer failed. Keep the JSON contract's code,
                // but don't suggest restoring a file for a disk or access issue.
                let mut error = Self::from(std::io::Error::from(e));
                error.code = codes::INVALID_ARGS.into();
                return error;
            }
            Category::Eof => "The data is incomplete.",
            Category::Syntax => "The data is damaged or in the wrong format.",
            Category::Data => "A value is missing or in a format Cut cannot use.",
        };
        // Keep the location for troubleshooting without echoing parser text
        // (which can include the supplied value or field name).
        let cause = match (e.line(), e.column()) {
            (0, _) => reason.into(),
            (line, 0) => format!("{reason} Check line {line}."),
            (line, column) => format!("{reason} Check line {line}, column {column}."),
        };
        CutError::new(
            codes::INVALID_ARGS,
            "The project data or request could not be read",
            cause,
        )
        .with_suggested_action("Check the request data, or restore an earlier project copy if the project file is damaged.")
    }
}

/// One non-fatal guardrail finding, carried IN-BAND on the envelope and never
/// logs-only. Example: preflight fps/resolution mismatch that was
/// auto-conformed (warn-and-proceed); integrity violations hard-error instead.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerbWarning {
    pub code: String,
    pub message: String,
    /// Finding-specific context keys (measured values, what was conformed…).
    #[serde(flatten)]
    pub detail: serde_json::Map<String, serde_json::Value>,
}

/// The universal verb envelope (public verb contract): every REST/MCP/CLI verb
/// returns exactly this shape. `op_ids` lists ops appended by the verb
/// (mutations); read-only verbs return `result` only; `warnings` carries
/// non-fatal guardrail findings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerbResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warnings: Option<Vec<VerbWarning>>,
    /// Latest durable project operation after a successful mutation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<CutError>,
}

impl VerbResult {
    /// Success with a result payload (read-only verbs).
    pub fn ok(result: serde_json::Value) -> Self {
        Self {
            ok: true,
            result: Some(result),
            op_ids: None,
            warnings: None,
            project_revision: None,
            error: None,
        }
    }

    /// Success with payload + the op ids the verb appended (mutating verbs).
    pub fn ok_with_ops(result: serde_json::Value, op_ids: Vec<String>) -> Self {
        Self {
            ok: true,
            result: Some(result),
            op_ids: Some(op_ids),
            warnings: None,
            project_revision: None,
            error: None,
        }
    }

    /// Attach warnings to an existing envelope (builder-style).
    pub fn with_warnings(mut self, warnings: Vec<VerbWarning>) -> Self {
        if !warnings.is_empty() {
            self.warnings.get_or_insert_with(Vec::new).extend(warnings);
        }
        self
    }

    /// Failure envelope.
    pub fn err(error: CutError) -> Self {
        Self {
            ok: false,
            result: None,
            op_ids: None,
            warnings: None,
            project_revision: None,
            error: Some(error),
        }
    }
}

impl From<Result<VerbResult, CutError>> for VerbResult {
    /// Flatten `Result<VerbResult, CutError>` — lets handlers use `?` freely.
    fn from(r: Result<VerbResult, CutError>) -> Self {
        match r {
            Ok(v) => v,
            Err(e) => VerbResult::err(e),
        }
    }
}

#[cfg(test)]
mod conversion_tests;

#[cfg(test)]
mod marker_tests {
    use super::*;

    #[test]
    fn the_marker_is_provenance_and_is_not_part_of_equality() {
        let plain = CutError::new("ffmpeg", "m", "c");
        let marked = plain.clone().with_outside_text();
        assert_eq!(marked.marker, Some(ErrorMarker::OutsideText));
        assert_eq!(plain, marked);
        assert_ne!(plain, CutError::new("ffmpeg", "m", "other cause"));
    }

    #[test]
    fn the_marker_never_reaches_the_wire() {
        let marked = CutError::new("io", "m", "c")
            .with_outside_text()
            .with_path_in_text(std::path::Path::new("/secret/dir"));
        let json = serde_json::to_string(&marked).unwrap();
        assert!(
            !json.contains("secret") && !json.contains("marker"),
            "{json}"
        );
        let back: CutError = serde_json::from_str(&json).unwrap();
        assert_eq!(back.marker, None);
    }
}
