//! What the Linux AppImage self-update needs around the updater plugin.
//!
//! * The verified new image takes the running image's place in one step
//!   ([`replace_image`]): it is written to a new file beside the image, flushed,
//!   and renamed over it. The updater plugin's own AppImage install moves the
//!   running image away first and then writes the new one at its path, so an app
//!   stopped during that write left a cut-off file that does not start.
//! * The release feed may name the oldest C library (glibc) the new AppImage
//!   runs on (`minimumGlibc` in its `linux-x86_64` entry). On an older system
//!   nothing is downloaded and the person reads why.
//! * Before the restart every inherited descriptor above 2 is marked
//!   close-on-exec: the restart spawns the new image, which would otherwise
//!   inherit the old image's mount keep-alive descriptor and keep the old image
//!   mounted until the new app quits.
//!
//! Callers: update_state.rs (`install_pending`, Linux). Deps: std, serde_json,
//! libc.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::ffi::{OsStr, OsString};
use std::path::Path;

/// The manifest field of a platform entry that names the oldest glibc.
pub(crate) const MINIMUM_GLIBC_FIELD: &str = "minimumGlibc";

/// The hidden name the new image is written under, without the process number.
fn partial_prefix(image_name: &OsStr) -> OsString {
    let mut prefix = OsString::from(".");
    prefix.push(image_name);
    prefix.push(".update-");
    prefix
}

/// Removes what an install that was stopped half way left beside the image: the
/// partial files of processes that no longer run.
fn remove_abandoned_partials(folder: &Path, prefix: &OsStr) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let owner = name
            .as_encoded_bytes()
            .strip_prefix(prefix.as_encoded_bytes())
            .and_then(|rest| std::str::from_utf8(rest).ok())
            .and_then(|rest| rest.parse::<u32>().ok());
        if owner.is_some_and(|pid| !Path::new("/proc").join(pid.to_string()).exists()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Puts the verified new image in the place of `image`. At every moment the path
/// holds either the whole old image or the whole new one, also when the app or
/// the computer stops during the write. Keeps the old file's permissions. On any
/// error the old image is left as it was and the partial file is removed.
///
/// The caller has verified `bytes`; only the ELF start is checked here, so a
/// wrong kind of file never replaces a program.
#[cfg(unix)]
pub(crate) fn replace_image(image: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind, Write};
    use std::os::unix::fs::OpenOptionsExt;

    if !bytes.starts_with(b"\x7fELF") {
        return Err(Error::new(ErrorKind::InvalidData, "not an AppImage"));
    }
    let old = std::fs::symlink_metadata(image)?;
    let (Some(folder), Some(name)) = (image.parent(), image.file_name()) else {
        return Err(Error::new(ErrorKind::InvalidInput, "not a file path"));
    };
    if !old.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not a plain file"));
    }
    let prefix = partial_prefix(name);
    remove_abandoned_partials(folder, &prefix);
    let mut partial_name = prefix;
    partial_name.push(std::process::id().to_string());
    let partial = folder.join(partial_name);
    let _ = std::fs::remove_file(&partial);
    let written = (|| {
        // `create_new`: never write through a file or link that is already there.
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&partial)?;
        file.write_all(bytes)?;
        file.set_permissions(old.permissions())?;
        file.sync_all()?;
        std::fs::rename(&partial, image)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
        return written;
    }
    // Makes the rename itself durable. The new image is already in place, so a
    // failure here is not a failed install.
    if let Ok(folder) = std::fs::File::open(folder) {
        let _ = folder.sync_all();
    }
    Ok(())
}

/// [`replace_image`] on the file this AppImage was started from.
#[cfg(target_os = "linux")]
pub(crate) fn replace_running_image(bytes: &[u8]) -> std::io::Result<()> {
    let image = std::env::var_os("APPIMAGE")
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "APPIMAGE is not set"))?;
    replace_image(Path::new(&image), bytes)
}

fn version_parts(version: &str) -> Option<Vec<u64>> {
    let parts: Option<Vec<u64>> = version
        .split('.')
        .map(|part| {
            (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
                .then(|| part.parse().ok())
                .flatten()
        })
        .collect();
    parts.filter(|parts| !parts.is_empty() && parts.len() <= 4)
}

/// The oldest glibc the offered AppImage needs, read from the manifest entry of
/// `platform`.
///
/// * `Ok(None)`: no minimum, or this system meets it (or its glibc cannot be
///   read: an absent fact imposes no restriction, as the plugin would install).
/// * `Ok(Some(minimum))`: this system is older; nothing may be downloaded.
/// * `Err(())`: the minimum is present but unreadable; the install stops before
///   any download.
pub(crate) fn glibc_too_old(
    raw_json: &serde_json::Value,
    platform: &str,
    current: Option<&str>,
) -> Result<Option<String>, ()> {
    let Some(minimum) = raw_json
        .get("platforms")
        .and_then(|platforms| platforms.get(platform))
        .and_then(|entry| entry.get(MINIMUM_GLIBC_FIELD))
    else {
        return Ok(None);
    };
    let minimum = minimum.as_str().ok_or(())?;
    let wanted = version_parts(minimum).ok_or(())?;
    let Some(have) = current.and_then(version_parts) else {
        return Ok(None);
    };
    let width = wanted.len().max(have.len());
    let pad = |parts: &[u64]| {
        let mut parts = parts.to_vec();
        parts.resize(width, 0);
        parts
    };
    Ok((pad(&have) < pad(&wanted)).then(|| minimum.to_string()))
}

/// The running C library's version (Linux with glibc); `None` elsewhere.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub(crate) fn running_glibc() -> Option<String> {
    // SAFETY: gnu_get_libc_version takes no arguments and returns a pointer to
    // a NUL-terminated string glibc owns for the life of the process; a null
    // pointer is checked before reading.
    let text = unsafe {
        let pointer = libc::gnu_get_libc_version();
        if pointer.is_null() {
            return None;
        }
        std::ffi::CStr::from_ptr(pointer)
    };
    let version = text.to_str().ok()?.trim();
    (!version.is_empty()).then(|| version.to_owned())
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub(crate) fn running_glibc() -> Option<String> {
    None
}

/// Marks every open descriptor above 2 close-on-exec; returns how many changed.
/// Only stops inheritance at the next exec, so it is safe while other threads
/// still use the descriptors. Call it only right before the restart.
#[cfg(target_os = "linux")]
pub(crate) fn stop_descriptor_inheritance() -> usize {
    let Ok(entries) = std::fs::read_dir("/proc/self/fd") else {
        return 0;
    };
    // Collect first: the listing's own descriptor is open while it is read.
    let fds: Vec<i32> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter(|fd| *fd > 2)
        .collect();
    let mut changed = 0;
    for fd in fds {
        // SAFETY: fcntl with F_GETFD/F_SETFD only reads and sets the
        // close-on-exec flag; a descriptor closed meanwhile fails with EBADF and
        // is skipped, a reused number only loses inheritance (intended).
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags >= 0
                && flags & libc::FD_CLOEXEC == 0
                && libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) == 0
            {
                changed += 1;
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn feed(minimum: serde_json::Value) -> serde_json::Value {
        json!({"platforms": {"linux-x86_64": {"url": "https://x/v1.0.0/a", "signature": "s", "minimumGlibc": minimum}}})
    }

    /// A fresh folder holding an "installed" image with mode 0750.
    #[cfg(unix)]
    fn installed(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("cut-appimage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let image = root.join("ShellX Cut.AppImage");
        std::fs::write(&image, b"\x7fELF old").unwrap();
        std::fs::set_permissions(&image, std::fs::Permissions::from_mode(0o750)).unwrap();
        (root, image)
    }

    #[cfg(unix)]
    fn names(root: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[cfg(unix)]
    #[test]
    fn the_new_image_takes_the_place_of_the_old_one_without_writing_into_it() {
        use std::os::unix::fs::PermissionsExt;
        let (root, image) = installed("replace");
        // A second name for the old file shows whether it was written into.
        let old_file = root.join("old-file");
        std::fs::hard_link(&image, &old_file).unwrap();
        // Left by an install that was stopped (no process has this number).
        std::fs::write(root.join(".ShellX Cut.AppImage.update-4294967294"), b"half").unwrap();
        replace_image(&image, b"\x7fELF new version").unwrap();
        assert_eq!(std::fs::read(&image).unwrap(), b"\x7fELF new version");
        assert_eq!(std::fs::read(&old_file).unwrap(), b"\x7fELF old");
        let mode = std::fs::metadata(&image).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o750);
        assert_eq!(names(&root), ["ShellX Cut.AppImage", "old-file"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_refused_or_failed_replacement_leaves_the_old_image() {
        use std::os::unix::fs::PermissionsExt;
        let (root, image) = installed("refused");
        assert!(replace_image(&image, b"<html>not found</html>").is_err());
        assert!(replace_image(&image, b"").is_err());
        let link = root.join("link.AppImage");
        std::os::unix::fs::symlink(&image, &link).unwrap();
        assert!(replace_image(&link, b"\x7fELF new").is_err());
        std::fs::remove_file(&link).unwrap();
        // Root ignores permission bits, so this case needs an ordinary user.
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } != 0 {
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o555)).unwrap();
            assert!(replace_image(&image, b"\x7fELF new").is_err());
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(std::fs::read(&image).unwrap(), b"\x7fELF old");
        assert_eq!(names(&root), ["ShellX Cut.AppImage"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_older_glibc_refuses_before_download() {
        let release = feed(json!("2.39"));
        assert_eq!(
            glibc_too_old(&release, "linux-x86_64", Some("2.35")),
            Ok(Some("2.39".into()))
        );
        assert_eq!(
            glibc_too_old(&release, "linux-x86_64", Some("2.39")),
            Ok(None)
        );
        assert_eq!(
            glibc_too_old(&release, "linux-x86_64", Some("2.43")),
            Ok(None)
        );
        // 2.4 is older than 2.39: numbers compare as numbers, not text.
        assert_eq!(
            glibc_too_old(&release, "linux-x86_64", Some("2.4")),
            Ok(Some("2.39".into()))
        );
        assert_eq!(glibc_too_old(&release, "linux-x86_64", Some("3")), Ok(None));
    }

    #[test]
    fn no_minimum_or_an_unread_system_imposes_nothing() {
        let without = json!({"platforms": {"linux-x86_64": {"url": "u", "signature": "s"}}});
        assert_eq!(
            glibc_too_old(&without, "linux-x86_64", Some("2.17")),
            Ok(None)
        );
        assert_eq!(
            glibc_too_old(&feed(json!("2.39")), "linux-x86_64", None),
            Ok(None)
        );
        assert_eq!(
            glibc_too_old(&json!({}), "linux-x86_64", Some("2.17")),
            Ok(None)
        );
    }

    #[test]
    fn an_unreadable_minimum_stops_the_install() {
        for minimum in [
            json!(2.39),
            json!(null),
            json!(""),
            json!("2.39a"),
            json!("v2.39"),
        ] {
            assert_eq!(
                glibc_too_old(&feed(minimum.clone()), "linux-x86_64", Some("2.43")),
                Err(()),
                "{minimum}"
            );
        }
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn the_running_glibc_is_read() {
        let version = running_glibc().expect("glibc version");
        assert!(version_parts(&version).is_some(), "{version}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn descriptors_stop_being_inherited() {
        let file = std::fs::File::open("/proc/self/stat").unwrap();
        let fd = std::os::fd::AsRawFd::as_raw_fd(&file);
        // SAFETY: fd is open for the life of `file`; F_SETFD/F_GETFD only touch flags.
        unsafe { libc::fcntl(fd, libc::F_SETFD, 0) };
        stop_descriptor_inheritance();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        assert_ne!(flags & libc::FD_CLOEXEC, 0);
    }
}
