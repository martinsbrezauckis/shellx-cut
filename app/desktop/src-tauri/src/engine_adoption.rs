//! Cryptographic proof of ownership before adopting an external Cut engine.
//!
//! `engine.addr` identifies a candidate loopback address and public instance id
//! for `cutd mcp` / `cutd verb`, while `GET /api/agent` publishes `instance` to
//! local callers. The desktop shell must never adopt a responder based on those
//! public fields alone: a missing record or a post-exit port racer replaying the
//! public `instance` could otherwise receive desktop capabilities.
//!
//! `cutd serve` therefore writes a private `engine.adoption` record alongside
//! `engine.addr` containing a per-launch 256-bit secret (`0o600` inside the
//! private state directory on Unix). Before adopting or trusting any external
//! engine, the shell sends a fresh random `challenge` on `GET /api/agent` and
//! verifies the responder's HMAC-SHA256 `adoption_proof` in constant time.

use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Duration;

#[path = "../../../server/src/adoption_acl.rs"]
pub(crate) mod adoption_acl;

const ADOPTION_FILE: &str = "engine.adoption";
const ADOPTION_DOMAIN: &[u8] = b"shellx-cut/engine-adoption/v1\0";
const MAX_RECORD_BYTES: u64 = 8192;

pub(crate) struct AdoptionRecord {
    pub(crate) addr: String,
    pub(crate) upstream: String,
    pub(crate) instance: String,
    pub(crate) secret: [u8; 32],
}

pub(crate) enum AdoptionVerdict {
    Verified { version: String, raw: String },
    Unverified,
    Rejected(String),
}

fn decode_hex_32(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64 || !value.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&a, &b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

pub(crate) fn compute_proof(
    secret: &[u8; 32],
    instance: &str,
    addr: &str,
    challenge: &str,
) -> [u8; 32] {
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for (index, &byte) in secret.iter().enumerate() {
        ipad[index] ^= byte;
        opad[index] ^= byte;
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(ADOPTION_DOMAIN);
    inner.update(instance.as_bytes());
    inner.update([0]);
    inner.update(addr.as_bytes());
    inner.update([0]);
    inner.update(challenge.as_bytes());
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    outer.finalize().into()
}

pub(crate) fn new_challenge() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|_| "could not generate engine adoption challenge".to_string())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn read_private_record_file(path: &Path) -> Option<String> {
    adoption_acl::read_private_file(path, MAX_RECORD_BYTES)
}

pub(crate) fn read_adoption_record(expected_addr: &str) -> Option<AdoptionRecord> {
    let discovery = crate::engine_stop::discovery_path()?;
    let path = discovery.with_file_name(ADOPTION_FILE);
    let text = read_private_record_file(&path)?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    let addr = json.get("addr")?.as_str()?.trim().to_string();
    let instance = json.get("instance")?.as_str()?.trim().to_string();
    let secret_hex = json.get("secret")?.as_str()?.trim();
    if addr != expected_addr || instance.is_empty() {
        return None;
    }
    crate::update_identity::require_same_instance(
        crate::engine_stop::recorded_instance_for(expected_addr).as_deref(),
        Some(&instance),
    )
    .ok()?;
    let upstream = json
        .get("upstream")
        .map_or(Some(addr.as_str()), serde_json::Value::as_str)?
        .to_owned();
    crate::validated_engine_origin(&format!("http://{upstream}/")).ok()?;
    let secret = decode_hex_32(secret_hex)?;
    Some(AdoptionRecord {
        addr,
        upstream,
        instance,
        secret,
    })
}

pub(crate) fn verify_agent_response(
    challenge: &str,
    raw: &str,
    record: &AdoptionRecord,
    shell_version: &str,
) -> AdoptionVerdict {
    let Ok(info) = crate::update_identity::identity_json(raw) else {
        return AdoptionVerdict::Unverified;
    };
    let Some(reported_instance) = info
        .get("instance")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty())
    else {
        return AdoptionVerdict::Unverified;
    };
    if !constant_time_eq(reported_instance.as_bytes(), record.instance.as_bytes()) {
        return AdoptionVerdict::Unverified;
    }
    let Some(proof_hex) = info
        .get("adoption_proof")
        .and_then(serde_json::Value::as_str)
    else {
        return AdoptionVerdict::Unverified;
    };
    let Some(reported_proof) = decode_hex_32(proof_hex) else {
        return AdoptionVerdict::Unverified;
    };
    // Both the startup probe and editor forwarding connect to upstream.
    let expected_proof = compute_proof(
        &record.secret,
        &record.instance,
        &record.upstream,
        challenge,
    );
    if !constant_time_eq(&reported_proof, &expected_proof) {
        return AdoptionVerdict::Unverified;
    }
    // Check version coherence only after cryptographic proof identifies Cut's own engine.
    let engine_version = match crate::update_identity::engine_version_from_http(raw) {
        Ok(version) => version,
        Err(reason) => return AdoptionVerdict::Rejected(reason),
    };
    if let Err(reason) =
        crate::update_identity::require_coherent_versions(shell_version, &engine_version)
    {
        return AdoptionVerdict::Rejected(reason);
    }
    AdoptionVerdict::Verified {
        version: engine_version,
        raw: raw.to_string(),
    }
}

pub(crate) fn verify_external_engine(addr: &str) -> AdoptionVerdict {
    let Some(record) = read_adoption_record(addr) else {
        return AdoptionVerdict::Unverified;
    };
    verify_record(&record)
}

fn verify_record(record: &AdoptionRecord) -> AdoptionVerdict {
    let Ok(challenge) = new_challenge() else {
        return AdoptionVerdict::Unverified;
    };
    let path = format!("/api/agent?challenge={challenge}");
    let Ok(raw) = crate::http_get(&record.upstream, &path, Duration::from_millis(1500)) else {
        return AdoptionVerdict::Unverified;
    };
    verify_agent_response(&challenge, &raw, record, env!("CARGO_PKG_VERSION"))
}

#[cfg(test)]
pub(crate) fn write_test_adoption_record(
    dir: &Path,
    addr: &str,
    instance: &str,
    secret: &[u8; 32],
) {
    let secret_hex: String = secret.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(
        dir.join("engine.addr"),
        format!("{addr}\ninstance={instance}\n"),
    )
    .unwrap();
    let adoption_path = dir.join(ADOPTION_FILE);
    let payload = serde_json::json!({
        "addr": addr,
        "instance": instance,
        "secret": secret_hex,
    })
    .to_string();
    adoption_acl::write_private_file(&adoption_path, payload.as_bytes()).unwrap();
}

#[cfg(test)]
pub(crate) fn test_proof_from_request(
    request_line: &str,
    secret: &[u8; 32],
    instance: &str,
    addr: &str,
) -> Option<String> {
    let target = request_line.split_whitespace().nth(1)?;
    let (_, query) = target.split_once('?')?;
    let challenge = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("challenge="))?;
    let digest = compute_proof(secret, instance, addr, challenge);
    Some(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// Return exactly the key and endpoint used by the final proof. Never look
/// them up again when a page requests assets or opens another connection.
pub(super) fn pin(
    address: &str,
    child: Option<(&crate::engine_port::BoundReport, u32)>,
) -> Result<(String, AdoptionRecord), String> {
    use crate::engine_port::{verify_spawned_child_response, ChildProbe};
    const REFUSED: &str = "Cut could not verify its engine. Close Cut and try again.";
    let record = read_adoption_record(address).ok_or(REFUSED)?;
    if let Some((report, _)) = child {
        if record.upstream != report.addr || record.instance != report.instance {
            return Err(REFUSED.into());
        }
    } else if record.addr != record.upstream {
        return Err(REFUSED.into());
    }
    match verify_record(&record) {
        AdoptionVerdict::Verified { version, raw } => {
            if let Some((report, pid)) = child {
                match verify_spawned_child_response(
                    &raw,
                    pid,
                    &report.instance,
                    env!("CARGO_PKG_VERSION"),
                ) {
                    ChildProbe::Ready(verified) => return Ok((verified, record)),
                    ChildProbe::Rejected(reason) => return Err(reason),
                    ChildProbe::NotYet => return Err(REFUSED.into()),
                }
            }
            if !crate::update_identity::identity_json(&raw)?
                .get("desktop_parent_pid")
                .is_some_and(serde_json::Value::is_null)
            {
                return Err(REFUSED.into());
            }
            Ok((version, record))
        }
        AdoptionVerdict::Rejected(reason) => Err(reason),
        AdoptionVerdict::Unverified if child.is_some() => Err(crate::ENGINE_HANDOVER_BUSY.into()),
        AdoptionVerdict::Unverified => Err(REFUSED.into()),
    }
}
