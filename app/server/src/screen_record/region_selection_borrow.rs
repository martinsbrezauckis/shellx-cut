//! Non-consuming reads of pending native area selections.

use super::*;

impl RegionSelectionRegistry {
    /// Numeric adjustment and preview share this read without spending Start
    /// or extending the original deadline.
    pub(crate) fn peek(
        &mut self,
        selection_id: &str,
    ) -> Result<RegionSelectionValue, RegionSelectionConsumeError> {
        self.peek_at(selection_id, Instant::now())
    }

    pub(crate) fn peek_at(
        &mut self,
        selection_id: &str,
        now: Instant,
    ) -> Result<RegionSelectionValue, RegionSelectionConsumeError> {
        if !is_well_formed_token(selection_id) {
            return Err(RegionSelectionConsumeError::MalformedSelectionId);
        }
        self.purge_expired(now);
        if let Some(pending) = self.entries.get(selection_id) {
            return Ok(pending.value.clone());
        }
        match self.retired.get(selection_id).map(|retired| retired.state) {
            Some(RetiredState::Expired) => Err(RegionSelectionConsumeError::ExpiredSelection),
            Some(RetiredState::Consumed) => Err(RegionSelectionConsumeError::ConsumedSelection),
            None => Err(RegionSelectionConsumeError::SelectionNotFound),
        }
    }

    /// Reading the original issue deadline never renews the ticket.
    pub(crate) fn deadline(
        &mut self,
        selection_id: &str,
    ) -> Result<Instant, RegionSelectionConsumeError> {
        if !is_well_formed_token(selection_id) {
            return Err(RegionSelectionConsumeError::MalformedSelectionId);
        }
        self.purge_expired(Instant::now());
        self.entries
            .get(selection_id)
            .map(|pending| pending.expires_at)
            .ok_or(RegionSelectionConsumeError::SelectionNotFound)
    }
}
