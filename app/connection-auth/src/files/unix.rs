//! All final file operations are relative to a validated directory handle.
use crate::{StoreError, StoreResult};
use std::ffi::CString;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_ID: AtomicU64 = AtomicU64::new(0);

fn verify(file: &File, directory: bool) -> StoreResult<()> {
    let meta = file.metadata().map_err(|_| StoreError::UnsafeProfile)?;
    if meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
        || if directory {
            !meta.is_dir()
        } else {
            !meta.is_file() || meta.nlink() != 1
        }
    {
        return Err(StoreError::UnsafeProfile);
    }
    Ok(())
}

pub fn ensure_private_dir(path: &Path) -> StoreResult<()> {
    let result = std::fs::DirBuilder::new().mode(0o700).create(path);
    if let Err(error) = result {
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(StoreError::Io);
        }
    }
    directory(path).map(|_| ())
}

/// A pre-existing state home may expose its name to other accounts, but may
/// not let them replace the private connection folder. New homes are 0700.
pub fn ensure_private_home(path: &Path) -> StoreResult<()> {
    match std::fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(StoreError::Io),
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| StoreError::UnsafeProfile)?;
    let meta = file.metadata().map_err(|_| StoreError::UnsafeProfile)?;
    if !meta.is_dir()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o022 != 0
        || meta.mode() & 0o200 == 0
    {
        return Err(StoreError::UnsafeProfile);
    }
    Ok(())
}

fn directory(path: &Path) -> StoreResult<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| StoreError::UnsafeProfile)?;
    verify(&file, true)?;
    Ok(file)
}

fn relative(path: &Path) -> StoreResult<(File, CString)> {
    let parent = directory(path.parent().ok_or(StoreError::UnsafeProfile)?)?;
    let name = CString::new(
        path.file_name()
            .ok_or(StoreError::UnsafeProfile)?
            .as_bytes(),
    )
    .map_err(|_| StoreError::UnsafeProfile)?;
    Ok((parent, name))
}

fn open_at(parent: &File, name: &CString, flags: i32) -> StoreResult<File> {
    // O_NOFOLLOW rejects symlinks; O_NONBLOCK prevents a hostile FIFO from
    // blocking before fstat can refuse it. Parent is held by descriptor.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            0o600,
        )
    };
    if fd < 0 {
        return Err(
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::NotFound {
                StoreError::Missing
            } else {
                StoreError::UnsafeProfile
            },
        );
    }
    let file = unsafe { File::from_raw_fd(fd) };
    verify(&file, false)?;
    Ok(file)
}

pub fn read_private(path: &Path) -> StoreResult<Option<Vec<u8>>> {
    let (parent, name) = relative(path)?;
    let file = match open_at(&parent, &name, libc::O_RDONLY) {
        Ok(file) => file,
        Err(StoreError::Missing) => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(4097)
        .read_to_end(&mut bytes)
        .map_err(|_| StoreError::Io)?;
    if bytes.len() > 4096 {
        return Err(StoreError::Corrupt);
    }
    Ok(Some(bytes))
}

pub fn write_private(path: &Path, bytes: &[u8]) -> StoreResult<()> {
    if bytes.len() > 4096 {
        return Err(StoreError::Corrupt);
    }
    let (parent, name) = relative(path)?;
    match open_at(&parent, &name, libc::O_RDONLY) {
        Ok(_) | Err(StoreError::Missing) => {}
        Err(error) => return Err(error),
    }
    let temp = CString::new(format!(
        ".policy-{}-{}.tmp",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ))
    .map_err(|_| StoreError::Io)?;
    let mut created = false;
    let result = (|| {
        let mut file = open_at(
            &parent,
            &temp,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        )?;
        created = true;
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| StoreError::Io)?;
        if unsafe {
            libc::renameat(
                parent.as_raw_fd(),
                temp.as_ptr(),
                parent.as_raw_fd(),
                name.as_ptr(),
            )
        } != 0
        {
            return Err(StoreError::Io);
        }
        parent.sync_all().map_err(|_| StoreError::Io)
    })();
    // Exact session-owned temporary name; never a glob or another profile.
    if created {
        unsafe {
            libc::unlinkat(parent.as_raw_fd(), temp.as_ptr(), 0);
        }
    }
    result
}

pub fn open_lock(path: &Path) -> StoreResult<File> {
    let (parent, name) = relative(path)?;
    open_at(&parent, &name, libc::O_RDWR | libc::O_CREAT)
}
