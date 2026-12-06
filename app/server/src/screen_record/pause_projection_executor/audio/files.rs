//! Local file access for the pause-projection audio join: every file is opened
//! no-follow as a plain regular file, and a journal-named file must resolve
//! inside its own recording folder.
use super::{refusal, CHECK_ACCESS, RESTORE_AUDIO};
use cut_core::CutError;
use record_recovery::{is_plain_regular_file, is_windows_device_name};
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub(super) fn open_local(path: &Path) -> Result<File, CutError> {
    if !is_plain_regular_file(path).map_err(|error| refusal(error.to_string(), CHECK_ACCESS))? {
        return Err(refusal(
            "the recording audio file is missing, linked, or not a regular file",
            RESTORE_AUDIO,
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(audio_error)?;
    {
        let metadata = file.metadata().map_err(audio_error)?;
        metadata.is_file() && !is_reparse(&metadata)
    }
    .then_some(file)
    .ok_or_else(|| {
        refusal(
            "the opened recording audio is not a regular file",
            RESTORE_AUDIO,
        )
    })
}

/// Only a name-surrogate reparse point (symbolic link, junction) names another
/// entry. Cloud placeholders, compressed and deduplicated files are the file
/// itself, so they are not refused here (the shared project-file rule).
fn is_reparse(metadata: &std::fs::Metadata) -> bool {
    cut_core::reparse::names_another_entry(metadata)
}

pub(super) fn read_nofollow(path: &Path) -> Result<Vec<u8>, CutError> {
    let mut file = open_local(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(audio_error)?;
    Ok(bytes)
}

pub(super) fn audio_error(_error: std::io::Error) -> CutError {
    refusal("The recording audio could not be accessed.", CHECK_ACCESS)
}

/// The journal names this file; it must be a plain relative name whose every
/// step inside the recording folder is an ordinary folder or file, never a
/// link, `..`, a root or a drive. Anything else is refused before it is opened.
pub(super) fn contained_audio_leaf(
    capture_dir: &Path,
    artifact: &str,
) -> Result<PathBuf, CutError> {
    let components = Path::new(artifact).components().collect::<Vec<_>>();
    if components.is_empty()
        || components.iter().any(|component| match component {
            Component::Normal(name) => name.to_str().is_some_and(is_windows_device_name),
            _ => true,
        })
    {
        return Err(refusal(
            "audio artifact is not a relative path",
            RESTORE_AUDIO,
        ));
    }
    let mut path = capture_dir.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        path.push(component);
        let plain = if index + 1 == components.len() {
            is_plain_regular_file(&path)
        } else {
            record_recovery::is_plain_dir(&path)
        }
        .map_err(|_| refusal("audio path could not be inspected", CHECK_ACCESS))?;
        if !plain {
            return Err(refusal(
                "audio file is missing, linked, or outside its folder",
                RESTORE_AUDIO,
            ));
        }
    }
    Ok(path)
}
