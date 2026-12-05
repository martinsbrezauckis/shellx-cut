//! Exact-item platform operations. Called only by the bounded native worker.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub(crate) use linux::{delete, read, verify_worker_parent, write};
#[cfg(target_os = "macos")]
pub(crate) use macos::verify_worker_parent;
#[cfg(target_os = "macos")]
pub(crate) use macos::{delete, read, write};
#[cfg(windows)]
pub(crate) use windows::verify_worker_parent;
#[cfg(windows)]
pub(crate) use windows::{delete, read, write};
