//! Fixed errors: native error payloads and paths must never become diagnostics.
use serde::{Deserialize, Serialize};

pub type StoreResult<T> = Result<T, StoreError>;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreError {
    Missing,
    Locked,
    Denied,
    Unavailable,
    Timeout,
    Corrupt,
    Io,
    Random,
    UnsafeProfile,
    Busy,
}

impl StoreError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Missing => "No connection credential is saved for this data folder.",
            Self::Locked => "The system credential store is locked or needs your consent.",
            Self::Denied => "The system credential store refused access.",
            Self::Unavailable => "The system credential store is unavailable.",
            Self::Timeout => "The system credential store did not answer in time.",
            Self::Corrupt => "The saved connection credential or policy is invalid.",
            Self::Io => "Cut could not save or read the connection state.",
            Self::Random => "Cut could not create a secure random connection credential.",
            Self::UnsafeProfile => "The connection data folder could not be verified as private.",
            Self::Busy => "Another connection management action is running.",
        }
    }

    pub fn suggested_action(self) -> &'static str {
        match self {
            Self::Missing => "Create this connection token locally to save a protected credential.",
            Self::Locked | Self::Denied => "Unlock your system credential store or grant Cut access, then try again.",
            Self::Unavailable | Self::Timeout => "Restore your system credential service, then try again.",
            Self::Corrupt => "Regenerate the affected connection token locally.",
            Self::UnsafeProfile | Self::Io => "Use a private writable Cut data folder owned by your account, then try again.",
            Self::Random => "Restore the operating system random source before creating or regenerating a token.",
            Self::Busy => "Wait for the other local connection action to finish, then try again.",
        }
    }
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(self.message())
    }
}

impl std::error::Error for StoreError {}
