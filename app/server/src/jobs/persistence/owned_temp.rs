//! Installation-bound names for crash-left job record temporaries.

use cut_core::store::BoundedCacheRead;
use sha2::{Digest, Sha256};
use std::io::{self, Write};
use std::path::Path;
#[cfg(not(test))]
use std::sync::{Mutex, OnceLock};
use subtle::ConstantTimeEq;
use tempfile::NamedTempFile;

const KEY_FILE: &str = "job-temporary-key";
const KEY_MAGIC: &[u8] = b"shellx-cut-job-temp-key-v1\0";
const KEY_BYTES: usize = 32;
const KEY_FILE_BYTES: usize = KEY_MAGIC.len() + KEY_BYTES;
const RANDOM_BYTES: usize = 16;
const TAG_BYTES: usize = 16;
const PREFIX: &str = ".cut-job-";
const SUFFIX: &str = ".tmp";

#[derive(Clone)]
pub(crate) enum KeyState {
    Ready([u8; KEY_BYTES]),
    Unavailable(&'static str),
}

pub(crate) fn current_key() -> KeyState {
    key_for_use(false)
}

pub(crate) fn key_for_sweep() -> KeyState {
    key_for_use(true)
}

fn key_for_use(retry_unavailable: bool) -> KeyState {
    #[cfg(test)]
    {
        let _ = retry_unavailable;
        let home = TEST_HOME.with(|slot| slot.borrow().clone());
        load_or_create(home.or_else(crate::userdata::shellx_cut_home))
    }
    #[cfg(not(test))]
    {
        static KEY: OnceLock<Mutex<KeyState>> = OnceLock::new();
        let cell =
            KEY.get_or_init(|| Mutex::new(load_or_create(crate::userdata::shellx_cut_home())));
        let mut state = cell
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if retry_unavailable && matches!(*state, KeyState::Unavailable(_)) {
            *state = load_or_create(crate::userdata::shellx_cut_home());
        }
        state.clone()
    }
}

#[cfg(test)]
thread_local! {
    static TEST_HOME: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn with_test_home<T>(home: &Path, f: impl FnOnce() -> T) -> T {
    TEST_HOME.with(|slot| {
        struct Restore<'a>(
            &'a std::cell::RefCell<Option<std::path::PathBuf>>,
            Option<std::path::PathBuf>,
        );
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.0.replace(self.1.take());
            }
        }
        let _restore = Restore(slot, slot.replace(Some(home.to_path_buf())));
        f()
    })
}

fn load_or_create(home: Option<std::path::PathBuf>) -> KeyState {
    let Some(home) = home else {
        return KeyState::Unavailable("state home is unavailable");
    };
    match key_at(&home) {
        Ok(key) => KeyState::Ready(key),
        Err(reason) => KeyState::Unavailable(reason),
    }
}

fn key_at(home: &Path) -> Result<[u8; KEY_BYTES], &'static str> {
    key_at_with(
        home,
        #[cfg(unix)]
        unsafe {
            libc::geteuid()
        },
        #[cfg(unix)]
        std::fs::File::set_permissions,
    )
}

fn key_at_with(
    home: &Path,
    #[cfg(unix)] effective_uid: u32,
    #[cfg(unix)] set_mode: impl FnOnce(&std::fs::File, std::fs::Permissions) -> io::Result<()>,
) -> Result<[u8; KEY_BYTES], &'static str> {
    match std::fs::symlink_metadata(home) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => return Err("state home is not an ordinary folder"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            crate::userdata::create_private_state_home_at(home)
                .map_err(|_| "state home cannot be created")?;
        }
        Err(_) => return Err("state home cannot be inspected"),
    }
    #[cfg(unix)]
    crate::userdata::secure_existing_state_home_with(home, effective_uid, set_mode)?;
    let path = home.join(KEY_FILE);
    match read_key_after_possible_publish(&path) {
        Ok(Some(key)) => return Ok(key),
        Ok(None) => {}
        Err(reason) => return Err(reason),
    }
    let mut key = [0u8; KEY_BYTES];
    getrandom::fill(&mut key).map_err(|_| "random key could not be made")?;
    let mut temporary = tempfile::Builder::new()
        .prefix(".job-temporary-key-")
        .tempfile_in(home)
        .map_err(|_| "key staging file could not be created")?;
    temporary
        .write_all(KEY_MAGIC)
        .and_then(|_| temporary.write_all(&key))
        .map_err(|_| "key staging file could not be written")?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|_| "key staging file could not be synced")?;
    match temporary.persist_noclobber(&path) {
        Ok(_) => {}
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err("key could not be installed"),
    }
    // Re-read the winning file, including when another engine won the race.
    // A partial or replaced file is never silently repaired.
    match read_key_after_possible_publish(&path) {
        Ok(Some(key)) => Ok(key),
        Ok(None) => Err("key disappeared during creation"),
        Err(reason) => Err(reason),
    }
}

fn read_key_after_possible_publish(path: &Path) -> Result<Option<[u8; KEY_BYTES]>, &'static str> {
    // On systems where no-clobber publication briefly uses two links, a peer
    // can observe that safe intermediate state. Wait for the publisher to
    // remove its staging name; never accept the doubly linked key itself.
    for _ in 0..10 {
        match read_key(path) {
            Err("key is not an ordinary single-link file") => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            result => return result,
        }
    }
    Err("key is not an ordinary single-link file")
}

fn read_key(path: &Path) -> Result<Option<[u8; KEY_BYTES]>, &'static str> {
    match cut_core::store::read_bounded_cache_detailed(path, KEY_FILE_BYTES as u64) {
        Ok(BoundedCacheRead::Bytes(bytes))
            if bytes.len() == KEY_FILE_BYTES && bytes.starts_with(KEY_MAGIC) =>
        {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::symlink_metadata(path)
                    .map_err(|_| "key permissions cannot be inspected")?
                    .permissions()
                    .mode();
                if mode & 0o077 != 0 {
                    return Err("key permissions are too broad");
                }
            }
            let mut key = [0u8; KEY_BYTES];
            key.copy_from_slice(&bytes[KEY_MAGIC.len()..]);
            Ok(Some(key))
        }
        Ok(BoundedCacheRead::Bytes(_)) | Ok(BoundedCacheRead::Oversized) => {
            Err("key has an unrecognized format or size")
        }
        Ok(BoundedCacheRead::Unavailable) => match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            _ => Err("key is not an ordinary single-link file"),
        },
        Err(_) => Err("key cannot be read"),
    }
}

pub(super) fn temporary_in(parent: &Path) -> io::Result<NamedTempFile> {
    match current_key() {
        KeyState::Ready(key) => temporary_with_key(parent, &key),
        KeyState::Unavailable(_) => unverifiable_temporary_in(parent),
    }
}

fn unverifiable_temporary_in(parent: &Path) -> io::Result<NamedTempFile> {
    tempfile::Builder::new()
        .prefix(".cut-job-unowned-")
        .suffix("-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx.tmp")
        .tempfile_in(parent)
}

#[cfg_attr(test, allow(dead_code))]
pub(super) fn temporary_with_key(
    parent: &Path,
    key: &[u8; KEY_BYTES],
) -> io::Result<NamedTempFile> {
    let Some(folder) = folder_identity(parent) else {
        return unverifiable_temporary_in(parent);
    };
    let mut random = [0u8; RANDOM_BYTES];
    getrandom::fill(&mut random)
        .map_err(|_| io::Error::other("job temporary random name unavailable"))?;
    let random_hex = hex::encode(random);
    let tag = tag(key, &folder, &random);
    let name = format!(
        "{PREFIX}{random_hex}-{}.tmp",
        hex::encode(&tag[..TAG_BYTES])
    );
    tempfile::Builder::new()
        .prefix(&name)
        .rand_bytes(0)
        .tempfile_in(parent)
}

pub(super) fn verifies_name(name: &str, folder: Option<&[u8]>, state: &KeyState) -> bool {
    let KeyState::Ready(key) = state else {
        return false;
    };
    let Some(folder) = folder else { return false };
    if name.len() != PREFIX.len() + RANDOM_BYTES * 2 + 1 + TAG_BYTES * 2 + SUFFIX.len() {
        return false;
    }
    let Some(body) = name
        .strip_prefix(PREFIX)
        .and_then(|s| s.strip_suffix(SUFFIX))
    else {
        return false;
    };
    let Some((random_hex, tag_hex)) = body.split_once('-') else {
        return false;
    };
    if !random_hex
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        || !tag_hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return false;
    }
    let Ok(random) = hex::decode(random_hex) else {
        return false;
    };
    let Ok(given) = hex::decode(tag_hex) else {
        return false;
    };
    let expected = tag(key, folder, &random);
    bool::from(expected[..TAG_BYTES].ct_eq(&given))
}

pub(crate) fn folder_identity(dir: &Path) -> Option<Vec<u8>> {
    let canonical = dir.canonicalize().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Some(canonical.as_os_str().as_bytes().to_vec())
    }
    #[cfg(windows)]
    {
        // Preserve case: two directories can differ only by case on a Windows
        // volume. A differently spelled alias may retain a file, which is safe.
        let mut text = canonical.to_str()?.replace('/', "\\");
        if let Some(rest) = text.strip_prefix("\\\\?\\UNC\\") {
            text = format!("\\\\{rest}");
        } else if let Some(rest) = text.strip_prefix("\\\\?\\") {
            text = rest.to_owned();
        }
        while text.ends_with('\\') && text.len() > 3 {
            text.pop();
        }
        Some(text.into_bytes())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = canonical;
        None
    }
}

fn tag(key: &[u8; KEY_BYTES], folder: &[u8], random: &[u8]) -> [u8; 32] {
    installation_tag(key, b"shellx-cut-owned-job-temp-v2\0", folder, random)
}

pub(crate) fn installation_key() -> Option<[u8; KEY_BYTES]> {
    match current_key() {
        KeyState::Ready(key) => Some(key),
        KeyState::Unavailable(_) => None,
    }
}

pub(crate) fn installation_tag(
    key: &[u8; KEY_BYTES],
    domain: &[u8],
    scope: &[u8],
    payload: &[u8],
) -> [u8; 32] {
    // HMAC-SHA-256 with the 32-byte installation key and SHA-256's 64-byte block.
    let mut inner_pad = [0x36u8; 64];
    let mut outer_pad = [0x5cu8; 64];
    for (index, byte) in key.iter().enumerate() {
        inner_pad[index] ^= byte;
        outer_pad[index] ^= byte;
    }
    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(domain);
    inner.update((scope.len() as u64).to_le_bytes());
    inner.update(scope);
    inner.update(payload);
    let inner = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner);
    outer.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_matches_hmac_sha256_vector() {
        let key = [0x0bu8; 32];
        let random = [0x01u8; 16];
        assert_eq!(
            hex::encode(tag(&key, b"/sample/jobs", &random)),
            "85ac9bec6182ebad455cfca2e5487d0b0c272c4c35a081b13599e749b1eff926"
        );
    }

    #[test]
    fn folder_identity_uses_the_canonical_directory() {
        let root = tempfile::tempdir().unwrap();
        let jobs = root.path().join("jobs");
        std::fs::create_dir(&jobs).unwrap();
        assert_eq!(
            folder_identity(&jobs),
            folder_identity(&jobs.join("..").join("jobs"))
        );
    }

    #[test]
    fn concurrent_starts_keep_one_key() {
        let home = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let mut workers = Vec::new();
        for _ in 0..2 {
            let home = home.path().to_path_buf();
            let barrier = barrier.clone();
            workers.push(std::thread::spawn(move || {
                barrier.wait();
                key_at(&home).unwrap()
            }));
        }
        let first = workers.remove(0).join().unwrap();
        let second = workers.remove(0).join().unwrap();
        assert_eq!(first, second);
        assert_eq!(read_key(&home.path().join(KEY_FILE)).unwrap(), Some(first));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(home.path().join(KEY_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn another_users_state_home_is_not_changed_or_used() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let home = tempfile::tempdir().unwrap();
        std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o775)).unwrap();
        let other_uid = std::fs::metadata(home.path())
            .unwrap()
            .uid()
            .wrapping_add(1);
        assert_eq!(
            key_at_with(home.path(), other_uid, |_, _| panic!(
                "foreign folder was changed"
            ))
            .unwrap_err(),
            "state home is shared with another user"
        );
        assert!(!home.path().join(KEY_FILE).exists());
        assert_eq!(
            std::fs::metadata(home.path()).unwrap().permissions().mode() & 0o777,
            0o775
        );
    }

    #[cfg(unix)]
    #[test]
    fn failed_privacy_change_keeps_the_key_off() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o775)).unwrap();
        assert_eq!(
            key_at_with(home.path(), unsafe { libc::geteuid() }, |_, _| {
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            })
            .unwrap_err(),
            "state home permissions cannot be set"
        );
        assert!(!home.path().join(KEY_FILE).exists());
        assert_eq!(
            std::fs::metadata(home.path()).unwrap().permissions().mode() & 0o777,
            0o775
        );
    }
}
