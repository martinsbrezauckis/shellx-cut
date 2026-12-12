//! An update consent is valid only for the version shown in the native prompt.

use std::future::Future;

#[derive(Clone, Debug)]
pub(crate) enum AttemptFailure<E> {
    Identity,
    Download(E),
    #[cfg(target_os = "linux")]
    System(String),
}

pub(crate) struct VerifiedUpdate<U> {
    pub(crate) update: U,
    pub(crate) bytes: Vec<u8>,
}

impl<U> VerifiedUpdate<U> {
    /// Running work can change during verification or while a Retry dialog is open.
    pub(crate) fn authorize_install(self, may_stop_engine: impl FnOnce() -> bool) -> Option<Self> {
        may_stop_engine().then_some(self)
    }
}

/// A download callback returns bytes only after both trust checks pass.
/// After an identity failure, drop the update and try a fresh offer once.
pub(crate) async fn verified_download_with_retry<U, E, Check, Download>(
    confirmed: &str,
    first: Option<U>,
    version_of: impl Fn(&U) -> &str,
    mut fresh_offer: impl FnMut() -> Check,
    mut download: impl FnMut(U) -> Download,
) -> Result<Option<VerifiedUpdate<U>>, AttemptFailure<E>>
where
    Check: Future<Output = Option<U>>,
    Download: Future<Output = Result<VerifiedUpdate<U>, AttemptFailure<E>>>,
{
    let first = match first {
        Some(update) => Some(update),
        None => fresh_offer()
            .await
            .filter(|update| version_of(update) == confirmed),
    };
    let Some(update) = first else {
        return Ok(None);
    };
    match download(update).await {
        Ok(verified) => return Ok(Some(verified)),
        Err(AttemptFailure::Identity) => {}
        Err(error) => return Err(error),
    }

    let Some(update) = fresh_offer()
        .await
        .filter(|update| version_of(update) == confirmed)
    else {
        return Ok(None);
    };
    match download(update).await {
        Ok(verified) => Ok(Some(verified)),
        // The first download was rejected. If its replacement cannot even be
        // authenticated and downloaded, the same recovery choice is available.
        Err(AttemptFailure::Download(_)) => Err(AttemptFailure::Identity),
        Err(error) => Err(error),
    }
}
