//! One microphone stream across explicitly chosen sources at paused cuts.

use cut_core::{error_codes, CutError};
use record_capture::{
    LateMicrophoneCapture, MicrophoneCaptureOutcome, MicrophoneSource, PauseGate, PauseHandle,
    RecordingStream, RollingAudioLevel, StreamAcknowledgement, StreamBoundary,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const MANIFEST: &str = "mic-sources.json";
const SCHEMA: &str = "shellx-cut/mic-sources/1";
const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const MAX_SOURCE_RUNS: u64 = 256;
const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const MAX_SOURCE_BYTES: u64 = u32::MAX as u64 + 8;
const MAX_WAV_HEADER_BYTES: u64 = 4_096 + record_recovery::WAV_GAP_INDEX_BYTES as u64;
const OUTPUT_FRAME_BYTES: u64 = CHANNELS as u64 * 2;
const MAX_OUTPUT_FRAMES: u64 = (u32::MAX as u64 - 4_096) / OUTPUT_FRAME_BYTES;
// One full joined WAV's worth of PCM, plus a native header per source run.
const MAX_RECOVERY_INPUT_BYTES: u64 =
    MAX_OUTPUT_FRAMES * OUTPUT_FRAME_BYTES + MAX_SOURCE_RUNS * MAX_WAV_HEADER_BYTES;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SealedRun {
    pub leaf: String,
    pub source_generation: u64,
    pub start_ms: u64,
    pub end_ms: u64,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CurrentRunIntent {
    leaf: String,
    source_generation: u64,
    start_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunManifest {
    schema: String,
    sealed: Vec<SealedRun>,
    current: Option<CurrentRunIntent>,
}

struct CurrentRun {
    owner: Arc<LateMicrophoneCapture>,
    intent: CurrentRunIntent,
}

#[derive(Default)]
struct State {
    sealed: Vec<SealedRun>,
    current: Option<CurrentRun>,
    pending_off: Option<StreamBoundary>,
    last_off_boundary_generation: u64,
    disabled_at_cut: bool,
    next_generation: u64,
    last_failure: Option<String>,
    /// A new device is opening outside this lock (CUT-203-FZ-06), so a stalled
    /// open cannot hold up Stop's save. Only one opens at a time.
    opening: bool,
    /// Stop's save has joined the sealed runs; a late open adds nothing.
    finished: bool,
}

/// Longest time Stop's save waits for a microphone that is still opening.
/// A paused open records nothing, so the save can go on without it.
const OPENING_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// A single microphone pause handle even as the native CPAL device changes.
/// Every physical run is an immutable private leaf; only the joined mic.wav
/// becomes the take's published microphone stream.
pub(super) struct SwitchableMicrophoneCapture {
    dir: PathBuf,
    origin: Instant,
    gate: PauseGate,
    terminal: AtomicBool,
    terminal_at_ms: AtomicU64,
    state: Mutex<State>,
}

impl SwitchableMicrophoneCapture {
    pub(super) fn input_open(&self) -> bool {
        !self.terminal.load(Ordering::Acquire)
            && self
                .state
                .lock()
                .ok()
                .and_then(|state| state.current.as_ref().map(|run| run.owner.is_open()))
                .unwrap_or(false)
    }

    /// An owner whose replacement device is still opening, with no native
    /// device behind it: the state a stalled open leaves for Stop's save.
    #[cfg(test)]
    #[allow(dead_code)] // called by the private test suite only
    pub(super) fn opening_for_test(dir: PathBuf, gate: PauseGate) -> Arc<Self> {
        Arc::new(Self {
            dir,
            origin: Instant::now(),
            gate,
            terminal: AtomicBool::new(false),
            terminal_at_ms: AtomicU64::new(u64::MAX),
            state: Mutex::new(State {
                opening: true,
                ..State::default()
            }),
        })
    }

    #[cfg(test)]
    pub(super) fn new_for_test(dir: PathBuf, origin: Instant, gate: PauseGate) -> Arc<Self> {
        Arc::new(Self {
            dir,
            origin,
            gate,
            terminal: AtomicBool::new(false),
            terminal_at_ms: AtomicU64::new(u64::MAX),
            state: Mutex::new(State::default()),
        })
    }

    #[cfg(test)]
    pub(super) fn is_terminal_for_test(&self) -> bool {
        self.terminal.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(super) fn terminal_at_ms_for_test(&self) -> u64 {
        self.terminal_at_ms.load(Ordering::Acquire)
    }

    pub(super) fn start(
        dir: PathBuf,
        origin: Instant,
        source: &MicrophoneSource,
        gate: PauseGate,
        meter: Arc<RollingAudioLevel>,
    ) -> Result<Arc<Self>, CutError> {
        let owner = Arc::new(Self {
            dir,
            origin,
            gate,
            terminal: AtomicBool::new(false),
            terminal_at_ms: AtomicU64::new(u64::MAX),
            state: Mutex::new(State::default()),
        });
        owner.replace(source, meter)?;
        Ok(owner)
    }

    /// Seal the old input before trying a new one. An absent replacement leaves
    /// the exact saved prefix and a paused take; it never reopens the old mic.
    pub(super) fn replace(
        &self,
        source: &MicrophoneSource,
        meter: Arc<RollingAudioLevel>,
    ) -> Result<(), CutError> {
        if self.terminal.load(Ordering::Acquire) {
            return Err(error("This microphone recording has ended."));
        }
        // Initial Start is allowed before the gate opens. Every later choice
        // must be made while the shared cut is closed.
        let mut state = self
            .state
            .lock()
            .map_err(|_| error("Microphone controls are unavailable."))?;
        if state.next_generation > 0 && !self.gate.is_paused() {
            return Err(error("Pause before changing the microphone."));
        }
        if state.next_generation >= MAX_SOURCE_RUNS {
            return Err(error(
                "This take has reached its microphone source-change limit.",
            ));
        }
        if state.opening {
            return Err(error("Wait for the microphone to finish opening."));
        }
        let now_ms = self.bounded_end_ms();
        if let Some(current) = state.current.take() {
            current.owner.stop();
            let (path, outcome) = current.owner.finish();
            if let Some(path) = path {
                if path != self.dir.join(&current.intent.leaf).to_string_lossy() {
                    return Err(error(
                        "The previous microphone published an unexpected file.",
                    ));
                }
                let (bytes, sha256) = hash_private_leaf(&self.dir, &current.intent.leaf)?;
                state.sealed.push(SealedRun {
                    leaf: current.intent.leaf,
                    source_generation: current.intent.source_generation,
                    start_ms: current.intent.start_ms,
                    end_ms: now_ms,
                    bytes,
                    sha256,
                });
            } else if outcome == MicrophoneCaptureOutcome::MicrophoneLostSavedPrefix {
                return Err(error("The previous microphone prefix was not saved."));
            }
            write_manifest(&self.dir, &state)?;
        }
        if self.terminal.load(Ordering::Acquire) {
            return Err(error("The recording stopped during the microphone change."));
        }
        let generation = state.next_generation;
        let leaf = format!(".mic-source-{generation:04}.wav");
        // The device opens without this lock: Stop's save may seal and join
        // the earlier runs meanwhile, and only then is this open settled.
        state.opening = true;
        drop(state);
        let opened = LateMicrophoneCapture::start(
            self.dir.join(&leaf).to_string_lossy().into_owned(),
            source,
            Arc::new(AtomicBool::new(false)),
            self.origin,
            Some(meter),
            self.gate.clone(),
        );
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.opening = false;
        if state.finished {
            // Stop's save already joined the take's microphone without this
            // device. It was opened at a paused cut, so it recorded nothing.
            drop(state);
            if let Ok(worker) = opened {
                worker.stop();
                let _ = worker.finish();
            }
            return Err(error("The recording stopped during the microphone change."));
        }
        let worker = match opened {
            Ok(worker) => worker,
            Err(cause) => {
                state.last_failure = Some("The selected microphone could not be opened.".into());
                write_manifest(&self.dir, &state)?;
                return Err(super::record_err(cause));
            }
        };
        // Stop may win while native CPAL is opening. Keep any frames it has
        // already recorded, but never let that late owner outlive the take.
        if self.terminal.load(Ordering::Acquire) {
            worker.stop();
            let (path, _) = worker.finish();
            if let Some(path) = path {
                if path != self.dir.join(&leaf).to_string_lossy() {
                    return Err(error("The stopped microphone published an unexpected WAV."));
                }
                let (bytes, sha256) = hash_private_leaf(&self.dir, &leaf)?;
                state.sealed.push(SealedRun {
                    leaf,
                    source_generation: generation,
                    start_ms: now_ms,
                    end_ms: self.bounded_end_ms(),
                    bytes,
                    sha256,
                });
                write_manifest(&self.dir, &state)?;
            }
            return Err(error("The recording stopped during the microphone change."));
        }
        state.current = Some(CurrentRun {
            owner: worker,
            intent: CurrentRunIntent {
                leaf,
                source_generation: generation,
                start_ms: now_ms,
            },
        });
        state.next_generation = generation.saturating_add(1);
        state.last_failure = None;
        state.disabled_at_cut = false;
        if let Err(cause) = write_manifest(&self.dir, &state) {
            // A run that has no durable intent cannot be used for recovery.
            // Stop its native owner before returning the write failure.
            if let Some(current) = state.current.take() {
                current.owner.stop();
                let _ = current.owner.finish();
            }
            state.last_failure = Some("The microphone change could not be saved.".into());
            return Err(cause);
        }
        Ok(())
    }

    /// An explicit microphone-off cut releases the native device immediately.
    /// The owner and sealed prefix remain so a later chosen device can join
    /// the same public microphone stream.
    pub(super) fn seal_at_cut(&self) -> Result<(), CutError> {
        if self.terminal.load(Ordering::Acquire) || !self.gate.is_paused() {
            return Err(error("Pause before ending the microphone at this cut."));
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| error("Microphone controls are unavailable."))?;
        if self.terminal.load(Ordering::Acquire) || !self.gate.is_paused() {
            return Err(error("The recording stopped during the microphone change."));
        }
        let Some(current) = state.current.take() else {
            state.disabled_at_cut = true;
            state.last_failure = None;
            return Ok(());
        };
        current.owner.stop();
        let (path, outcome) = current.owner.finish();
        if let Some(path) = path {
            if path != self.dir.join(&current.intent.leaf).to_string_lossy() {
                return Err(error(
                    "The microphone published an unexpected WAV at this cut.",
                ));
            }
            let (bytes, sha256) = hash_private_leaf(&self.dir, &current.intent.leaf)?;
            state.sealed.push(SealedRun {
                leaf: current.intent.leaf,
                source_generation: current.intent.source_generation,
                start_ms: current.intent.start_ms,
                end_ms: self.bounded_end_ms(),
                bytes,
                sha256,
            });
        } else if outcome == MicrophoneCaptureOutcome::MicrophoneLostSavedPrefix {
            return Err(error("The microphone prefix was not saved at this cut."));
        }
        state.disabled_at_cut = true;
        state.last_failure = None;
        write_manifest(&self.dir, &state)
    }

    pub(super) fn stop(&self) {
        self.stop_at(Instant::now());
    }

    pub(super) fn stop_device_without_terminal_timestamp(&self) {
        self.terminal.store(true, Ordering::Release);
        if let Ok(state) = self.state.try_lock() {
            if let Some(current) = state.current.as_ref() {
                current.owner.stop();
            }
        }
    }

    pub(super) fn stop_at(&self, at: Instant) {
        let at_ms = at
            .checked_duration_since(self.origin)
            .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
            .unwrap_or(0);
        let _ = self.terminal_at_ms.compare_exchange(
            u64::MAX,
            at_ms,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        self.stop_device_without_terminal_timestamp();
    }

    fn bounded_end_ms(&self) -> u64 {
        elapsed_ms(self.origin).min(self.terminal_at_ms.load(Ordering::Acquire))
    }

    pub(super) fn finish(&self) -> Result<(Option<String>, MicrophoneCaptureOutcome), CutError> {
        self.stop();
        let deadline = Instant::now() + OPENING_WAIT;
        let mut state = loop {
            let state = self
                .state
                .lock()
                .map_err(|_| error("Microphone controls are unavailable."))?;
            if !state.opening || Instant::now() >= deadline {
                break state;
            }
            drop(state);
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        state.finished = true;
        if let Some(current) = state.current.take() {
            // Stop's nonblocking signal may have missed this worker while a
            // source replacement held the state lock.
            current.owner.stop();
            let (path, outcome) = current.owner.finish();
            if let Some(path) = path {
                if path != self.dir.join(&current.intent.leaf).to_string_lossy() {
                    return Err(error("The final microphone run has an unexpected WAV."));
                }
                let (bytes, sha256) = hash_private_leaf(&self.dir, &current.intent.leaf)?;
                state.sealed.push(SealedRun {
                    leaf: current.intent.leaf,
                    source_generation: current.intent.source_generation,
                    start_ms: current.intent.start_ms,
                    end_ms: self.bounded_end_ms(),
                    bytes,
                    sha256,
                });
            } else if outcome == MicrophoneCaptureOutcome::MicrophoneLostSavedPrefix {
                return Err(error("The final microphone prefix was not saved."));
            }
            write_manifest(&self.dir, &state)?;
        }
        if state.sealed.is_empty() {
            return Ok((None, MicrophoneCaptureOutcome::MicrophoneLostNoTrack));
        }
        let terminal_ms = self.terminal_at_ms.load(Ordering::Acquire);
        let reaches_stop = state
            .sealed
            .last()
            .is_some_and(|run| run.end_ms == terminal_ms);
        let binding =
            super::paused_audio::camera_tail_mic_producer_binding(&self.dir, reaches_stop)
                .inspect_err(
                    |error| tracing::warn!(%error, "Could not bind camera-tail microphone"),
                )
                .ok()
                .flatten();
        join_runs(&self.dir, &state.sealed, "mic.wav", binding.as_deref())?;
        Ok((
            Some(self.dir.join("mic.wav").to_string_lossy().into_owned()),
            MicrophoneCaptureOutcome::Saved,
        ))
    }
}

impl PauseHandle for SwitchableMicrophoneCapture {
    fn stream(&self) -> RecordingStream {
        RecordingStream::MicrophoneAudio
    }

    fn resume_refusal_reason(&self, generation: u64) -> Option<String> {
        let state = self.state.lock().ok()?;
        state
            .last_failure
            .clone()
            .or_else(|| {
                state.current.as_ref().and_then(|current| {
                    current
                        .owner
                        .resume_refusal_reason(generation)
                        .map(|_| "The microphone could not resume.".into())
                })
            })
            .or_else(|| {
                (state.disabled_at_cut
                    && !self.gate.audio_is_muted(RecordingStream::MicrophoneAudio))
                .then(|| "The selected microphone has not reopened at this cut.".into())
            })
    }

    fn request_boundary(&self, boundary: &StreamBoundary, at: Instant) -> Result<(), String> {
        if self.terminal.load(Ordering::Acquire) {
            return Err("The microphone recording has ended.".into());
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Microphone controls are unavailable.")?;
        if state.current.is_none() && state.disabled_at_cut {
            if state.pending_off.is_some()
                || boundary.generation <= state.last_off_boundary_generation
                || !boundary
                    .streams()
                    .contains(&RecordingStream::MicrophoneAudio)
            {
                return Err("The microphone cut is still finishing.".into());
            }
            state.last_off_boundary_generation = boundary.generation;
            state.pending_off = Some(boundary.clone());
            return Ok(());
        }
        state
            .current
            .as_ref()
            .ok_or_else(|| {
                state
                    .last_failure
                    .clone()
                    .unwrap_or_else(|| "No microphone is open for this Resume.".into())
            })?
            .owner
            .request_boundary(boundary, at)
    }

    fn poll_acknowledgement(&self) -> Option<StreamAcknowledgement> {
        if self.terminal.load(Ordering::Acquire) {
            return None;
        }
        let mut state = self.state.lock().ok()?;
        if let Some(boundary) = state.pending_off.as_ref() {
            let response = match boundary.kind {
                record_capture::StreamBoundaryKind::Pause
                    if self
                        .gate
                        .audio_is_quiescent(RecordingStream::MicrophoneAudio) =>
                {
                    StreamAcknowledgement::PauseSealed {
                        stream: RecordingStream::MicrophoneAudio,
                        generation: boundary.generation,
                    }
                }
                record_capture::StreamBoundaryKind::Resume
                    if self.gate.is_paused()
                        && self.gate.audio_is_muted(RecordingStream::MicrophoneAudio) =>
                {
                    StreamAcknowledgement::ResumeReady {
                        stream: RecordingStream::MicrophoneAudio,
                        generation: boundary.generation,
                    }
                }
                record_capture::StreamBoundaryKind::Resume
                    if !self.gate.audio_is_muted(RecordingStream::MicrophoneAudio) =>
                {
                    StreamAcknowledgement::ResumeRefused {
                        stream: RecordingStream::MicrophoneAudio,
                        generation: boundary.generation,
                    }
                }
                _ => return None,
            };
            state.pending_off = None;
            return Some(response);
        }
        state.current.as_ref()?.owner.poll_acknowledgement()
    }
}

fn elapsed_ms(origin: Instant) -> u64 {
    u64::try_from(origin.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn error(message: impl Into<String>) -> CutError {
    let message = message.into();
    CutError::new(error_codes::SIDECAR, message.clone(), message)
        .with_suggested_action("Choose another microphone or Stop and save the recorded prefix.")
}

fn write_manifest(dir: &Path, state: &State) -> Result<(), CutError> {
    let manifest = RunManifest {
        schema: SCHEMA.to_owned(),
        sealed: state.sealed.clone(),
        current: state.current.as_ref().map(|run| CurrentRunIntent {
            leaf: run.intent.leaf.clone(),
            source_generation: run.intent.source_generation,
            start_ms: run.intent.start_ms,
        }),
    };
    let bytes = serde_json::to_vec(&manifest).map_err(|cause| error(cause.to_string()))?;
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(error(
            "The microphone run manifest exceeds its bounded size.",
        ));
    }
    record_recovery::replace_synced(&dir.join(MANIFEST), &bytes)
        .map_err(|cause| error(cause.to_string()))
}

fn hash_private_leaf(dir: &Path, leaf: &str) -> Result<(u64, String), CutError> {
    let (mut file, bytes) = open_run_input(dir, leaf, None, MAX_SOURCE_BYTES)?;
    Ok((bytes, hash_run_bytes(&mut file, bytes)?))
}

fn open_run_input(
    dir: &Path,
    leaf: &str,
    expected: Option<u64>,
    remaining: u64,
) -> Result<(File, u64), CutError> {
    let file = open_private_leaf(dir, leaf).map_err(|cause| error(cause.to_string()))?;
    let bytes = file
        .metadata()
        .map_err(|cause| error(cause.to_string()))?
        .len();
    if expected.is_some_and(|expected| bytes != expected) {
        return Err(error(
            "A sealed microphone run differs from its verified length.",
        ));
    }
    if bytes > MAX_SOURCE_BYTES.min(remaining) {
        return Err(error("The microphone input exceeds its bounded size."));
    }
    Ok((file, bytes))
}

fn hash_run_bytes(file: &mut File, bytes: u64) -> Result<String, CutError> {
    file.seek(SeekFrom::Start(0))
        .map_err(|cause| error(cause.to_string()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    let mut remaining = bytes;
    while remaining != 0 {
        let n = remaining.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..n])
            .map_err(|cause| error(cause.to_string()))?;
        hasher.update(&buffer[..n]);
        remaining -= n as u64;
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(unix)]
fn open_private_leaf(dir: &Path, leaf: &str) -> io::Result<File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    if !is_generated_leaf(leaf) {
        return Err(io::Error::other(
            "microphone run leaf is not a generated name",
        ));
    }
    // Pin the exact capture directory before opening its child. A path swap
    // after this point cannot redirect the read to another project's file.
    let parent = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(dir)?;
    if !parent.metadata()?.is_dir() {
        return Err(io::Error::other(
            "microphone capture directory is not ordinary",
        ));
    }
    let name = CString::new(leaf).map_err(|_| io::Error::other("invalid microphone run leaf"))?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(io::Error::other(
            "microphone run is linked or not an ordinary file",
        ));
    }
    Ok(file)
}

#[cfg(not(unix))]
fn open_private_leaf(dir: &Path, leaf: &str) -> io::Result<File> {
    if !is_generated_leaf(leaf) {
        return Err(io::Error::other(
            "microphone run leaf is not a generated name",
        ));
    }
    let parent = std::fs::symlink_metadata(dir)?;
    if !parent.file_type().is_dir() || parent.file_type().is_symlink() {
        return Err(io::Error::other("microphone capture directory is linked"));
    }
    let path = dir.join(leaf);
    let before = std::fs::symlink_metadata(&path)?;
    if !before.file_type().is_file() || before.file_type().is_symlink() {
        return Err(io::Error::other("microphone run is not an ordinary file"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(&path)?;
    let after = file.metadata()?;
    if !after.is_file() || after.len() != before.len() {
        return Err(io::Error::other("microphone run changed while opening"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
        };
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if info.nNumberOfLinks != 1
            || info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0
            || cut_core::reparse::handle_reparse_tag(&file).map_or(true, |tag| {
                tag.is_some_and(cut_core::reparse::is_name_surrogate_tag)
            })
        {
            return Err(io::Error::other(
                "microphone run is linked or reparse redirected",
            ));
        }
    }
    Ok(file)
}

fn is_generated_leaf(leaf: &str) -> bool {
    leaf.starts_with(".mic-source-")
        && leaf.ends_with(".wav")
        && !leaf[12..leaf.len() - 4].is_empty()
        && leaf[12..leaf.len() - 4]
            .bytes()
            .all(|byte| byte.is_ascii_digit())
}

fn is_generation_leaf(leaf: &str, generation: u64) -> bool {
    is_generated_leaf(leaf) && leaf == format!(".mic-source-{generation:04}.wav")
}

/// Verify each immutable private leaf, normalize its actual native rate, and
/// write only one public WAV. Physical gaps are zeros; paused spans are later
/// removed by the take's existing pause projection.
fn join_runs(
    dir: &Path,
    runs: &[SealedRun],
    output_name: &str,
    producer_binding: Option<&str>,
) -> Result<(), CutError> {
    if runs.is_empty() {
        return Err(error("No microphone runs were sealed."));
    }
    let (stage, file) = record_recovery::create_staging_file(dir, "mic-final")
        .map_err(|cause| error(cause.to_string()))?;
    let result = (|| {
        let spec = hound::WavSpec {
            channels: CHANNELS,
            sample_rate: RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::new(std::io::BufWriter::new(file), spec)
            .map_err(|cause| error(cause.to_string()))?;
        let mut frame_cursor = 0_u64;
        for run in runs {
            let start_frame = run
                .start_ms
                .checked_mul(u64::from(RATE))
                .ok_or_else(|| error("Microphone time overflowed."))?
                / 1_000;
            let end_frame = run
                .end_ms
                .checked_mul(u64::from(RATE))
                .ok_or_else(|| error("Microphone time overflowed."))?
                / 1_000;
            if start_frame < frame_cursor
                || end_frame < start_frame
                || end_frame > MAX_OUTPUT_FRAMES
            {
                return Err(error(
                    "Microphone run times are not ordered within WAV limits.",
                ));
            }
            while frame_cursor < start_frame {
                writer
                    .write_sample(0_i16)
                    .map_err(|cause| error(cause.to_string()))?;
                writer
                    .write_sample(0_i16)
                    .map_err(|cause| error(cause.to_string()))?;
                frame_cursor += 1;
            }
            write_run_frames(dir, run, start_frame, end_frame, &mut writer)?;
            frame_cursor = end_frame;
        }
        writer
            .finalize()
            .map_err(|cause| error(cause.to_string()))?;
        let final_path = dir.join(output_name);
        // Compute origin from our sealed stage, before a destination exists.
        let staged_origin = producer_binding
            .map(|_| hash_private_leaf_for_path(&stage, None))
            .transpose()?;
        match record_recovery::publish_new_synced(&stage, &final_path) {
            Ok(()) => Ok(()),
            Err(cause) if cause.kind() == io::ErrorKind::AlreadyExists => {
                let expected = match &staged_origin {
                    Some(proof) => proof.clone(),
                    None => hash_private_leaf_for_path(&stage, None)?,
                };
                let existing = hash_private_leaf_for_path(&final_path, Some(expected.0))?;
                if expected == existing {
                    Ok(())
                } else {
                    Err(error(
                        "The existing microphone WAV differs from the sealed runs.",
                    ))
                }
            }
            Err(cause) => Err(error(cause.to_string())),
        }?;
        if let Some((binding, (_, hash))) = producer_binding.zip(staged_origin) {
            if !cut_media::cache_trust::remember_bound_hash(&final_path, binding, &hash) {
                tracing::warn!("Could not retain camera-tail microphone origin");
            }
        }
        Ok(())
    })();
    let _ = std::fs::remove_file(&stage);
    result
}

fn open_bounded_wav(path: &Path) -> Result<(File, u64), CutError> {
    let file = cut_core::store::open_plain_file(path)
        .map_err(|_| error("Microphone WAV is not an ordinary single-link file."))?;
    let bytes = file
        .metadata()
        .map_err(|cause| error(cause.to_string()))?
        .len();
    if bytes > MAX_SOURCE_BYTES {
        return Err(error("The microphone WAV exceeds its bounded size."));
    }
    Ok((file, bytes))
}

pub(super) fn verified_wav_duration_ms(path: &Path) -> Result<u64, CutError> {
    let (mut file, bytes) = open_bounded_wav(path)?;
    let wav = read_run_wav(&mut file, bytes)?;
    if wav.spec.channels != CHANNELS || wav.spec.sample_rate != RATE {
        return Err(error(
            "The camera-tail microphone WAV is not 48 kHz stereo.",
        ));
    }
    Ok(wav.duration_ms())
}

fn hash_private_leaf_for_path(
    path: &Path,
    expected_length: Option<u64>,
) -> Result<(u64, String), CutError> {
    let (mut file, bytes) = open_bounded_wav(path)?;
    if expected_length.is_some_and(|expected| bytes != expected) {
        return Err(error(
            "The existing microphone WAV differs from the sealed runs.",
        ));
    }
    Ok((bytes, hash_run_bytes(&mut file, bytes)?))
}

fn write_run_frames(
    dir: &Path,
    run: &SealedRun,
    start_frame: u64,
    end_frame: u64,
    writer: &mut hound::WavWriter<std::io::BufWriter<File>>,
) -> Result<(), CutError> {
    let (mut file, bytes) = open_run_input(dir, &run.leaf, Some(run.bytes), MAX_SOURCE_BYTES)?;
    if hash_run_bytes(&mut file, bytes)? != run.sha256 {
        return Err(error(
            "The microphone run differs from its sealed hash and length.",
        ));
    }
    let wav = read_run_wav(&mut file, bytes)?;
    let spec = wav.spec;
    let first_source_frame = start_frame
        .checked_mul(u64::from(spec.sample_rate))
        .ok_or_else(|| error("Microphone sample time overflowed."))?
        / u64::from(RATE);
    let available_frames = wav.frames();
    let mut current_source_frame = first_source_frame;
    let skip = first_source_frame.min(available_frames) * wav.frame_bytes();
    file.seek(SeekFrom::Start(wav.data_offset + skip))
        .map_err(|cause| error(cause.to_string()))?;
    let mut samples = BufReader::new(file.take(wav.data_bytes - skip));
    let mut left = if first_source_frame < available_frames {
        read_stereo_frame(&mut samples, spec.channels)?
    } else {
        [0, 0]
    };
    let mut right = if first_source_frame + 1 < available_frames {
        read_stereo_frame(&mut samples, spec.channels)?
    } else {
        [0, 0]
    };
    for frame in start_frame..end_frame {
        let source_scaled = u128::from(frame) * u128::from(spec.sample_rate);
        let source_frame = u64::try_from(source_scaled / u128::from(RATE))
            .map_err(|_| error("Microphone sample time overflowed."))?;
        let fraction = i64::try_from(source_scaled % u128::from(RATE)).unwrap_or(0);
        if source_frame >= available_frames {
            left = [0, 0];
            right = [0, 0];
        } else {
            while current_source_frame < source_frame {
                current_source_frame += 1;
                left = right;
                right = if current_source_frame + 1 < available_frames {
                    read_stereo_frame(&mut samples, spec.channels)?
                } else {
                    [0, 0]
                };
            }
        }
        for channel in 0..2 {
            let sample = (i64::from(left[channel]) * (i64::from(RATE) - fraction)
                + i64::from(right[channel]) * fraction)
                / i64::from(RATE);
            writer
                .write_sample(sample.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16)
                .map_err(|cause| error(cause.to_string()))?;
        }
    }
    Ok(())
}

fn read_stereo_frame(samples: &mut impl Read, channels: u16) -> Result<[i16; 2], CutError> {
    let mut frame = [0; 16];
    samples
        .read_exact(&mut frame[..usize::from(channels) * 2])
        .map_err(|cause| error(cause.to_string()))?;
    let left = i16::from_le_bytes([frame[0], frame[1]]);
    let right = if channels == 1 {
        left
    } else {
        i16::from_le_bytes([frame[2], frame[3]])
    };
    Ok([left, right])
}

struct RunWav {
    spec: hound::WavSpec,
    data_offset: u64,
    data_bytes: u64,
}

impl RunWav {
    fn frame_bytes(&self) -> u64 {
        u64::from(self.spec.channels) * 2
    }

    fn frames(&self) -> u64 {
        self.data_bytes / self.frame_bytes()
    }

    fn duration_ms(&self) -> u64 {
        self.frames() * 1_000 / u64::from(self.spec.sample_rate)
    }
}

fn read_run_wav(file: &mut File, bytes: u64) -> Result<RunWav, CutError> {
    file.seek(SeekFrom::Start(0))
        .map_err(|cause| error(cause.to_string()))?;
    let reader = hound::WavReader::new((&mut *file).take(bytes.min(MAX_WAV_HEADER_BYTES)))
        .map_err(|cause| error(cause.to_string()))?;
    let spec = reader.spec();
    let sample_bytes = u64::from(reader.len()) * 2;
    let file = reader.into_inner().into_inner();
    if spec.channels == 0
        || spec.channels > 8
        || spec.sample_rate == 0
        || spec.sample_format != hound::SampleFormat::Int
        || spec.bits_per_sample != 16
    {
        return Err(error("The microphone run is not a valid native PCM WAV."));
    }
    // Hound stops at the data payload. Re-read the preceding size field
    // because duration alone does not establish that the samples exist.
    let data_offset = file
        .stream_position()
        .map_err(|cause| error(cause.to_string()))?;
    let mut declared = [0; 4];
    file.seek(SeekFrom::Current(-4))
        .and_then(|_| file.read_exact(&mut declared))
        .map_err(|cause| error(cause.to_string()))?;
    let data_bytes = u64::from(u32::from_le_bytes(declared));
    if data_bytes != sample_bytes || data_offset + data_bytes > bytes {
        return Err(error(
            "The microphone WAV data extent does not fit its file.",
        ));
    }
    let wav = RunWav {
        spec,
        data_offset,
        data_bytes,
    };
    Ok(wav)
}

/// Recover only native run leaves authenticated by the take's Start marker or
/// a confirmed SettingsCut. The caller has already recovered the screen and
/// supplied its verified P0 manifest. This never treats a loose WAV as proof.
pub(super) fn recover_verified_runs(
    capture_dir: &Path,
    capture_id: &str,
    manifest: &record_recovery::CaptureManifest,
) -> Result<Option<PathBuf>, CutError> {
    let path = capture_dir.join(MANIFEST);
    let bytes = match cut_core::store::read_bounded_cache(&path, MAX_MANIFEST_BYTES as u64) {
        cut_core::store::BoundedCacheRead::Bytes(bytes) => bytes,
        cut_core::store::BoundedCacheRead::Unavailable if matches!(std::fs::symlink_metadata(&path), Err(cause) if cause.kind() == io::ErrorKind::NotFound) =>
        {
            return Ok(None);
        }
        _ => {
            return Err(error(
                "The microphone run manifest is unavailable or unsafe.",
            ))
        }
    };
    let record: RunManifest = serde_json::from_slice(&bytes)
        .map_err(|_| error("The microphone run manifest is invalid."))?;
    // The local engine can still be running after the failed take's worker
    // has exited. Use the same ownership check as picture recovery for sealed
    // sound. An unfinished run still needs proof that its process has exited.
    let owner = if record.current.is_none() {
        super::recovery::owner::effective_owner(&manifest.start, capture_id)
    } else {
        record_recovery::owner_state(&manifest.start)
    };
    let complete = manifest
        .receipt
        .as_ref()
        .is_some_and(|receipt| receipt.state == record_recovery::RecoveryState::Complete);
    if owner != record_recovery::OwnerState::Dead && (!complete || record.current.is_some()) {
        return Err(error(
            "The microphone's open recording owner is not proven stopped.",
        ));
    }
    if record.schema != SCHEMA || record.sealed.len() > MAX_SOURCE_RUNS as usize {
        return Err(error(
            "The microphone run manifest has an unsupported schema or size.",
        ));
    }
    let start_mic = trusted_start_microphone(capture_dir, manifest);
    let mut previous_generation = None;
    let mut previous_end_ms = 0;
    let mut verified = Vec::new();
    let mut remaining = MAX_RECOVERY_INPUT_BYTES;
    for mut run in record.sealed {
        validate_run_order(&run, previous_generation, previous_end_ms)?;
        previous_generation = Some(run.source_generation);
        previous_end_ms = run.end_ms;
        if !authorized_start(manifest, start_mic, run.source_generation, run.start_ms) {
            continue;
        }
        let (mut file, bytes) = open_run_input(capture_dir, &run.leaf, Some(run.bytes), remaining)?;
        remaining -= bytes;
        let duration_ms = read_run_wav(&mut file, bytes)?.duration_ms();
        if hash_run_bytes(&mut file, bytes)? != run.sha256 {
            return Err(error(
                "A sealed microphone run differs from its verified bytes.",
            ));
        }
        run.end_ms = run.end_ms.min(duration_ms);
        if run.end_ms <= run.start_ms {
            continue;
        }
        verified.push(run);
    }
    if let Some(current) = record.current {
        if !is_generation_leaf(&current.leaf, current.source_generation)
            || current.source_generation >= MAX_SOURCE_RUNS
            || previous_generation.is_some_and(|generation| current.source_generation <= generation)
            || current.start_ms < previous_end_ms
        {
            return Err(error(
                "The current microphone run is not ordered after sealed sound.",
            ));
        }
        if authorized_start(
            manifest,
            start_mic,
            current.source_generation,
            current.start_ms,
        ) {
            let current_path = capture_dir.join(&current.leaf);
            let usable = match std::fs::symlink_metadata(&current_path) {
                Ok(_) => true,
                Err(cause) if cause.kind() == io::ErrorKind::NotFound => {
                    match super::recovery::audio_parts::only_part(capture_dir, "mic-wav") {
                        Some(part) => matches!(
                            super::recovery::audio_parts::repair_wav_copy_with_limit(
                                &part,
                                &current_path,
                                remaining.min(MAX_SOURCE_BYTES),
                            )
                            .map_err(|cause| error(cause.to_string()))?,
                            super::recovery::audio_parts::Repair::Saved(_)
                        ),
                        None => false,
                    }
                }
                Err(cause) => return Err(error(cause.to_string())),
            };
            if usable {
                let (mut file, bytes) =
                    open_run_input(capture_dir, &current.leaf, None, remaining)?;
                let end_ms = read_run_wav(&mut file, bytes)?.duration_ms();
                if end_ms > current.start_ms {
                    let sha256 = hash_run_bytes(&mut file, bytes)?;
                    verified.push(SealedRun {
                        leaf: current.leaf,
                        source_generation: current.source_generation,
                        start_ms: current.start_ms,
                        end_ms,
                        bytes,
                        sha256,
                    });
                }
            }
        }
    }
    if verified.is_empty() {
        return Ok(None);
    }
    // The verified recovery extent can be shorter than the live WAV, which
    // pads missing samples during Stop. Preserve that file and publish the
    // recovered samples under their own no-replace name.
    let output_name = "mic.recovered-runs.wav";
    join_runs(capture_dir, &verified, output_name, None)?;
    Ok(Some(capture_dir.join(output_name)))
}

fn validate_run_order(
    run: &SealedRun,
    prior_generation: Option<u64>,
    prior_end: u64,
) -> Result<(), CutError> {
    if !is_generation_leaf(&run.leaf, run.source_generation)
        || run.source_generation >= MAX_SOURCE_RUNS
        || prior_generation.is_some_and(|prior| run.source_generation <= prior)
        || run.start_ms < prior_end
        || run.end_ms < run.start_ms
        || run.sha256.len() != 64
        || !run.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(error(
            "The microphone run facts are not ordered or authenticated.",
        ));
    }
    Ok(())
}

fn authorized_start(
    manifest: &record_recovery::CaptureManifest,
    start_mic: bool,
    generation: u64,
    at_ms: u64,
) -> bool {
    let pauses = manifest.pause_spans();
    if generation == 0
        && start_mic
        && at_ms <= 5_000
        && !pauses
            .spans()
            .iter()
            .any(|span| span.start_ms <= at_ms && at_ms <= span.end_ms)
    {
        return true;
    }
    pauses.spans().iter().any(|span| {
        span.start_ms <= at_ms
            && at_ms <= span.end_ms
            && manifest.settings_cuts().iter().any(|cut| {
                cut.microphone_enabled == Some(true)
                    && cut.recorded_ms == pauses.compact(span.start_ms)
            })
    })
}

fn trusted_start_microphone(dir: &Path, manifest: &record_recovery::CaptureManifest) -> bool {
    let marker = dir.join(".capture.json");
    let bytes = match cut_core::store::read_bounded_cache(&marker, 1024 * 1024) {
        cut_core::store::BoundedCacheRead::Bytes(bytes) => bytes,
        _ => return false,
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    value.get("capture_id").and_then(serde_json::Value::as_str)
        == Some(manifest.start.capture_id.as_str())
        && value.get("pid").and_then(serde_json::Value::as_u64)
            == Some(u64::from(manifest.start.owner_pid))
        && value.get("audio").and_then(serde_json::Value::as_bool) == Some(true)
        && value
            .get("pause")
            .and_then(|pause| pause.get("mode"))
            .and_then(serde_json::Value::as_str)
            == Some("enabled")
}

#[cfg(test)]
mod tests {
    use super::*;
    use record_capture::{
        AcknowledgementResult, BoundaryRequestResult, PauseStreamCoordinator,
        SelectedCaptureStreams, SessionPhase,
    };

    fn wav(path: &Path, rate: u32, frames: usize, value: i16) {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec).unwrap();
        for _ in 0..frames {
            writer.write_sample(value).unwrap();
        }
        writer.finalize().unwrap();
    }

    #[test]
    fn two_microphones_with_different_rates_become_one_48k_stereo_wav() {
        let dir = tempfile::tempdir().unwrap();
        wav(
            &dir.path().join(".mic-source-0000.wav"),
            44_100,
            4_410,
            1_000,
        );
        wav(
            &dir.path().join(".mic-source-0001.wav"),
            48_000,
            9_600,
            2_000,
        );
        let runs = vec![
            SealedRun::test(dir.path(), ".mic-source-0000.wav", 0, 100),
            SealedRun::test(dir.path(), ".mic-source-0001.wav", 100, 200),
        ];
        join_runs(dir.path(), &runs, "mic.wav", None).unwrap();
        let reader = hound::WavReader::open(dir.path().join("mic.wav")).unwrap();
        assert_eq!(
            (reader.spec().channels, reader.spec().sample_rate),
            (2, 48_000)
        );
        assert_eq!(reader.len(), 19_200);
        let samples = reader
            .into_samples::<i16>()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(samples[0], 1_000);
        assert_eq!(samples[9_600], 2_000);
    }

    #[test]
    fn a_missing_private_run_refuses_to_publish_a_partial_mic() {
        let dir = tempfile::tempdir().unwrap();
        let runs = vec![SealedRun::test(dir.path(), ".mic-source-0000.wav", 0, 100)];
        assert!(join_runs(dir.path(), &runs, "mic.wav", None).is_err());
        assert!(!dir.path().join("mic.wav").exists());
    }

    #[test]
    fn existing_different_wav_never_receives_the_producer_origin() {
        let dir = tempfile::tempdir().unwrap();
        let leaf = ".mic-source-0000.wav";
        wav(&dir.path().join(leaf), RATE, 480, 1_000);
        let run = SealedRun::test(dir.path(), leaf, 0, 10);
        let existing = dir.path().join("mic.wav");
        wav(&existing, RATE, 960, 2_000);
        let before = std::fs::read(&existing).unwrap();
        let binding = "test-camera-tail-mic";
        assert!(join_runs(dir.path(), &[run], "mic.wav", Some(binding)).is_err());
        assert_eq!(std::fs::read(&existing).unwrap(), before);
        assert!(!cut_media::cache_trust::trusted_bound(&existing, binding));
    }

    #[test]
    fn microphone_manifest_leaves_cannot_escape_or_alias_a_capture() {
        assert!(is_generated_leaf(".mic-source-0000.wav"));
        assert!(is_generation_leaf(".mic-source-0000.wav", 0));
        assert!(!is_generation_leaf(".mic-source-0001.wav", 0));
        for unsafe_leaf in [
            "../.mic-source-0000.wav",
            ".mic-source-0000.wav/../outside",
            ".mic-source-0000.wav\\outside",
            ".mic-source-0000.wav.bak",
            ".mic-source-.wav",
        ] {
            assert!(!is_generated_leaf(unsafe_leaf));
        }
    }

    #[cfg(unix)]
    #[test]
    fn recovery_reader_rejects_linked_private_runs() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let other = outside.path().join("other.wav");
        wav(&other, 48_000, 48, 4);
        let leaf = dir.path().join(".mic-source-0000.wav");
        symlink(&other, &leaf).unwrap();
        assert!(open_private_leaf(dir.path(), ".mic-source-0000.wav").is_err());
        std::fs::remove_file(&leaf).unwrap();
        std::fs::hard_link(&other, &leaf).unwrap();
        assert!(open_private_leaf(dir.path(), ".mic-source-0000.wav").is_err());
    }

    #[test]
    fn sealed_off_microphone_acknowledges_only_a_muted_resume() {
        for enabled in [false, true] {
            let mut coordinator = PauseStreamCoordinator::new(
                SelectedCaptureStreams::new(true, false, false, false),
                None,
            );
            assert!(coordinator.start().changed());
            let pause = match coordinator.request_pause_at(Instant::now()) {
                BoundaryRequestResult::Issued(boundary) => boundary,
                other => panic!("expected Pause: {other:?}"),
            };
            for stream in [
                RecordingStream::ScreenVideo,
                RecordingStream::MicrophoneAudio,
            ] {
                let result = coordinator.acknowledge(StreamAcknowledgement::PauseSealed {
                    stream,
                    generation: pause.generation,
                });
                assert!(matches!(result, AcknowledgementResult::Accepted { .. }));
            }
            assert_eq!(coordinator.phase(), SessionPhase::Paused);
            assert!(coordinator.stage_resume_audio(enabled, false));
            let resume = match coordinator.request_resume_at(Instant::now()) {
                BoundaryRequestResult::Issued(boundary) => boundary,
                other => panic!("expected Resume: {other:?}"),
            };
            let dir = tempfile::tempdir().unwrap();
            let owner = SwitchableMicrophoneCapture {
                dir: dir.path().to_path_buf(),
                origin: Instant::now(),
                gate: coordinator.pause_gate(),
                terminal: AtomicBool::new(false),
                terminal_at_ms: AtomicU64::new(u64::MAX),
                state: Mutex::new(State {
                    disabled_at_cut: true,
                    ..State::default()
                }),
            };
            owner.request_boundary(&resume, Instant::now()).unwrap();
            let ack = owner
                .poll_acknowledgement()
                .expect("sealed owner acknowledgement");
            assert!(owner.request_boundary(&resume, Instant::now()).is_err());
            assert_eq!(
                ack,
                if enabled {
                    StreamAcknowledgement::ResumeRefused {
                        stream: RecordingStream::MicrophoneAudio,
                        generation: resume.generation,
                    }
                } else {
                    StreamAcknowledgement::ResumeReady {
                        stream: RecordingStream::MicrophoneAudio,
                        generation: resume.generation,
                    }
                }
            );
        }
    }

    #[test]
    fn terminal_microphone_extent_is_set_once_before_a_slow_join() {
        let coordinator = PauseStreamCoordinator::new(SelectedCaptureStreams::screen_only(), None);
        let dir = tempfile::tempdir().unwrap();
        let owner = SwitchableMicrophoneCapture {
            dir: dir.path().to_path_buf(),
            origin: Instant::now() - std::time::Duration::from_secs(2),
            gate: coordinator.pause_gate(),
            terminal: AtomicBool::new(false),
            terminal_at_ms: AtomicU64::new(u64::MAX),
            state: Mutex::new(State::default()),
        };
        owner.stop();
        let first = owner.terminal_at_ms.load(Ordering::Acquire);
        assert!(first >= 2_000);
        std::thread::sleep(std::time::Duration::from_millis(5));
        owner.stop();
        assert_eq!(owner.terminal_at_ms.load(Ordering::Acquire), first);
        assert_eq!(owner.bounded_end_ms(), first);
    }

    #[test]
    fn recovery_refuses_a_larger_leaf_before_checking_its_wrong_hash() {
        let dir = tempfile::tempdir().unwrap();
        let start = record_recovery::CaptureStart::new("cap_oversized_mic", 1_000);
        drop(record_recovery::ManifestOwner::begin(dir.path(), start.clone()).unwrap());
        std::fs::write(
            dir.path().join(".capture.json"),
            serde_json::to_vec(&serde_json::json!({
                "capture_id": start.capture_id,
                "pid": start.owner_pid,
                "audio": true,
                "pause": { "mode": "enabled" },
            }))
            .unwrap(),
        )
        .unwrap();
        let leaf = ".mic-source-0000.wav";
        let path = dir.path().join(leaf);
        wav(&path, RATE, 480, 1_000);
        let mut run = SealedRun::test(dir.path(), leaf, 0, 10);
        run.sha256 = "0".repeat(64);
        OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(run.bytes + 65_536)
            .unwrap();
        let record = RunManifest {
            schema: SCHEMA.into(),
            sealed: vec![run],
            current: None,
        };
        std::fs::write(
            dir.path().join(MANIFEST),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();

        let manifest = record_recovery::read_manifest(dir.path()).unwrap();
        let refusal = recover_verified_runs(dir.path(), &start.capture_id, &manifest).unwrap_err();
        assert!(refusal.cause.contains("differs from its verified length"));
        assert!(!dir.path().join("mic.recovered-runs.wav").exists());

        let bytes = std::fs::metadata(path).unwrap().len();
        let refusal = open_run_input(dir.path(), leaf, Some(bytes), bytes - 1).unwrap_err();
        assert!(refusal.cause.contains("exceeds its bounded size"));
    }

    #[test]
    fn microphone_wav_cannot_claim_samples_past_the_end_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let leaf = ".mic-source-0000.wav";
        let path = dir.path().join(leaf);
        wav(&path, RATE, 480, 1_000);
        let (mut file, bytes) = open_run_input(dir.path(), leaf, None, MAX_SOURCE_BYTES).unwrap();
        let layout = read_run_wav(&mut file, bytes).unwrap();
        drop(file);
        use std::io::Write;
        let mut file = OpenOptions::new().write(true).open(&path).unwrap();
        file.seek(SeekFrom::Start(layout.data_offset - 4)).unwrap();
        file.write_all(&((layout.data_bytes as u32) + 2).to_le_bytes())
            .unwrap();
        drop(file);

        let run = SealedRun::test(dir.path(), leaf, 0, 10);
        let refusal = join_runs(dir.path(), &[run], "mic.recovered-runs.wav", None).unwrap_err();
        assert!(refusal.cause.contains("data extent does not fit its file"));
        assert!(!dir.path().join("mic.recovered-runs.wav").exists());
    }

    #[test]
    fn microphone_hash_never_reads_beyond_the_admitted_prefix() {
        let mut file = tempfile::tempfile().unwrap();
        use std::io::Write;
        file.write_all(b"prefix trailing bytes").unwrap();
        let hash = hash_run_bytes(&mut file, 6).unwrap();
        assert_eq!(file.stream_position().unwrap(), 6);
        assert_eq!(hash, format!("{:x}", Sha256::digest(b"prefix")));
    }

    #[test]
    fn stopped_local_take_can_recover_sealed_microphone_without_restarting() {
        let dir = tempfile::tempdir().unwrap();
        let start = record_recovery::CaptureStart::new("cap_local_mic_failure", 1_000);
        let owner = record_recovery::ManifestOwner::begin(dir.path(), start.clone()).unwrap();
        drop(owner);
        std::fs::write(
            dir.path().join(".capture.json"),
            serde_json::to_vec(&serde_json::json!({
                "capture_id": start.capture_id,
                "pid": start.owner_pid,
                "audio": true,
                "pause": { "mode": "enabled" },
            }))
            .unwrap(),
        )
        .unwrap();
        let leaf = ".mic-source-0000.wav";
        wav(&dir.path().join(leaf), 48_000, 48_000, 1_000);
        let mut ledger = RunManifest {
            schema: SCHEMA.into(),
            sealed: vec![SealedRun::test(dir.path(), leaf, 0, 1_000)],
            current: None,
        };
        let manifest = record_recovery::read_manifest(dir.path()).unwrap();
        let write_ledger = |ledger: &RunManifest| {
            std::fs::write(
                dir.path().join(MANIFEST),
                serde_json::to_vec(ledger).unwrap(),
            )
            .unwrap();
        };
        write_ledger(&ledger);
        // Stop may already have published a longer, silence-padded WAV.
        let original = dir.path().join("mic.wav");
        wav(&original, 48_000, 96_000, 1_000);
        let original_hash = hash_private_leaf_for_path(&original, None).unwrap();
        let published = recover_verified_runs(dir.path(), &start.capture_id, &manifest)
            .unwrap()
            .unwrap();
        assert_eq!(
            hound::WavReader::open(published).unwrap().duration(),
            48_000
        );

        assert_eq!(
            hash_private_leaf_for_path(&original, None).unwrap(),
            original_hash
        );
        ledger.current = Some(CurrentRunIntent {
            leaf: ".mic-source-0001.wav".into(),
            source_generation: 1,
            start_ms: 1_000,
        });
        write_ledger(&ledger);
        assert!(
            recover_verified_runs(dir.path(), &start.capture_id, &manifest)
                .unwrap_err()
                .cause
                .contains("owner is not proven stopped")
        );
    }

    #[test]
    fn interrupted_three_source_microphone_take_recovers_one_wav() {
        let dir = tempfile::tempdir().unwrap();
        let mut start = record_recovery::CaptureStart::new("cap_three_microphones", 1_000);
        start.owner_pid = 999_999;
        start.owner_identity = "stopped-owner".into();
        let mut owner = record_recovery::ManifestOwner::begin(dir.path(), start.clone()).unwrap();
        let cut = |generation, recorded_ms| record_recovery::SettingsCut {
            generation,
            recorded_ms,
            screen_source: None,
            screen_end: None,
            camera_presentation: None,
            camera_layout: None,
            camera_ended: false,
            microphone_enabled: Some(true),
            system_audio_enabled: None,
        };
        owner.pause_start(1_000).unwrap();
        owner
            .pause_end_with_settings(2_000, Some(cut(1, 1_000)))
            .unwrap();
        owner.pause_start(3_000).unwrap();
        owner
            .pause_end_with_settings(4_000, Some(cut(2, 2_000)))
            .unwrap();
        drop(owner);
        std::fs::write(
            dir.path().join(".capture.json"),
            serde_json::to_vec(&serde_json::json!({
                "capture_id": start.capture_id,
                "pid": start.owner_pid,
                "audio": true,
                "pause": { "mode": "enabled" },
            }))
            .unwrap(),
        )
        .unwrap();
        let names = [
            ".mic-source-0000.wav",
            ".mic-source-0001.wav",
            ".mic-source-0002.wav",
        ];
        for (index, name) in names.iter().enumerate() {
            wav(
                &dir.path().join(name),
                48_000,
                48_000 * (index * 2 + 1),
                (index as i16 + 1) * 1_000,
            );
        }
        let ledger = RunManifest {
            schema: SCHEMA.into(),
            sealed: vec![
                SealedRun {
                    source_generation: 0,
                    ..SealedRun::test(dir.path(), names[0], 0, 1_000)
                },
                SealedRun {
                    source_generation: 1,
                    ..SealedRun::test(dir.path(), names[1], 2_000, 3_000)
                },
            ],
            current: Some(CurrentRunIntent {
                leaf: names[2].into(),
                source_generation: 2,
                start_ms: 4_000,
            }),
        };
        std::fs::write(
            dir.path().join(MANIFEST),
            serde_json::to_vec(&ledger).unwrap(),
        )
        .unwrap();
        let manifest = record_recovery::read_manifest(dir.path()).unwrap();
        let published = recover_verified_runs(dir.path(), &start.capture_id, &manifest)
            .unwrap()
            .unwrap();
        assert_eq!(published, dir.path().join("mic.recovered-runs.wav"));
        let samples = hound::WavReader::open(published)
            .unwrap()
            .into_samples::<i16>()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(samples.len(), 5 * 48_000 * 2);
        assert_eq!(samples[0], 1_000);
        assert_eq!(samples[2 * 48_000 * 2], 2_000);
        assert_eq!(samples[4 * 48_000 * 2], 3_000);
    }
}

#[cfg(test)]
impl SealedRun {
    fn test(dir: &Path, leaf: &str, start_ms: u64, end_ms: u64) -> Self {
        let (bytes, sha256) = hash_private_leaf(dir, leaf).unwrap_or((0, String::new()));
        Self {
            leaf: leaf.into(),
            source_generation: 0,
            start_ms,
            end_ms,
            bytes,
            sha256,
        }
    }
}
