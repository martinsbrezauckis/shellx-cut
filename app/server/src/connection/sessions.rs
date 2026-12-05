//! Credentials are never actor labels, discovery fields, or serializable data.
use super::denied;
use cut_core::{Actor, ActorKind, CutError};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::sync::watch;

const MAX_SESSIONS: usize = 64;
const CHAT_LIFETIME: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionRole {
    Editor,
    Chat,
}

#[derive(Clone)]
pub(crate) struct Principal {
    pub(crate) id: u64,
    actor: Actor,
    pub(crate) role: SessionRole,
    pub(crate) project_generation: Option<u64>,
    pub(crate) expires: Option<Instant>,
    pub(crate) revoked: watch::Receiver<bool>,
}
impl Principal {
    pub(crate) fn valid(&self, generation: u64) -> bool {
        !*self.revoked.borrow()
            && self.expires.is_none_or(|end| Instant::now() < end)
            && self
                .project_generation
                .is_none_or(|expected| expected == generation)
    }
    pub(crate) fn actor(&self) -> Actor {
        self.actor.clone()
    }
}

struct Session {
    credential: [u8; 32],
    principal: Principal,
    revoke: watch::Sender<bool>,
}
#[derive(Default)]
pub(super) struct Sessions {
    next_id: u64,
    entries: Vec<Session>,
}
#[derive(Clone, Default)]
pub(crate) struct ConnectionSessions {
    inner: Arc<Mutex<Sessions>>,
    project_access: Arc<tokio::sync::RwLock<()>>,
    pub(super) media: Arc<Mutex<Vec<super::media::StoredMedia>>>,
}

/// The broker holds this lease through exactly one provider turn. The token is
/// intentionally not Debug/Serialize; dropping the turn revokes it immediately.
pub(crate) struct SessionLease {
    credential: String,
    id: u64,
    owner: Weak<Mutex<Sessions>>,
}
impl SessionLease {
    pub(crate) fn credential(&self) -> &str {
        &self.credential
    }
    pub(crate) fn revoke(&self) {
        if let Some(owner) = self.owner.upgrade() {
            let mut sessions = owner.lock().unwrap_or_else(|e| e.into_inner());
            sessions.entries.retain(|entry| {
                if entry.principal.id != self.id {
                    return true;
                }
                entry.revoke.send_replace(true);
                false
            });
        }
    }
}
impl Drop for SessionLease {
    fn drop(&mut self) {
        self.revoke();
    }
}

pub(super) fn random_credential() -> Result<[u8; 32], CutError> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)
        .map_err(|_| denied("Cut could not create a private connection."))?;
    Ok(bytes)
}
fn decode(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64 || !value.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0; 32];
    hex::decode_to_slice(value, &mut bytes).ok()?;
    Some(bytes)
}
impl ConnectionSessions {
    pub(crate) async fn hold_project(&self) -> tokio::sync::OwnedRwLockReadGuard<()> {
        self.project_access.clone().read_owned().await
    }
    pub(crate) async fn replace_project(&self) -> tokio::sync::OwnedRwLockWriteGuard<()> {
        self.project_access.clone().write_owned().await
    }
    pub(crate) fn install_editor_session(&self, credential: String) -> Result<(), CutError> {
        let bytes = decode(&credential)
            .ok_or_else(|| denied("Cut received an invalid private launch record."))?;
        let mut sessions = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        // Replacement closes the old window's streams and grants; never retain
        // a second foreground editor through a repeated launch installation.
        sessions.entries.retain(|entry| {
            if entry.principal.role != SessionRole::Editor {
                return true;
            }
            entry.revoke.send_replace(true);
            false
        });
        Self::insert(
            &mut sessions,
            bytes,
            SessionRole::Editor,
            None,
            None,
            Actor {
                kind: ActorKind::Human,
                name: "ui".into(),
                via: "ui".into(),
                request: None,
            },
        )?;
        Ok(())
    }
    pub(crate) fn issue_chat_grant(
        &self,
        generation: u64,
        actor: Actor,
    ) -> Result<SessionLease, CutError> {
        let bytes = random_credential()?;
        let mut sessions = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let id = Self::insert(
            &mut sessions,
            bytes,
            SessionRole::Chat,
            Some(generation),
            Some(Instant::now() + CHAT_LIFETIME),
            actor,
        )?;
        Ok(SessionLease {
            credential: hex::encode(bytes),
            id,
            owner: Arc::downgrade(&self.inner),
        })
    }
    fn insert(
        sessions: &mut Sessions,
        credential: [u8; 32],
        role: SessionRole,
        project_generation: Option<u64>,
        expires: Option<Instant>,
        actor: Actor,
    ) -> Result<u64, CutError> {
        sessions.entries.retain(|entry| {
            if entry
                .principal
                .expires
                .is_none_or(|end| Instant::now() < end)
            {
                return true;
            }
            entry.revoke.send_replace(true);
            false
        });
        if sessions.entries.len() >= MAX_SESSIONS {
            return Err(denied("Too many private Cut connections are active."));
        }
        sessions.next_id = sessions.next_id.checked_add(1).ok_or_else(|| {
            denied("Cut needs to restart before creating another private connection.")
        })?;
        let id = sessions.next_id;
        let (revoke, revoked) = watch::channel(false);
        sessions.entries.push(Session {
            credential,
            principal: Principal {
                id,
                actor,
                role,
                project_generation,
                expires,
                revoked,
            },
            revoke,
        });
        Ok(id)
    }
    pub(crate) fn authenticate(&self, credential: &str, generation: u64) -> Option<Principal> {
        let candidate = decode(credential)?;
        let sessions = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut found = None;
        for entry in &sessions.entries {
            if bool::from(entry.credential.ct_eq(&candidate)) && entry.principal.valid(generation) {
                found = Some(entry.principal.clone());
            }
        }
        found
    }
    pub(crate) fn invalidate_project(&self, generation: u64) {
        let mut sessions = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        sessions.entries.retain(|entry| {
            if entry
                .principal
                .project_generation
                .is_none_or(|g| g == generation)
            {
                return true;
            }
            entry.revoke.send_replace(true);
            false
        });
        self.media
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|entry| {
                if entry.generation == generation {
                    return true;
                }
                entry.revoke.send_replace(true);
                false
            });
    }
}
