//! Local preparation for independent CLI and MCP credentials. Connection
//! admission belongs to the engine; generation metadata is never a live gate.
use crate::{
    ConnectionPolicy, Profile, ProtectedStore, RandomSource, SecretKind, SecretRecord, StoreError,
    StoreResult,
};
use serde::Serialize;

#[derive(Clone, Copy, Debug)]
pub enum ManagementAction {
    Status,
    Create(SecretKind),
    Rotate(SecretKind),
    Delete(SecretKind),
}

#[derive(Debug, Serialize)]
pub struct ConnectionStatus {
    pub ok: bool,
    pub store: String,
    pub profile: String,
    pub cli_generation: Option<u64>,
    pub mcp_generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<StoreError>,
}

pub struct ConnectionManager<S, R> {
    profile: Profile,
    store: S,
    random: R,
}

impl<S: ProtectedStore, R: RandomSource> ConnectionManager<S, R> {
    pub fn new(profile: Profile, store: S, random: R) -> Self {
        Self {
            profile,
            store,
            random,
        }
    }

    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    fn status_for(
        &self,
        policy: &ConnectionPolicy,
        reason: Option<StoreError>,
    ) -> ConnectionStatus {
        ConnectionStatus {
            ok: true,
            store: self.profile.namespace().as_str().into(),
            profile: self.profile.identity().into(),
            cli_generation: policy.cli_generation,
            mcp_generation: policy.mcp_generation,
            reason,
        }
    }

    /// Metadata only. A generation means an item was last saved; it does not
    /// prove that the store is currently unlocked or any client is connected.
    pub fn status(&self) -> StoreResult<ConnectionStatus> {
        let _lock = self.profile.lock()?;
        match self.profile.load() {
            Ok(policy) => Ok(self.status_for(&policy, None)),
            Err(StoreError::Corrupt) => {
                Ok(self.status_for(&self.profile.empty_policy(), Some(StoreError::Corrupt)))
            }
            Err(error) => Err(error),
        }
    }

    fn generation(policy: &ConnectionPolicy, kind: SecretKind) -> Option<u64> {
        match kind {
            SecretKind::Cli => policy.cli_generation,
            SecretKind::Mcp => policy.mcp_generation,
        }
    }

    fn set_generation(policy: &mut ConnectionPolicy, kind: SecretKind, generation: Option<u64>) {
        match kind {
            SecretKind::Cli => policy.cli_generation = generation,
            SecretKind::Mcp => policy.mcp_generation = generation,
        }
    }

    pub fn manage(&self, action: ManagementAction) -> StoreResult<ConnectionStatus> {
        if matches!(action, ManagementAction::Status) {
            return self.status();
        }
        let kind = match action {
            ManagementAction::Status => unreachable!(),
            ManagementAction::Create(kind)
            | ManagementAction::Rotate(kind)
            | ManagementAction::Delete(kind) => kind,
        };
        let _lock = self.profile.lock()?;
        let mut policy = match self.profile.load() {
            Ok(policy) => policy,
            Err(StoreError::Corrupt) => self.profile.empty_policy(),
            Err(error) => return Err(error),
        };
        let key = self.profile.key(kind)?;
        match action {
            ManagementAction::Status => unreachable!(),
            ManagementAction::Delete(_) => {
                match self.store.delete(&key) {
                    Ok(()) | Err(StoreError::Missing) => {}
                    Err(error) => return Err(error),
                }
                Self::set_generation(&mut policy, kind, None);
            }
            ManagementAction::Create(_) | ManagementAction::Rotate(_) => {
                let existing = match self.store.read(&key) {
                    Ok(record) => Some(record),
                    Err(StoreError::Missing) => None,
                    // Replacement is explicit and confirmed by the native
                    // caller. A malformed record must not strand that action.
                    Err(StoreError::Corrupt) if matches!(action, ManagementAction::Rotate(_)) => {
                        None
                    }
                    Err(error) => return Err(error),
                };
                let record = if matches!(action, ManagementAction::Create(_)) {
                    match existing {
                        Some(record) => record,
                        None => {
                            self.write_new(&key, Self::generation(&policy, kind).unwrap_or(0))?
                        }
                    }
                } else {
                    let generation = existing
                        .as_ref()
                        .map(SecretRecord::generation)
                        .unwrap_or(0)
                        .max(Self::generation(&policy, kind).unwrap_or(0));
                    self.write_new(&key, generation)?
                };
                Self::set_generation(&mut policy, kind, Some(record.generation()));
            }
        }
        self.profile.save(&policy)?;
        Ok(self.status_for(&policy, None))
    }

    fn write_new(&self, key: &crate::StoreKey, previous: u64) -> StoreResult<SecretRecord> {
        let generation = previous.checked_add(1).ok_or(StoreError::Corrupt)?;
        let proposed = SecretRecord::generate(generation, &self.random)?;
        self.store.write(key, &proposed)?;
        // The protected item is the authority. Never report success from a
        // write call alone, and never compare through an unscrubbed encoding.
        let saved = self.store.read(key)?;
        if !saved.matches_record(&proposed) {
            return Err(StoreError::Corrupt);
        }
        Ok(saved)
    }

    /// Read the exact protected item. A missing or corrupt metadata file does
    /// not strand a credential that is still in the system store.
    pub fn load(&self, kind: SecretKind) -> StoreResult<SecretRecord> {
        let _lock = self.profile.lock()?;
        self.store.read(&self.profile.key(kind)?)
    }
}
