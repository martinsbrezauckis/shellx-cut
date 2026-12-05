//! Nonsecret, profile-bound policy. Copying/moving a data folder never transfers
//! its protected credentials to the destination identity.
use crate::{
    files, namespace::profile_digest, SecretKind, StoreError, StoreKey, StoreNamespace, StoreResult,
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::path::{Path, PathBuf};

const SCHEMA: &str = "shellx-cut-connection-policy-v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionPolicy {
    pub schema: String,
    pub profile: String,
    pub cli_generation: Option<u64>,
    pub mcp_generation: Option<u64>,
}

pub struct Profile {
    directory: PathBuf,
    identity: String,
    namespace: StoreNamespace,
}

impl Profile {
    /// Same resolution for shell, engine, local manager and native worker.
    pub fn state_home() -> StoreResult<PathBuf> {
        if let Some(value) = std::env::var_os("SHELLX_CUT_HOME").filter(|value| !value.is_empty()) {
            return Ok(PathBuf::from(value));
        }
        let value = if cfg!(windows) {
            std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
        } else {
            std::env::var_os("HOME")
        };
        value
            .filter(|value| !value.is_empty())
            .map(|value| PathBuf::from(value).join(".shellx-cut"))
            .ok_or(StoreError::UnsafeProfile)
    }

    pub fn open(home: &Path, namespace: StoreNamespace) -> StoreResult<Self> {
        namespace.validate()?;
        if !home.is_absolute() {
            return Err(StoreError::UnsafeProfile);
        }
        // Existing ancestor directories are never chmod'ed by this module.
        // The state home must be genuine and not writable by other accounts;
        // its connection subfolder is always user-only.
        files::ensure_private_home(home)?;
        let canonical = home.canonicalize().map_err(|_| StoreError::UnsafeProfile)?;
        let identity = profile_digest(&canonical);
        let directory = canonical.join("connection-v1");
        files::ensure_private_dir(&directory)?;
        Ok(Self {
            directory,
            identity,
            namespace,
        })
    }

    pub fn identity(&self) -> &str {
        &self.identity
    }
    pub fn namespace(&self) -> &StoreNamespace {
        &self.namespace
    }

    pub fn key(&self, kind: SecretKind) -> StoreResult<StoreKey> {
        StoreKey::new(self.namespace.clone(), &self.identity, kind)
    }

    pub fn empty_policy(&self) -> ConnectionPolicy {
        ConnectionPolicy {
            schema: SCHEMA.into(),
            profile: self.identity.clone(),
            cli_generation: None,
            mcp_generation: None,
        }
    }

    pub fn load(&self) -> StoreResult<ConnectionPolicy> {
        let Some(bytes) = files::read_private(&self.directory.join("policy.json"))? else {
            return Ok(self.empty_policy());
        };
        let policy: ConnectionPolicy =
            serde_json::from_slice(&bytes).map_err(|_| StoreError::Corrupt)?;
        if policy.schema != SCHEMA
            || policy.cli_generation == Some(0)
            || policy.mcp_generation == Some(0)
        {
            return Err(StoreError::Corrupt);
        }
        if policy.profile != self.identity {
            // A copied/moved folder is a fresh identity with fresh credentials.
            return Ok(self.empty_policy());
        }
        Ok(policy)
    }

    pub fn save(&self, policy: &ConnectionPolicy) -> StoreResult<()> {
        if policy.schema != SCHEMA
            || policy.profile != self.identity
            || policy.cli_generation == Some(0)
            || policy.mcp_generation == Some(0)
        {
            return Err(StoreError::Corrupt);
        }
        let bytes = serde_json::to_vec(policy).map_err(|_| StoreError::Corrupt)?;
        files::write_private(&self.directory.join("policy.json"), &bytes)
    }

    pub(crate) fn lock(&self) -> StoreResult<File> {
        let lock = files::open_lock(&self.directory.join("management.lock"))?;
        lock.try_lock_exclusive().map_err(|error| {
            // fs2 reports Windows ERROR_LOCK_VIOLATION as Other, not WouldBlock.
            if error.kind() == std::io::ErrorKind::WouldBlock
                || (cfg!(windows) && error.raw_os_error() == Some(33))
            {
                StoreError::Busy
            } else {
                StoreError::Io
            }
        })?;
        Ok(lock)
    }
}
