//! Validate the single durable journal entry for a resumed take.
use super::*;

impl ParseState {
    pub(super) fn apply_pause_end(
        &mut self,
        at_ms: u64,
        resumed_sequence: Option<u64>,
        resumed_camera_generation: Option<u64>,
        settings_cut: Option<crate::SettingsCut>,
    ) -> Result<(), ManifestError> {
        if self.start.is_none() {
            return Err(ManifestError::Corrupt("pause end without start".into()));
        }
        if self.receipt.is_some() {
            return Err(ManifestError::Corrupt("pause entry after receipt".into()));
        }
        if resumed_camera_generation.is_some_and(|generation| {
            resumed_sequence.is_some()
                || !crate::settings_cut::valid_camera_resume(
                    &self.settings_cuts,
                    settings_cut.as_ref(),
                    generation,
                )
        }) {
            return Err(ManifestError::Corrupt(
                "invalid camera-only reservation".into(),
            ));
        }
        self.pauses = crate::settings_cut::prepare_pause_end(
            &self.pauses,
            &self.settings_cuts,
            at_ms,
            settings_cut.as_ref(),
        )
        .map_err(|error| ManifestError::Corrupt(error.to_string()))?;
        self.settings_cuts.extend(settings_cut);
        if let Some(sequence) = resumed_sequence {
            if self
                .settings_cuts
                .iter()
                .any(|cut| cut.screen_end.is_some())
            {
                return Err(ManifestError::Corrupt(
                    "cannot reserve a retired screen".into(),
                ));
            }
            self.apply(Entry::Open(OpenCheckpoint {
                sequence,
                staging: staging_name(sequence),
                start_ms: at_ms,
            }))?;
        }
        Ok(())
    }
}
