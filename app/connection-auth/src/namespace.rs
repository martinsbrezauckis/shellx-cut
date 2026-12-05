//! Current OS account is enforced by each native store. The profile digest
//! binds credentials to the canonical state-home path, including after a move.
use crate::{StoreError, StoreResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretKind {
    Cli,
    Mcp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StoreNamespace(String);

impl StoreNamespace {
    pub fn production() -> Self {
        Self("shellx-cut-connection-v1".into())
    }

    pub fn from_environment() -> StoreResult<Self> {
        match std::env::var_os("SHELLX_CUT_CONNECTION_TEST_NAMESPACE") {
            None => Ok(Self::production()),
            Some(_) => Err(StoreError::UnsafeProfile),
        }
    }

    pub(crate) fn validate(&self) -> StoreResult<()> {
        if self == &Self::production() {
            return Ok(());
        }
        Err(StoreError::UnsafeProfile)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StoreKey {
    namespace: StoreNamespace,
    account: String,
}

impl StoreKey {
    pub fn new(namespace: StoreNamespace, profile: &str, kind: SecretKind) -> StoreResult<Self> {
        namespace.validate()?;
        if profile.len() != 64
            || !profile
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(StoreError::UnsafeProfile);
        }
        let role = match kind {
            SecretKind::Cli => "cli",
            SecretKind::Mcp => "mcp",
        };
        Ok(Self {
            namespace,
            account: format!("{profile}/{role}"),
        })
    }

    pub(crate) fn validate(&self) -> StoreResult<()> {
        let (profile, role) = self
            .account
            .split_once('/')
            .ok_or(StoreError::UnsafeProfile)?;
        let kind = match role {
            "cli" => SecretKind::Cli,
            "mcp" => SecretKind::Mcp,
            _ => return Err(StoreError::UnsafeProfile),
        };
        Self::new(self.namespace.clone(), profile, kind).map(|_| ())
    }

    pub fn service(&self) -> &str {
        self.namespace.as_str()
    }
    pub fn account(&self) -> &str {
        &self.account
    }
    pub fn is_test(&self) -> bool {
        self.service().starts_with("shellx-cut-connection-test-v1-")
    }
}

pub(crate) fn profile_digest(path: &Path) -> String {
    let mut digest = Sha256::new();
    digest.update(b"shellx-cut-state-home-v1\0");
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        digest.update(path.as_os_str().as_bytes());
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        // canonicalize returns a stable verbatim path; case differences resolve
        // to the same spelling on NTFS before reaching this function.
        for value in path.as_os_str().encode_wide() {
            digest.update(value.to_le_bytes());
        }
    }
    format!("{:x}", digest.finalize())
}
