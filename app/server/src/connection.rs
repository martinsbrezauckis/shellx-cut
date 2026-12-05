//! Private, process-local editor and contained Chat authority. External CLI/MCP
//! admission belongs to the later connection piece; no store is accessed here.
mod admission;
mod media;
mod sessions;
pub(crate) mod websocket;

pub(crate) use admission::{authorize_verb, private_admission, refusal};
pub(crate) use media::{MediaGrant, MediaResource};
pub(crate) use sessions::{ConnectionSessions, Principal, SessionLease, SessionRole};

pub(crate) fn denied(message: &str) -> cut_core::CutError {
    cut_core::CutError::new(
        "forbidden",
        message,
        "The private connection is missing, expired or is not allowed to perform this operation.",
    )
    .with_suggested_action(
        "Reconnect the Cut window or start a new Agent Chat turn, then try again.",
    )
}
