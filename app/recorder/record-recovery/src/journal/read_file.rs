//! Size-bounded, no-follow read of the journal file.
use std::fs::OpenOptions;
use std::io::Read;
use std::path::Path;

use crate::contract::ManifestError;
use crate::manifest::io;

// A recording checkpoint is small and is appended every 15 seconds. Leave
// room for long sessions while refusing planted project files before parsing.
pub(super) const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;

pub(super) fn read_nofollow(path: &Path) -> Result<Vec<u8>, ManifestError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path).map_err(|source| io(path, source))?;
    if file.metadata().map_err(|source| io(path, source))?.len() > MAX_MANIFEST_BYTES {
        return Err(ManifestError::Invalid(
            "capture manifest exceeds its size limit".into(),
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| io(path, source))?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(ManifestError::Invalid(
            "capture manifest exceeds its size limit".into(),
        ));
    }
    Ok(bytes)
}
