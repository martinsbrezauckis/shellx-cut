//! Private policy files, never a secret backend. Platform modules validate
//! ownership and links, create private files, and replace policy atomically.
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub(crate) use unix::{
    ensure_private_dir, ensure_private_home, open_lock, read_private, write_private,
};
#[cfg(windows)]
pub(crate) use windows::{
    ensure_private_dir, ensure_private_home, open_lock, read_private, write_private,
};
