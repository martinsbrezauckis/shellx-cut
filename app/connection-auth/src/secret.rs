//! A single versioned protected record makes token rotation one store write.
use crate::{StoreError, StoreResult};
use zeroize::Zeroizing;

pub trait RandomSource {
    fn fill(&self, bytes: &mut [u8]) -> StoreResult<()>;
}

pub struct SystemRandom;

impl RandomSource for SystemRandom {
    fn fill(&self, bytes: &mut [u8]) -> StoreResult<()> {
        getrandom::fill(bytes).map_err(|_| StoreError::Random)
    }
}

pub struct SecretRecord {
    generation: u64,
    value: Zeroizing<[u8; 32]>,
}

impl SecretRecord {
    pub fn generate(generation: u64, random: &impl RandomSource) -> StoreResult<Self> {
        if generation == 0 {
            return Err(StoreError::Corrupt);
        }
        let mut value = Zeroizing::new([0; 32]);
        random.fill(value.as_mut())?;
        Ok(Self { generation, value })
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn matches_record(&self, other: &Self) -> bool {
        use subtle::ConstantTimeEq;
        self.generation == other.generation
            && bool::from(self.value.as_ref().ct_eq(other.value.as_ref()))
    }

    /// Only native connector/attachment code may consume this value. Never
    /// serialize it into an envelope, environment, argument, setting or log.
    pub fn with_bytes<T>(&self, consume: impl FnOnce(&[u8; 32]) -> T) -> T {
        consume(&self.value)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(41);
        bytes.push(1);
        bytes.extend_from_slice(&self.generation.to_le_bytes());
        bytes.extend_from_slice(self.value.as_ref());
        bytes
    }

    pub fn decode(bytes: &[u8]) -> StoreResult<Self> {
        if bytes.len() != 41 || bytes[0] != 1 {
            return Err(StoreError::Corrupt);
        }
        let generation =
            u64::from_le_bytes(bytes[1..9].try_into().map_err(|_| StoreError::Corrupt)?);
        if generation == 0 {
            return Err(StoreError::Corrupt);
        }
        let mut value = Zeroizing::new([0; 32]);
        value.copy_from_slice(&bytes[9..]);
        Ok(Self { generation, value })
    }
}

impl std::fmt::Debug for SecretRecord {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("SecretRecord")
            .field("generation", &self.generation)
            .field("value", &"[REDACTED]")
            .finish()
    }
}
