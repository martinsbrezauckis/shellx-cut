//! Private preparation shared by the engine and desktop shell.

use std::io;
use std::path::Path;

/// Create only Cut's state root with private Unix permissions. Existing roots
/// are inspected and, when owned here, made private (0700) through an open
/// handle whenever group or others have any access.
pub(crate) fn create_private_state_home_at(home: &Path) -> io::Result<()> {
    if let Some(parent) = home
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }
    // Built per platform: on Windows the builder is never changed, and a `mut` there fails the lint.
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = std::fs::DirBuilder::new();
    let created = match builder.create(home) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = std::fs::symlink_metadata(home)?;
            if metadata.is_dir() && !metadata.file_type().is_symlink() {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "state home is not an ordinary folder",
                ))
            }
        }
        Err(error) => Err(error),
    };
    created?;
    #[cfg(unix)]
    secure_existing_state_home_with(
        home,
        unsafe { libc::geteuid() },
        std::fs::File::set_permissions,
    )
    .map_err(io::Error::other)?;
    Ok(())
}

#[cfg(unix)]
pub(crate) fn secure_existing_state_home_with(
    home: &Path,
    effective_uid: u32,
    set_mode: impl FnOnce(&std::fs::File, std::fs::Permissions) -> io::Result<()>,
) -> Result<(), &'static str> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    let folder = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(home)
        .map_err(|_| "state home cannot be inspected")?;
    let metadata = folder
        .metadata()
        .map_err(|_| "state home cannot be inspected")?;
    if metadata.uid() != effective_uid {
        return Err("state home is shared with another user");
    }
    if metadata.permissions().mode() & 0o200 == 0 {
        return Err("state home is read-only");
    }
    // Any access for group or others (read, write or search) is taken away,
    // so an older 0755 or 0750 folder becomes private too; owner bits stay.
    if metadata.permissions().mode() & 0o077 != 0 {
        set_mode(&folder, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| "state home permissions cannot be set")?;
        let mode = folder
            .metadata()
            .map_err(|_| "state home permissions cannot be checked")?
            .permissions()
            .mode();
        if mode & 0o777 != 0o700 {
            return Err("state home permissions cannot be set");
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        if !clear_macos_extended_acl(folder.as_raw_fd()) {
            return Err("state home ACL cannot be cleared");
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn clear_macos_extended_acl(fd: libc::c_int) -> bool {
    const ACL_TYPE_EXTENDED: libc::c_int = 0x0000_0100;
    extern "C" {
        fn acl_init(count: libc::c_int) -> *mut libc::c_void;
        fn acl_set_fd_np(
            fd: libc::c_int,
            acl: *mut libc::c_void,
            acl_type: libc::c_int,
        ) -> libc::c_int;
        fn acl_free(obj_p: *mut libc::c_void) -> libc::c_int;
    }
    let empty = unsafe { acl_init(0) };
    if empty.is_null() {
        return false;
    }
    let rc = unsafe { acl_set_fd_np(fd, empty, ACL_TYPE_EXTENDED) };
    unsafe {
        acl_free(empty);
    }
    rc == 0
}
