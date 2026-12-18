//! The staged output's identity and the output-folder permission rule.

use std::fs;

/// Everyone can write (other-write) and nothing stops them replacing each
/// other's files (no sticky bit). Group-write alone is not refused.
#[cfg(unix)]
pub(super) fn everyone_can_replace_files(mode: u32) -> bool {
    mode & 0o002 != 0 && mode & 0o1000 == 0
}

/// Keep the Unix reservation open so its inode cannot be reused if the path
/// is replaced while FFmpeg is writing. FFmpeg may truncate the same file.
pub(super) struct ReservedFile {
    #[cfg(unix)]
    _pin: fs::File,
    #[cfg(unix)]
    identity: (u64, u64, u32),
}

impl ReservedFile {
    #[cfg(unix)]
    pub(super) fn of(file: fs::File) -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata()?;
        Ok(Self {
            _pin: file,
            identity: (meta.dev(), meta.ino(), meta.uid()),
        })
    }

    #[cfg(not(unix))]
    pub(super) fn of(_file: fs::File) -> std::io::Result<Self> {
        Ok(Self {})
    }

    #[cfg(unix)]
    pub(super) fn still_ours(&self, now: &fs::Metadata) -> bool {
        use std::os::unix::fs::MetadataExt;
        self.identity == (now.dev(), now.ino(), now.uid())
            && now.nlink() == 1
            && now.mode() & 0o077 == 0
    }

    #[cfg(not(unix))]
    pub(super) fn still_ours(&self, _now: &fs::Metadata) -> bool {
        true
    }
}
