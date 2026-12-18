//! Verify the feed's separately signed version, platform and byte identity.

use std::{io::Write, path::Path};

use base64::Engine as _;
use minisign_verify::PublicKey;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub(crate) const ARTIFACT_IDENTITY_SCHEMA: &str = "shellx-cut/updater-artifact-identity@1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IdentityCheck {
    PlatformUnavailable,
    IdentitiesMissing,
    SchemaInvalid,
    PlatformsMissing,
    RecordMissing,
    VersionInvalid,
    VersionMismatch,
    DigestInvalid,
    DigestMismatch,
    SignatureMissing,
    SignatureParse,
    KeyBase64,
    KeyUtf8,
    KeyParse,
    SignatureVerify,
}

impl IdentityCheck {
    fn field_and_check(self) -> (&'static str, &'static str) {
        match self {
            Self::PlatformUnavailable => ("platform", "unavailable"),
            Self::IdentitiesMissing => ("shellx_cut_artifact_identities", "missing_or_invalid"),
            Self::SchemaInvalid => ("schema", "missing_or_invalid"),
            Self::PlatformsMissing => ("platforms", "missing_or_invalid"),
            Self::RecordMissing => ("platform_record", "missing_or_invalid"),
            Self::VersionInvalid => ("version", "missing_or_invalid"),
            Self::VersionMismatch => ("version", "mismatch"),
            Self::DigestInvalid => ("sha256", "missing_or_invalid"),
            Self::DigestMismatch => ("sha256", "mismatch"),
            Self::SignatureMissing => ("signature", "missing_or_invalid"),
            Self::SignatureParse => ("signature", "parse"),
            Self::KeyBase64 => ("updater_public_key", "base64"),
            Self::KeyUtf8 => ("updater_public_key", "utf8"),
            Self::KeyParse => ("updater_public_key", "parse"),
            Self::SignatureVerify => ("signature", "verify"),
        }
    }
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn updater_artifact_identity_claim<'a>(
    raw_json: &'a Value,
    version: &str,
    platform: &str,
    actual_sha256: &str,
) -> Result<(String, &'a str), IdentityCheck> {
    use IdentityCheck::*;
    let identities = raw_json
        .get("shellx_cut_artifact_identities")
        .and_then(Value::as_object)
        .ok_or(IdentitiesMissing)?;
    if identities.get("schema").and_then(Value::as_str) != Some(ARTIFACT_IDENTITY_SCHEMA) {
        return Err(SchemaInvalid);
    }
    let record = identities
        .get("platforms")
        .and_then(Value::as_object)
        .ok_or(PlatformsMissing)?
        .get(platform)
        .and_then(Value::as_object)
        .ok_or(RecordMissing)?;
    let identity_version = record
        .get("version")
        .and_then(Value::as_str)
        .ok_or(VersionInvalid)?;
    if identity_version != version {
        return Err(VersionMismatch);
    }
    let identity_sha256 = record
        .get("sha256")
        .and_then(Value::as_str)
        .ok_or(DigestInvalid)?;
    if identity_sha256 != actual_sha256 {
        return Err(DigestMismatch);
    }
    let signature = record
        .get("signature")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or(SignatureMissing)?;
    Ok((
        format!("{ARTIFACT_IDENTITY_SCHEMA}\nversion={version}\nplatform={platform}\nsha256={actual_sha256}\n"),
        signature,
    ))
}

fn updater_public_key() -> Result<PublicKey, IdentityCheck> {
    let encoded = crate::updater_key_transition::UPDATER_PUBLIC_KEY;
    let text = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|_| IdentityCheck::KeyBase64)?;
    let text = String::from_utf8(text).map_err(|_| IdentityCheck::KeyUtf8)?;
    PublicKey::decode(&text).map_err(|_| IdentityCheck::KeyParse)
}

/// Tauri has already verified the package signature over these exact bytes.
/// Cut then requires a signature over the canonical version/platform/digest.
pub(crate) fn verify(
    update: &tauri_plugin_updater::Update,
    bytes: &[u8],
) -> Result<(), IdentityCheck> {
    let platform = tauri_plugin_updater::target();
    let actual_sha256 = digest(bytes);
    let result = verify_claim(
        &update.raw_json,
        &update.version,
        platform.as_deref(),
        &actual_sha256,
    );
    if let Err(check) = result {
        write_identity_failure(
            crate::desktop_engine_log_path().as_deref(),
            &update.version,
            platform.as_deref(),
            &update.raw_json,
            Some(&actual_sha256),
            check,
        );
    }
    result
}

fn verify_claim(
    raw_json: &Value,
    version: &str,
    platform: Option<&str>,
    actual_sha256: &str,
) -> Result<(), IdentityCheck> {
    let platform = platform.ok_or(IdentityCheck::PlatformUnavailable)?;
    let (identity, encoded_signature) =
        updater_artifact_identity_claim(raw_json, version, platform, actual_sha256)?;
    let signature = crate::updater_signature::parse_tauri_updater_signature(
        encoded_signature,
        "update artifact identity signature",
    )
    .map_err(|_| IdentityCheck::SignatureParse)?;
    updater_public_key()?
        .verify(identity.as_bytes(), &signature, true)
        .map_err(|_| IdentityCheck::SignatureVerify)
}

pub(crate) fn write_identity_failure(
    path: Option<&Path>,
    version: &str,
    platform: Option<&str>,
    raw_json: &Value,
    actual_sha256: Option<&str>,
    failure: IdentityCheck,
) {
    // Version is the parsed release version, platform comes from the binary,
    // and only a prefix of a well-formed digest may come from the feed record.
    let expected = platform
        .and_then(|key| {
            raw_json["shellx_cut_artifact_identities"]["platforms"][key]["sha256"].as_str()
        })
        .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .map_or_else(
            || "unavailable".into(),
            |value| value[..12].to_ascii_lowercase(),
        );
    let (field, check) = failure.field_and_check();
    let platform = platform.unwrap_or("unavailable");
    let actual = actual_sha256.map_or("unavailable", |hash| &hash[..12]);
    let version: String = version.chars().take(64).collect();
    let line = format!(
        "[shellx-cut] updater: identity rejected version={version} platform={platform} field={field} check={check} expected_sha256={expected} actual_sha256={actual}\n"
    );
    eprint!("{line}");
    if let Some(path) = path {
        let written = crate::open_engine_log_for_append(path)
            .and_then(|mut file| file.write_all(line.as_bytes()));
        if let Err(error) = written {
            eprintln!(
                "[shellx-cut] updater: identity log unavailable ({:?})",
                error.kind()
            );
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn artifact_identity_release(
        advertised_version: &str,
        identity_version: &str,
        platform: &str,
        sha256: &str,
    ) -> serde_json::Value {
        json!({
            "version": advertised_version,
            "shellx_cut_artifact_identities": {
                "schema": ARTIFACT_IDENTITY_SCHEMA,
                "platforms": {
                    platform: {
                        "version": identity_version,
                        "sha256": sha256,
                        "signature": "fixture-signature",
                    }
                }
            }
        })
    }

    #[test]
    fn round_two_identity_log_caps_the_logged_version() {
        let dir = crate::engine_log::test_folder("version");
        let path = dir.join("engine.log");
        let prefix = format!("0.6.206+{}", "x".repeat(56));
        assert_eq!(prefix.len(), 64);
        write_identity_failure(
            Some(&path),
            &format!("{prefix}suffix"),
            Some("darwin-aarch64"),
            &Value::Null,
            Some(&"a".repeat(64)),
            IdentityCheck::RecordMissing,
        );
        let log = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert!(log.contains(&format!("version={prefix} platform=")));
    }

    #[test]
    fn artifact_identity_rejects_an_old_signed_package_advertised_as_newer() {
        // A release writer can reuse old package bytes and their
        // valid package signature under
        // a higher `latest.json` version. The second, signed identity must
        // reject the version mismatch before either native installer runs.
        let bytes = digest(b"officially signed 0.6.105 package bytes");
        let release = artifact_identity_release("0.6.109", "0.6.105", "windows-x86_64", &bytes);
        assert!(matches!(
            updater_artifact_identity_claim(&release, "0.6.109", "windows-x86_64", &bytes),
            Err(IdentityCheck::VersionMismatch)
        ));
    }

    #[test]
    fn artifact_identity_accepts_matching_version_platform_and_bytes() {
        let bytes = digest(b"officially signed 0.6.109 package bytes");
        let release = artifact_identity_release("0.6.109", "0.6.109", "darwin-aarch64", &bytes);
        let (identity, signature) =
            updater_artifact_identity_claim(&release, "0.6.109", "darwin-aarch64", &bytes)
                .expect("matching identity claim");
        assert_eq!(signature, "fixture-signature");
        assert_eq!(
            identity,
            format!(
                "{ARTIFACT_IDENTITY_SCHEMA}\nversion=0.6.109\nplatform=darwin-aarch64\nsha256={bytes}\n",
            )
        );
    }

    #[test]
    fn artifact_identity_rejects_substituted_bytes_even_with_matching_version() {
        let release = artifact_identity_release(
            "0.6.109",
            "0.6.109",
            "windows-x86_64",
            &digest(b"signed bytes"),
        );
        assert!(matches!(
            updater_artifact_identity_claim(
                &release,
                "0.6.109",
                "windows-x86_64",
                &digest(b"substituted bytes"),
            ),
            Err(IdentityCheck::DigestMismatch)
        ));
    }

    #[test]
    fn artifact_identity_uses_the_runtime_updater_public_key() {
        updater_public_key().expect("runtime updater public key must parse as Minisign");
    }
}
