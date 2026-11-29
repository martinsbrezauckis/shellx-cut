//! Atomic project-local response receipts for completed mutation requests.
use cut_core::{error_codes, Actor, CutError, ProjectStore, VerbResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
const SCHEMA: &str = "shellx-cut/mutation-request/1";
#[derive(Debug, Serialize, Deserialize)]
struct DurableRequestReceipt {
    schema: String,
    verb: String,
    request_id: String,
    fingerprint: String,
    project_revision: String,
    response: VerbResult,
}
pub(super) fn replay(
    store: &ProjectStore,
    verb: &str,
    actor: &Actor,
    op_ids: &[String],
) -> Result<VerbResult, CutError> {
    let request = actor.request.as_ref().expect("request actor");
    let path = path(store, actor)?;
    if !path.is_file() {
        return Err(CutError::new(
            error_codes::CONFLICT,
            format!(
                "mutation request '{}' already committed but its response receipt is incomplete",
                request.request_id
            ),
            format!("durable operation ids: {}", op_ids.join(", ")),
        )
        .with_suggested_action(
            "do not retry with a new request_id; inspect the listed ops and refresh project.state",
        ));
    }
    let receipt = read(&path)?;
    validate(&receipt, verb, actor, op_ids)?;
    Ok(receipt.response)
}
/// Zero-operation side effects have separate durable request-id receipts.
pub(super) fn replay_without_ops(
    store: &ProjectStore,
    verb: &str,
    actor: &Actor,
) -> Result<Option<VerbResult>, CutError> {
    let path = path(store, actor)?;
    if !path.is_file() {
        return Ok(None);
    }
    let receipt = read(&path)?;
    validate_without_ops(&receipt, verb, actor)?;
    Ok(Some(receipt.response))
}
pub(super) fn write(
    store: &ProjectStore,
    verb: &str,
    actor: &Actor,
    revision: &str,
    result: &VerbResult,
) -> Result<(), CutError> {
    let request = actor.request.as_ref().expect("controlled request actor");
    let op_ids = store.log.request_ops(actor)?.ok_or_else(|| {
        CutError::new(
            error_codes::CONFLICT,
            "mutation response has no matching durable request operation",
            "the saved project history has no matching request record",
        )
        .with_suggested_action(format!(
            "Check project state before retrying and report request id {}.",
            request.request_id
        ))
    })?;
    if !response_ops_are_prefix(result, &op_ids) {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "mutation response op ids do not match durable request history",
            format!(
                "journal has {}; response has {:?}",
                op_ids.join(", "),
                result.op_ids
            ),
        )
        .with_suggested_action(format!(
            "Check project state before retrying and report request id {}.",
            request.request_id
        )));
    }
    let path = path(store, actor)?;
    if path.is_file() {
        let existing = read(&path)?;
        validate(&existing, verb, actor, &op_ids)?;
        return Ok(());
    }
    let dir = path.parent().expect("receipt path has a parent");
    crate::output_paths::ensure_plain_project_relative_dir(
        &store.dir,
        Path::new("request-receipts"),
    )?;
    let receipt = DurableRequestReceipt {
        schema: SCHEMA.into(),
        verb: verb.into(),
        request_id: request.request_id.clone(),
        fingerprint: request.fingerprint.clone(),
        project_revision: revision.into(),
        response: result.clone(),
    };
    let mut bytes = serde_json::to_vec_pretty(&receipt)?;
    bytes.push(b'\n');
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = dir.join(format!(".request-{}-{nonce}.tmp", std::process::id()));
    let write_result = (|| -> Result<(), CutError> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        crate::output_paths::existing_plain_project_relative_dir(
            &store.dir,
            Path::new("request-receipts"),
        )?;
        std::fs::rename(&tmp, &path)?;
        sync_dir(dir);
        Ok(())
    })();
    if write_result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    write_result
}
pub(super) fn write_without_ops(
    store: &ProjectStore,
    verb: &str,
    actor: &Actor,
    revision: &str,
    result: &VerbResult,
) -> Result<(), CutError> {
    if store.log.request_ops(actor)?.is_some() {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "zero-operation response conflicts with durable request history",
            "this request already has a committed project operation",
        ).with_suggested_action("Keep the same request_id; inspect project.ops and refresh project.state before deciding whether to submit another edit."));
    }
    if result.op_ids.as_ref().is_some_and(|ids| !ids.is_empty()) {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "zero-operation response unexpectedly contains operation ids",
            "the response includes project operation ids despite using the no-operation path",
        ).with_suggested_action("Keep the same request_id; inspect project.ops and project.state for the committed edit before submitting another one."));
    }
    let request = actor.request.as_ref().expect("controlled request actor");
    let path = path(store, actor)?;
    if path.is_file() {
        let existing = read(&path)?;
        validate_without_ops(&existing, verb, actor)?;
        return Ok(());
    }
    let dir = path.parent().expect("receipt path has a parent");
    crate::output_paths::ensure_plain_project_relative_dir(
        &store.dir,
        Path::new("request-receipts"),
    )?;
    let receipt = DurableRequestReceipt {
        schema: SCHEMA.into(),
        verb: verb.into(),
        request_id: request.request_id.clone(),
        fingerprint: request.fingerprint.clone(),
        project_revision: revision.into(),
        response: result.clone(),
    };
    let mut bytes = serde_json::to_vec_pretty(&receipt)?;
    bytes.push(b'\n');
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = dir.join(format!(".request-{}-{nonce}.tmp", std::process::id()));
    let write_result = (|| -> Result<(), CutError> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        crate::output_paths::existing_plain_project_relative_dir(
            &store.dir,
            Path::new("request-receipts"),
        )?;
        std::fs::rename(&tmp, &path)?;
        sync_dir(dir);
        Ok(())
    })();
    if write_result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    write_result
}
fn path(store: &ProjectStore, actor: &Actor) -> Result<PathBuf, CutError> {
    let request = actor.request.as_ref().ok_or_else(|| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "mutation request metadata is missing",
            "the request has no caller and request id",
        )
        .with_suggested_action("Pass the required caller and request_id, then try again.")
    })?;
    let key = serde_json::to_vec(&(request.caller.as_str(), request.request_id.as_str()))?;
    crate::output_paths::existing_plain_project_relative_dir(&store.dir, Path::new(""))?;
    cut_core::store::validate_request_receipt_output_root(&store.dir)?;
    let path = store
        .dir
        .join("request-receipts")
        .join(format!("{:x}.json", Sha256::digest(key)));
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
        Ok(_) => {
            let plain = record_recovery::is_plain_regular_file(&path).map_err(|error| {
                CutError::new(
                    error_codes::IO,
                    "Could not inspect the saved request result",
                    error.to_string(),
                )
                .with_suggested_action(
                    "Check access to the project folder and inspect project state before retrying.",
                )
            })?;
            if !plain {
                return Err(CutError::new(
                    error_codes::INVALID_ARGS,
                    "The saved request result is not a regular file",
                    "the request result is a link or another kind of entry",
                )
                .with_suggested_action(
                    "Keep the project intact and report the request id before retrying.",
                ));
            }
        }
    }
    Ok(path)
}
/// Refuse a received response receipt larger than this limit.
const MAX_REQUEST_RECEIPT_BYTES: u64 = 16 * 1024 * 1024;
fn read(path: &Path) -> Result<DurableRequestReceipt, CutError> {
    let bytes = match cut_core::store::read_bounded_cache_retry(path, MAX_REQUEST_RECEIPT_BYTES) {
        Ok(cut_core::store::BoundedCacheRead::Bytes(bytes)) => bytes,
        Ok(cut_core::store::BoundedCacheRead::Oversized) => {
            return Err(CutError::new(
                error_codes::IO,
                "mutation response receipt is larger than 16 MiB, so it was not read",
                path.display().to_string(),
            )
            .with_suggested_action(
                "delete the receipt from the project's request-receipts folder, then retry the request with a new request_id",
            ))
        }
        Ok(cut_core::store::BoundedCacheRead::Unavailable) => {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "mutation response receipt is not a plain file",
                path.display().to_string(),
            )
            .with_suggested_action(
                "delete the receipt from the project's request-receipts folder, then retry the request with a new request_id",
            ))
        }
        Err(error) => return Err(CutError::new(
            error_codes::IO,
            "mutation response receipt could not be read",
            format!("{}: {error}", path.display()),
        ).with_suggested_action("Another program may be using this file. Wait a moment and retry the same request; check access if the problem continues.")),
    };
    serde_json::from_slice(&bytes).map_err(|error| {
        CutError::new(
            error_codes::IO,
            "mutation response receipt is corrupt",
            format!("{}: {error}", path.display()),
        )
        .with_suggested_action("inspect the receipt and project journal before retrying")
    })
}
fn validate(
    receipt: &DurableRequestReceipt,
    verb: &str,
    actor: &Actor,
    op_ids: &[String],
) -> Result<(), CutError> {
    let request = actor.request.as_ref().expect("request actor");
    if receipt.schema != SCHEMA
        || receipt.verb != verb
        || receipt.request_id != request.request_id
        || receipt.fingerprint != request.fingerprint
        || !response_ops_are_prefix(&receipt.response, op_ids)
        || receipt.response.project_revision.as_deref() != Some(&receipt.project_revision)
    {
        return Err(CutError::new(
            error_codes::CONFLICT,
            format!(
                "mutation request '{}' has an invalid durable receipt",
                request.request_id
            ),
            "the receipt does not match the caller, payload fingerprint, operation ids, or project revision",
        )
        .with_suggested_action("inspect the receipt and project journal before retrying"));
    }
    Ok(())
}
fn validate_without_ops(
    receipt: &DurableRequestReceipt,
    verb: &str,
    actor: &Actor,
) -> Result<(), CutError> {
    let request = actor.request.as_ref().expect("request actor");
    if receipt.schema != SCHEMA
        || receipt.verb != verb
        || receipt.request_id != request.request_id
        || receipt.fingerprint != request.fingerprint
        || receipt
            .response
            .op_ids
            .as_ref()
            .is_some_and(|ids| !ids.is_empty())
        || receipt.response.project_revision.as_deref() != Some(&receipt.project_revision)
    {
        return Err(CutError::new(
            error_codes::CONFLICT,
            format!(
                "mutation request '{}' has an invalid zero-operation receipt",
                request.request_id
            ),
            "the receipt does not match the caller, payload fingerprint, terminal response, or project revision",
        )
        .with_suggested_action("inspect the receipt before retrying this voiceover request"));
    }
    Ok(())
}
fn response_ops_are_prefix(response: &VerbResult, durable: &[String]) -> bool {
    let Some(response_ops) = response.op_ids.as_deref() else {
        return false;
    };
    !response_ops.is_empty()
        && response_ops.len() <= durable.len()
        && durable.starts_with(response_ops)
}
fn sync_dir(dir: &Path) {
    if let Ok(file) = File::open(dir) {
        let _ = file.sync_all();
    }
}
