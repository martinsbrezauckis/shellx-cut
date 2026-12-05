use super::DurableRequestReceipt;
use cut_core::{error_codes, CutError};
use std::path::Path;

/// Refuse a received response receipt larger than this limit.
const MAX_REQUEST_RECEIPT_BYTES: u64 = 16 * 1024 * 1024;
pub(super) fn read(path: &Path, request_id: &str) -> Result<DurableRequestReceipt, CutError> {
    let bytes = match cut_core::store::read_bounded_cache_retry(path, MAX_REQUEST_RECEIPT_BYTES) {
        Ok(cut_core::store::BoundedCacheRead::Bytes(bytes)) => bytes,
        Ok(cut_core::store::BoundedCacheRead::Oversized) => {
            tracing::warn!(
                request_id,
                kind = "Oversized",
                "Could not read the saved request result"
            );
            return Err(CutError::new(
                error_codes::IO,
                "mutation response receipt is larger than 16 MiB, so it was not read",
                "The saved request result exceeds the size Cut can read.",
            )
            .with_suggested_action(
                "delete the receipt from the project's request-receipts folder, then retry the request with a new request_id",
            ));
        }
        Ok(cut_core::store::BoundedCacheRead::Unavailable) => {
            tracing::warn!(
                request_id,
                kind = "Unavailable",
                "Could not read the saved request result"
            );
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "mutation response receipt is not a plain file",
                "Cut can only read a saved request result from a regular file.",
            )
            .with_suggested_action(
                "delete the receipt from the project's request-receipts folder, then retry the request with a new request_id",
            ));
        }
        Err(error) => {
            tracing::warn!(request_id, kind = ?error.kind(), native_code = ?error.raw_os_error(), "Could not read the saved request result");
            return Err(CutError::new(
                error_codes::IO,
                "mutation response receipt could not be read",
                "Cut could not access the saved request result.",
            ).with_suggested_action("Another program may be using this file. Wait a moment and retry the same request; check access if the problem continues."));
        }
    };
    serde_json::from_slice(&bytes).map_err(|error| {
        tracing::warn!(request_id, kind = ?error.classify(), line = error.line(), column = error.column(), "Could not parse the saved request result");
        CutError::new(
            error_codes::IO,
            "mutation response receipt is corrupt",
            "The saved request result is damaged.",
        )
        .with_suggested_action("inspect the receipt and project journal before retrying")
    })
}
