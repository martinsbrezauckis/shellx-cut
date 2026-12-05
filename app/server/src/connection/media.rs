//! Opaque read-only capabilities for one route, project generation and session.
use super::{denied, Principal, SessionRole};
use axum::extract::Query;
use axum::http::Uri;
use cut_core::CutError;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::sync::watch;

pub(crate) const MEDIA_LIFETIME: Duration = Duration::from_secs(60);
const MAX_HANDLES: usize = 2048;

#[derive(Clone)]
pub(crate) enum MediaResource {
    Proxy(String),
    FrameFile(String),
    Filmstrip(String),
    Export(String),
    ExportFile(HashMap<String, String>),
    Source(String),
    LibraryBlob(String),
    LibraryPoster(HashMap<String, String>),
    Frame(HashMap<String, String>),
    Rehearsal(String),
}
fn decode_path(value: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(value.len());
    let mut source = value.bytes();
    while let Some(byte) = source.next() {
        if byte == b'%' {
            let digits = [source.next()?, source.next()?];
            let text = std::str::from_utf8(&digits).ok()?;
            bytes.push(u8::from_str_radix(text, 16).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    let value = String::from_utf8(bytes).ok()?;
    (!value.chars().any(|c| c.is_control()) && !value.contains('\\')).then_some(value)
}
impl MediaResource {
    pub(crate) fn parse(value: &str) -> Result<Self, CutError> {
        let invalid = || denied("Choose a media resource belonging to this Cut window.");
        if value.len() > 8192
            || !value.starts_with('/')
            || value.starts_with("//")
            || value.contains('#')
        {
            return Err(invalid());
        }
        let uri: Uri = value.parse().map_err(|_| invalid())?;
        if uri.authority().is_some() || uri.scheme().is_some() {
            return Err(invalid());
        }
        let params = || {
            Query::<HashMap<String, String>>::try_from_uri(&uri)
                .map(|p| p.0)
                .map_err(|_| invalid())
        };
        let path = uri.path();
        match path {
            "/api/export-file" => return Ok(Self::ExportFile(params()?)),
            "/api/library-poster" => return Ok(Self::LibraryPoster(params()?)),
            "/api/frame" => return Ok(Self::Frame(params()?)),
            _ => {}
        }
        for (prefix, constructor) in [
            ("/proxies/", Self::Proxy as fn(String) -> Self),
            ("/frames/", Self::FrameFile),
            ("/filmstrip/", Self::Filmstrip),
            ("/api/export/", Self::Export),
            ("/api/source/", Self::Source),
            ("/api/library-blob/", Self::LibraryBlob),
            ("/api/recording-rehearsal/", Self::Rehearsal),
        ] {
            if let Some(tail) = path.strip_prefix(prefix) {
                let decoded = decode_path(tail).ok_or_else(invalid)?;
                if decoded.is_empty()
                    || decoded
                        .split('/')
                        .any(|p| p == "." || p == ".." || p.is_empty())
                    || (prefix != "/api/export/" && decoded.contains('/'))
                {
                    return Err(invalid());
                }
                return Ok(constructor(decoded));
            }
        }
        Err(invalid())
    }
}

#[derive(Clone)]
pub(crate) struct MediaGrant {
    pub(crate) resource: MediaResource,
    pub(crate) principal: Principal,
    pub(crate) revoked: watch::Receiver<bool>,
    pub(crate) generation: u64,
}
pub(super) struct StoredMedia {
    key: [u8; 32],
    expires: Instant,
    pub(super) generation: u64,
    grant: MediaGrant,
    pub(super) revoke: watch::Sender<bool>,
}
impl super::ConnectionSessions {
    pub(crate) fn mint_media(
        &self,
        principal: Principal,
        generation: u64,
        resource: MediaResource,
    ) -> Result<String, CutError> {
        if principal.role != SessionRole::Editor || !principal.valid(generation) {
            return Err(denied("This connection cannot create media links."));
        }
        let key = super::sessions::random_credential()?;
        let mut media = self.media.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        // Expiration prevents new requests. A receiver on an already-open body
        // keeps the revocation sender alive separately, so expiry does not cut
        // an authorized response midway through playback.
        media.retain(|entry| {
            if !entry.grant.principal.valid(generation) || entry.generation != generation {
                entry.revoke.send_replace(true);
                return false;
            }
            entry.expires > now || entry.revoke.receiver_count() > 1
        });
        if media.len() >= MAX_HANDLES {
            return Err(denied(
                "Too many Cut media links are active. Try again shortly.",
            ));
        }
        let (revoke, revoked) = watch::channel(false);
        let grant = MediaGrant {
            resource,
            principal,
            revoked,
            generation,
        };
        media.push(StoredMedia {
            key,
            expires: now + MEDIA_LIFETIME,
            generation,
            grant,
            revoke,
        });
        Ok(format!("/api/media/{}", hex::encode(key)))
    }
    pub(crate) fn resolve_media(&self, key: &str, generation: u64) -> Result<MediaGrant, CutError> {
        let invalid = || denied("This media link has expired. Reload it from the Cut window.");
        if key.len() != 64 {
            return Err(invalid());
        }
        let mut candidate = [0; 32];
        hex::decode_to_slice(key, &mut candidate).map_err(|_| invalid())?;
        let media = self.media.lock().unwrap_or_else(|e| e.into_inner());
        let mut found = None;
        for entry in media.iter() {
            if bool::from(entry.key.ct_eq(&candidate))
                && entry.expires > Instant::now()
                && entry.generation == generation
                && entry.grant.principal.valid(generation)
            {
                found = Some(entry.grant.clone());
            }
        }
        found.ok_or_else(invalid)
    }
}
