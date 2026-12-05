//! Linux credential storage in the session's Secret Service default collection.
//! The caller runs this blocking adapter in a process with a hard deadline; a
//! nonanswering D-Bus service cannot leave an unbounded worker in the engine.

use std::collections::HashMap;

use secret_service::blocking::{Collection, Item, SecretService};
use secret_service::{EncryptionType, Error};
use zeroize::Zeroizing;

use crate::{SecretRecord, StoreError, StoreKey, StoreResult};

/// Private worker mode is usable only by another instance of this native
/// executable. It is not a general token-returning subprocess interface.
pub(crate) fn verify_worker_parent(_key: &StoreKey) -> StoreResult<()> {
    use std::os::unix::fs::MetadataExt;
    let parent = unsafe { libc::getppid() };
    if parent <= 1 {
        return Err(StoreError::Denied);
    }
    let own = std::fs::metadata("/proc/self/exe").map_err(|_| StoreError::Denied)?;
    let other = std::fs::metadata(format!("/proc/{parent}/exe")).map_err(|_| StoreError::Denied)?;
    if own.dev() != other.dev() || own.ino() != other.ino() || unsafe { libc::getppid() } != parent
    {
        return Err(StoreError::Denied);
    }
    Ok(())
}

const CONTENT_TYPE: &str = "application/octet-stream";

fn map_error(error: Error) -> StoreError {
    match error {
        Error::Locked => StoreError::Locked,
        Error::Prompt => StoreError::Denied,
        Error::PromptDisconnected => StoreError::Unavailable,
        Error::Unavailable => StoreError::Unavailable,
        Error::Crypto(_) | Error::Zvariant(_) => StoreError::Corrupt,
        Error::NoResult => StoreError::Missing,
        Error::Zbus(error) => map_bus_error(&error.to_string()),
        Error::ZbusFdo(error) => map_bus_error(&error.to_string()),
        _ => StoreError::Io,
    }
}

fn map_connect_error(error: Error) -> StoreError {
    match map_error(error) {
        StoreError::Io | StoreError::Missing => StoreError::Unavailable,
        other => other,
    }
}

// D-Bus error text is used only for classification. It is never returned,
// logged, or passed to a UI because a provider may include sensitive context.
fn map_bus_error(message: &str) -> StoreError {
    if message.contains("IsLocked") || message.contains("InteractiveAuthorizationRequired") {
        StoreError::Locked
    } else if message.contains("UnknownObject") || message.contains("NoSuchObject") {
        StoreError::Missing
    } else if message.contains("AccessDenied")
        || message.contains("PermissionDenied")
        || message.contains("NotAuthorized")
    {
        StoreError::Denied
    } else if message.contains("NoReply") || message.contains("TimedOut") {
        StoreError::Timeout
    } else if message.contains("ServiceUnknown")
        || message.contains("NameHasNoOwner")
        || message.contains("Disconnected")
    {
        StoreError::Unavailable
    } else {
        StoreError::Io
    }
}

fn attributes(key: &StoreKey) -> HashMap<&str, &str> {
    HashMap::from([("service", key.service()), ("account", key.account())])
}

fn default_collection<'a>(service: &'a SecretService<'_>) -> StoreResult<Collection<'a>> {
    // Never use the session collection: it does not persist across exit.
    let collection = service
        .get_default_collection()
        .map_err(|error| match error {
            Error::NoResult => StoreError::Unavailable,
            other => map_error(other),
        })?;
    if collection.collection_path.as_str().ends_with("/session") {
        return Err(StoreError::Unavailable);
    }
    if collection.is_locked().map_err(map_error)? {
        return Err(StoreError::Locked);
    }
    Ok(collection)
}

fn unique_item<'a>(
    collection: &'a Collection<'_>,
    key: &StoreKey,
) -> StoreResult<Option<Item<'a>>> {
    let mut items = collection
        .search_items(attributes(key))
        .map_err(map_error)?;
    if items.len() > 1 {
        return Err(StoreError::Corrupt);
    }
    let Some(item) = items.pop() else {
        return Ok(None);
    };
    if item.is_locked().map_err(map_error)? {
        return Err(StoreError::Locked);
    }
    // Secret Service attribute search is a subset match. Do not trust a
    // provider's search result without confirming the two scoped attributes.
    let found = item.get_attributes().map_err(map_error)?;
    if found.get("service").map(String::as_str) != Some(key.service())
        || found.get("account").map(String::as_str) != Some(key.account())
    {
        return Err(StoreError::Corrupt);
    }
    Ok(Some(item))
}

pub(crate) fn read(key: &StoreKey) -> StoreResult<SecretRecord> {
    let service = SecretService::connect(EncryptionType::Dh).map_err(map_connect_error)?;
    let collection = default_collection(&service)?;
    let item = unique_item(&collection, key)?.ok_or(StoreError::Missing)?;
    let bytes = Zeroizing::new(item.get_secret().map_err(map_error)?);
    SecretRecord::decode(&bytes)
}

pub(crate) fn write(key: &StoreKey, record: &SecretRecord) -> StoreResult<()> {
    let service = SecretService::connect(EncryptionType::Dh).map_err(map_connect_error)?;
    let collection = default_collection(&service)?;
    let existing = unique_item(&collection, key)?;
    let bytes = Zeroizing::new(record.encode());
    if let Some(item) = existing {
        item.set_secret(&bytes, CONTENT_TYPE).map_err(map_error)?;
    } else {
        // A missing item is created only after the parent has explicitly
        // requested token creation. Replacing an unobserved duplicate is forbidden.
        collection
            .create_item(
                "ShellX Cut connection",
                attributes(key),
                &bytes,
                false,
                CONTENT_TYPE,
            )
            .map_err(map_error)?;
    }
    // The store is authoritative. A call returning success without the new
    // bytes being readable must never be reported as a successful rotation.
    let saved = unique_item(&collection, key)?.ok_or(StoreError::Io)?;
    let persisted = Zeroizing::new(saved.get_secret().map_err(map_error)?);
    if *persisted != *bytes {
        return Err(StoreError::Io);
    }
    Ok(())
}

pub(crate) fn delete(key: &StoreKey) -> StoreResult<()> {
    let service = SecretService::connect(EncryptionType::Dh).map_err(map_connect_error)?;
    let collection = default_collection(&service)?;
    let item = unique_item(&collection, key)?.ok_or(StoreError::Missing)?;
    item.delete().map_err(map_error)?;
    if unique_item(&collection, key)?.is_some() {
        return Err(StoreError::Io);
    }
    Ok(())
}
