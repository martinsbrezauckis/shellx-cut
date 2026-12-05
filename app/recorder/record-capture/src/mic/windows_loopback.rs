#[cfg(windows)]
mod activation;
#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod keepalive;

#[cfg(windows)]
pub use capture::{
    capture_system_loopback, capture_system_loopback_with_level,
    capture_system_loopback_with_pause_gate,
};
