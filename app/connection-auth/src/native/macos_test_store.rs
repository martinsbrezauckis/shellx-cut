//! Login Keychain selection policy.
use crate::{StoreError, StoreKey, StoreResult};

pub(super) fn require_login_store(key: &StoreKey) -> StoreResult<()> {
    if key.is_test() || std::env::var_os("SHELLX_CUT_CONNECTION_TEST_KEYCHAIN").is_some() {
        return Err(StoreError::UnsafeProfile);
    }
    Ok(())
}
