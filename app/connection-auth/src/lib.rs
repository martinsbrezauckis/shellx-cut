//! OS-protected connection credentials. No listener or admission policy lives here.
//! Native calls run in a killable worker, never on a UI/event thread. Metadata is
//! intentionally serializable; secret values intentionally are not.
mod error;
mod files;
mod manager;
mod namespace;
mod native;
mod policy;
mod secret;
mod worker;

pub use error::{StoreError, StoreResult};
pub use manager::{ConnectionManager, ConnectionStatus, ManagementAction};
pub use namespace::{SecretKind, StoreKey, StoreNamespace};
pub use policy::{ConnectionPolicy, Profile};
pub use secret::{RandomSource, SecretRecord, SystemRandom};
pub use worker::{
    run_worker_if_requested, NativeStore, ProtectedStore, StartProcess, WORKER_ARGUMENT,
};
