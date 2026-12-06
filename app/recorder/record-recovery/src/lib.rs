//! Durable, append-only capture checkpoint ownership and fail-closed recovery.
//!
//! A live encoder's open container is deliberately never a recovery input. Backends
//! publish a checkpoint only after closing its own MP4; recovery re-hashes and probes
//! those immutable files before a concat/remux operation can use them.

mod atomic;
pub mod camera;
mod camera_runs;
pub mod camera_timing;
mod color;
mod containment;
mod contract;
mod empty_stop;
mod frame_grid;
mod gst_leftovers;
mod integrity;
mod journal;
mod journal_problem;
#[cfg(target_os = "macos")]
mod macos_owner;
mod manifest;
mod manifest_append;
mod media;
mod pause;
mod recovery;
mod resume_withdraw;
#[cfg(test)]
mod resume_withdraw_tests;
mod run_stitch;
mod segment;
mod session_contract;
mod session_journal;
mod session_journal_io;
mod session_validation;
mod settings_cut;
mod single_name;
mod sound_cut;
mod source_origin;
mod staging;
mod status;
mod stitch;
mod torn_repair;
#[cfg(windows)]
mod windows_owner;
#[cfg(test)]
mod write_lock_tests;
mod writer_fence;

#[cfg(test)]
mod cadence_stitch_tests;
#[cfg(test)]
mod camera_tests;
#[cfg(test)]
mod camera_timing_tests;
#[cfg(test)]
mod empty_stop_tests;
#[cfg(test)]
mod manifest_tests;
#[cfg(test)]
mod media_input_tests;
#[cfg(test)]
mod pause_tests;
#[cfg(test)]
mod publication_tests;
#[cfg(test)]
mod stitch_color_bound_tests;
#[cfg(test)]
mod stitch_color_tests;
/// Tests write this engine's origin records (`cut_media::cache_trust`) when
/// they publish checkpoints. Point the engine's home at a per-process temp
/// folder before any test runs, so a test never writes into the person's real
/// ShellX Cut data.
#[cfg(test)]
mod test_home {
    static OWNED_HOME: std::sync::OnceLock<(u32, std::path::PathBuf, (u64, u64))> =
        std::sync::OnceLock::new();

    /// Identity of a directory this process created: `(volume serial number, file
    /// index)` on Windows, `(device, inode)` on unix. `None` for a link, a
    /// junction or a non-directory, so a replaced path is never taken for the
    /// original. The body between the markers is a copy of `directory_identity`
    /// in `app/core/src/test_isolation.rs` and of the one in the other recorder
    /// crate (these crates do not depend on `cut-core`); keep them equal.
    fn directory_identity(path: &std::path::Path) -> Option<(u64, u64)> {
        // identity-copy:begin (byte-equal in the three files named in the doc comment above)
        let meta = std::fs::symlink_metadata(path).ok()?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Some((meta.dev(), meta.ino()))
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Storage::FileSystem as win;
            // Open the folder itself (never what a junction points to) and ask the
            // file system who it is: volume serial number and file index. The
            // creation time is NOT an identity: NTFS tunnelling hands a folder that
            // is deleted and created again under the same name the old time.
            let handle = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(win::FILE_FLAG_BACKUP_SEMANTICS | win::FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
                .ok()?;
            // SAFETY: the handle is owned by `handle` and stays open for the call;
            // the out-struct is plain data we own.
            let info = unsafe {
                let mut info: win::BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
                if win::GetFileInformationByHandle(handle.as_raw_handle() as _, &mut info) == 0 {
                    return None;
                }
                info
            };
            if info.dwFileAttributes & win::FILE_ATTRIBUTE_REPARSE_POINT != 0
                || info.dwFileAttributes & win::FILE_ATTRIBUTE_DIRECTORY == 0
            {
                return None;
            }
            Some((
                u64::from(info.dwVolumeSerialNumber),
                (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
            ))
        }
        // identity-copy:end
    }

    extern "C" fn cleanup() {
        let Some((pid, home, pinned)) = OWNED_HOME.get() else {
            return;
        };
        if *pid != std::process::id() {
            return;
        }
        if directory_identity(home) != Some(*pinned) {
            return;
        }
        match std::fs::remove_dir_all(home) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                use std::io::Write;
                let _ = writeln!(std::io::stderr(), "test home cleanup failed: {error}");
            }
            _ => {}
        }
    }

    extern "C" fn init() {
        let home = std::env::temp_dir().join(format!("cut-test-process-{}", std::process::id()));
        let owned = std::fs::create_dir(&home).is_ok();
        let _ = std::fs::create_dir_all(&home);
        std::env::set_var("SHELLX_CUT_HOME", &home);
        let pinned = if owned {
            directory_identity(&home)
        } else {
            None
        };
        if let Some(pinned) = pinned {
            let _ = OWNED_HOME.set((std::process::id(), home, pinned));
            extern "C" {
                fn atexit(callback: extern "C" fn()) -> i32;
            }
            // SAFETY: cleanup has C ABI and remains valid for the process lifetime.
            assert_eq!(unsafe { atexit(cleanup) }, 0, "register test home cleanup");
        }
    }
    #[cfg_attr(
        any(target_os = "linux", target_os = "android", target_os = "freebsd"),
        link_section = ".init_array"
    )]
    #[cfg_attr(target_os = "macos", link_section = "__DATA,__mod_init_func")]
    #[cfg_attr(windows, link_section = ".CRT$XCU")]
    #[used]
    static INIT: extern "C" fn() = init;

    #[test]
    fn private_home_is_removed_after_process_exit() {
        if std::env::var_os("CUT_CLEANUP_CHILD").is_some() {
            let home = std::path::PathBuf::from(std::env::var_os("SHELLX_CUT_HOME").unwrap());
            std::fs::write(home.join("cleanup-proof"), b"owned").unwrap();
            println!("cleanup child ran");
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "test_home::private_home_is_removed_after_process_exit",
                "--nocapture",
            ])
            .env("CUT_CLEANUP_CHILD", "1")
            .env("TMPDIR", temp.path())
            .env("TEMP", temp.path())
            .env("TMP", temp.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("cleanup child ran"));
        let leftovers: Vec<_> = std::fs::read_dir(temp.path()).unwrap().collect();
        assert!(
            leftovers.is_empty(),
            "private test home remains: {leftovers:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_deleted_and_recreated_directory_has_a_new_identity() {
        // NTFS file system tunnelling gives a folder that is deleted and created
        // again under the same name within a few seconds the OLD creation time, so
        // the creation time alone cannot tell "the folder I made" from a copy.
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("home");
        let mut seen = std::collections::HashSet::new();
        for round in 0..20 {
            std::fs::create_dir(&dir).unwrap();
            let identity = directory_identity(&dir).expect("a plain directory has an identity");
            assert!(
                seen.insert(identity),
                "round {round}: a recreated directory repeated an earlier identity {identity:?}"
            );
            std::fs::remove_dir(&dir).unwrap();
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_has_no_identity() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("target");
        let junction = temp.path().join("junction");
        std::fs::create_dir(&target).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&target)
            .output()
            .unwrap();
        assert!(made.status.success(), "mklink /J failed: {made:?}");
        assert!(directory_identity(&target).is_some());
        assert_eq!(
            directory_identity(&junction),
            None,
            "a junction is never the folder"
        );
    }

    #[test]
    fn replaced_home_is_not_removed_after_process_exit() {
        if std::env::var_os("CUT_REPLACED_HOME_CHILD").is_some() {
            let home = std::path::PathBuf::from(std::env::var_os("SHELLX_CUT_HOME").unwrap());
            let moved = home
                .parent()
                .unwrap()
                .join(format!("original-{}", std::process::id()));
            std::fs::rename(&home, &moved).unwrap();
            std::fs::create_dir(&home).unwrap();
            std::fs::write(home.join("survivor.txt"), b"do-not-delete").unwrap();
            println!("replaced child ran");
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "test_home::replaced_home_is_not_removed_after_process_exit",
                "--nocapture",
            ])
            .env("CUT_REPLACED_HOME_CHILD", "1")
            .env("TMPDIR", temp.path())
            .env("TEMP", temp.path())
            .env("TMP", temp.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("replaced child ran"));
        let survivors: Vec<_> = std::fs::read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("cut-test-process-"))
            })
            .collect();
        assert_eq!(
            survivors.len(),
            1,
            "replaced test home directory must be left untouched: {survivors:?}"
        );
        assert_eq!(
            std::fs::read(survivors[0].join("survivor.txt")).unwrap(),
            b"do-not-delete"
        );
    }
}

#[cfg(test)]
mod receipt_tests;
#[cfg(test)]
mod recovery_pause_tests;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod session_input_sidecar_tests;
#[cfg(test)]
mod session_journal_io_tests;
#[cfg(test)]
mod session_journal_tests;
#[cfg(test)]
mod sound_cut_tests;
#[cfg(test)]
mod stitch_pause_tests;
#[cfg(all(test, unix))]
mod stitch_sparse_tests;
#[cfg(test)]
mod stitch_tests;
#[cfg(test)]
mod tests;

pub use atomic::{publish_new_synced, replace_file_synced, replace_synced};
pub use camera::{
    is_safe_camera_leaf, list_unsealed_camera_files, public_camera_file_name, CameraRecoveryCache,
    CameraRecoveryCacheEntry, UnsealedCameraFile, UnsealedCameraKind, CAMERA_RECOVERY_CACHE_FILE,
    CAMERA_RECOVERY_CACHE_SCHEMA,
};
pub use camera_runs::{
    camera_run_index, camera_run_leaf, MAX_CAMERA_RUNS, MAX_CAMERA_RUN_BYTES,
    MAX_CAMERA_TOTAL_BYTES,
};
pub use color::StreamColor;
pub use containment::CaptureRoot;
pub use contract::{
    CaptureManifest, CaptureStart, Checkpoint, CheckpointFacts, ManifestError, MediaFacts,
    RecoveryReceipt, RecoveryState,
};
pub use frame_grid::{
    quantize_run_aware_stitch, ExactFrameGridDuration, FrameGridError, FrameGridStitchPlan,
    FrameGridStitchSpan,
};
pub use journal_problem::{
    journal_problem, verified_checkpoint_count, JournalProblem, JournalProblemKind,
};
pub use manifest::{
    is_plain_dir, is_plain_regular_file, read_manifest, ManifestOwner, MANIFEST_FILE,
};
pub use media::{probe_own_output as probe_media_without_decode, verify_media};
pub use pause::{EmptyOpenPart, PauseSpan, PauseSpans, MAX_PAUSE_SPANS};
pub use recovery::{owner_state, recover_interrupted, OwnerState, RecoveryResult};
pub use run_stitch::{plan_run_aware_stitch, RunAwareStitchPlan, RunAwareStitchSpan};
pub use session_contract::{
    CheckpointSequenceRange, DurableStateTransition, RecordingInputSidecarPin,
    RecordingProjectBinding, RecordingProjectIdentity, RecordingSessionIntent,
    RecordingSessionJournalEntry, RecordingSessionState, RecordingStream, SealedRun,
    SessionJournalError, SessionTerminal, StreamFragment, StreamFragmentFacts, TerminalDisposition,
    RECORDING_PROJECT_ID_SCHEMA, RECORDING_SESSION_JOURNAL_SCHEMA,
};
pub use session_journal::RecordingSessionJournal;
pub use session_journal_io::{
    RecordingSessionJournalFile, MAX_SESSION_JOURNAL_BYTES, RECORDING_SESSION_JOURNAL_FILE,
};
pub use settings_cut::{
    RecordedCameraLayout, RecordedCameraPresentation, RecordedCameraShape, RecordedScreenChoice,
    ScreenEndCause, SettingsCut,
};
pub use single_name::has_single_name;
pub use sound_cut::{
    cut_wav_file, cut_wav_stream, IndexedWav, WavCutSummary, WAV_CLOCK_CHUNK, WAV_GAP_CHUNK,
    WAV_GAP_ENTRY_BYTES, WAV_GAP_INDEX_BYTES,
};
pub use source_origin::{
    paused_source_binding, paused_source_origin_recorded, publish_verified_source,
    source_origin_matches, source_origin_stat_matches,
};
pub use staging::{
    create_staging_file, windows_wgc_path_budget, PrivateStaging, WindowsWgcPathBudget,
};
pub use status::{
    recovery_status, recovery_status_quick, CaptureRecoveryState, CaptureRecoveryStatus,
    ReceiptStatus,
};
pub use stitch::{
    prepare_cfr_segment, stitch_complete, stitch_complete_with_media, stitch_progress,
    StitchedMedia,
};
pub use torn_repair::seal_torn_receipt;
pub use writer_fence::take_back_writer_live;
mod windows_device_name;
pub use windows_device_name::is_windows_device_name;
#[cfg(test)]
mod journal_problem_tests;
#[cfg(test)]
mod journal_problem_verified_tests;
