//! One in-progress native picker, owned by the existing selection registry.
//! The claim stays until Select or Abort; it has no browser or durable form.

use super::{registry, RegionSelectionRegistry};

const CLAIM_PREFIX: &str = "region_picker_";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PickerClaimError {
    Busy,
    Invalid,
    Stale,
}

impl RegionSelectionRegistry {
    fn open_picker(&mut self, id: &str, generation: u64) -> Result<(), PickerClaimError> {
        if !valid_claim(id) || generation == 0 {
            return Err(PickerClaimError::Invalid);
        }
        if self.picker_claim.is_some() {
            return Err(PickerClaimError::Busy);
        }
        if generation <= self.picker_generation_highwater {
            return Err(PickerClaimError::Stale);
        }
        self.picker_generation_highwater = generation;
        self.picker_claim = Some((id.to_owned(), generation));
        Ok(())
    }

    fn close_picker(&mut self, id: &str, generation: u64) -> bool {
        if self
            .picker_claim
            .as_ref()
            .is_some_and(|active| active.0 == id && active.1 == generation)
        {
            self.picker_claim = None;
            true
        } else {
            false
        }
    }

    fn picker_is_open(&self) -> bool {
        self.picker_claim.is_some()
    }

    fn abort_picker(&mut self, id: &str, generation: u64) -> Result<(), PickerClaimError> {
        if !valid_claim(id) || generation == 0 {
            return Err(PickerClaimError::Invalid);
        }
        if self.picker_claim.is_some() {
            return self
                .close_picker(id, generation)
                .then_some(())
                .ok_or(PickerClaimError::Busy);
        }
        // Abort may arrive before a delayed Begin. That Begin must never open
        // an invisible picker claim after cleanup has already succeeded.
        self.picker_generation_highwater = self.picker_generation_highwater.max(generation);
        Ok(())
    }
}

pub(crate) fn open(id: &str, generation: u64) -> Result<(), PickerClaimError> {
    registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .open_picker(id, generation)
}

pub(crate) fn close(id: &str, generation: u64) -> bool {
    registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .close_picker(id, generation)
}

pub(crate) fn is_open() -> bool {
    registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .picker_is_open()
}

pub(crate) fn abort(id: &str, generation: u64) -> Result<(), PickerClaimError> {
    registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .abort_picker(id, generation)
}

fn valid_claim(value: &str) -> bool {
    value
        .strip_prefix(CLAIM_PREFIX)
        .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
}
