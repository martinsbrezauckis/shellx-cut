//! Saved takes from the voiceover controls must meet the placement lock.
use super::*;
use cut_core::{error_codes, MutationRequest, ProjectSettings, ProjectStore};
use sha2::{Digest, Sha256};

#[derive(Debug)]
struct SavedCapture {
    saved: VoiceoverArtifact,
    finish_on_status: bool,
}

impl VoiceoverCaptureControl for SavedCapture {
    fn microphone_ready(&self) -> bool {
        true
    }

    fn begin_recording(&mut self) -> Result<(), CutError> {
        Ok(())
    }

    fn stop(&mut self) -> VoiceoverFinalize {
        VoiceoverFinalize::Finished(VoiceoverCaptureOutcome::Saved(self.saved.clone()))
    }

    fn cancel(&mut self) -> VoiceoverFinalize {
        VoiceoverFinalize::Finished(VoiceoverCaptureOutcome::Cancelled)
    }

    fn status(&mut self) -> VoiceoverFinalize {
        if self.finish_on_status {
            VoiceoverFinalize::Finished(VoiceoverCaptureOutcome::Saved(self.saved.clone()))
        } else {
            VoiceoverFinalize::Finalizing
        }
    }
}

fn prepared_owner(
    mode: &str,
) -> (
    tempfile::TempDir,
    ProjectStore,
    VoiceoverTimelineOwner<SavedCapture>,
) {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("sealed-voiceover.wav");
    let bytes = b"sealed voiceover fixture bytes";
    std::fs::write(&source, bytes).unwrap();
    let store =
        ProjectStore::create(root.path(), "voiceover", Some(ProjectSettings::default())).unwrap();
    let revision = store.log.current_revision().unwrap().unwrap();
    let artifact = VoiceoverArtifact {
        path: source,
        sha256: format!("{:x}", Sha256::digest(bytes)),
        bytes: bytes.len() as u64,
        duration_ms: 160,
        sample_rate_hz: 48_000,
        channels: 1,
    };
    let cue = if mode == "observe_playhead" {
        VoiceoverCue::InOut {
            in_ms: 10,
            out_ms: 20,
        }
    } else {
        VoiceoverCue::Playhead { at_ms: 10 }
    };
    let request = VoiceoverTimelineRequest {
        request_id: format!("voiceover-{mode}"),
        expected_revision: revision.clone(),
        audio_track: "a1t".into(),
        cue,
    };
    let actor = Actor::system().with_request(MutationRequest {
        caller: "voiceover-owner-lock-test".into(),
        request_id: request.request_id.clone(),
        fingerprint: "a".repeat(64),
        expected_revision: Some(revision.clone()),
    });
    let mut owner = VoiceoverTimelineOwner::with_countdown(Duration::ZERO);
    owner
        .accept_bound(
            &store.project,
            &revision,
            request,
            SavedCapture {
                saved: artifact,
                finish_on_status: mode == "tick",
            },
            actor,
        )
        .unwrap();
    (root, store, owner)
}

fn finish_from_control(owner: &mut VoiceoverTimelineOwner<SavedCapture>, mode: &str) {
    let status = match mode {
        "stop" => owner.stop().unwrap(),
        "tick" => owner.status().unwrap(),
        "observe_playhead" => {
            assert!(matches!(
                owner.status().unwrap(),
                VoiceoverTimelineStatus::StartProgramPlayback { .. }
            ));
            let take = &owner.active.as_ref().unwrap().take;
            let request_id = take.request_id.clone();
            let fingerprint = fingerprint::for_accepted(take);
            owner
                .playback_started(&request_id, &fingerprint, 0)
                .unwrap();
            owner.observe_program_playhead(20).unwrap()
        }
        _ => panic!("unknown voiceover control"),
    };
    assert!(matches!(
        status,
        VoiceoverTimelineStatus::Finished {
            outcome: VoiceoverCaptureOutcome::Saved(_),
            ..
        }
    ));
}

#[test]
fn saved_voiceover_controls_refuse_locked_placement() {
    for mode in ["stop", "tick", "observe_playhead"] {
        let (_unlocked_root, mut unlocked, mut unlocked_owner) = prepared_owner(mode);
        finish_from_control(&mut unlocked_owner, mode);
        let placed = unlocked_owner.place_materialization(&mut unlocked).unwrap();
        assert!(unlocked
            .project
            .track("a1t")
            .unwrap()
            .clips
            .iter()
            .any(|clip| clip.id() == Some(placed.clip_id.as_str())));

        let (_locked_root, mut locked, mut locked_owner) = prepared_owner(mode);
        locked.project.track_mut("a1t").unwrap().locked = true;
        let before = locked.project.clone();
        finish_from_control(&mut locked_owner, mode);
        let error = locked_owner
            .place_materialization(&mut locked)
            .expect_err("saved voiceover must refuse a locked track");
        assert_eq!(error.code, error_codes::CONFLICT, "{mode}: {error:?}");
        assert!(error.cause.contains("a1t"), "{mode}: {error:?}");
        assert!(
            error
                .suggested_action
                .as_deref()
                .unwrap_or("")
                .contains("edit.track_lock"),
            "{mode}: {error:?}"
        );
        assert_eq!(locked.project, before, "{mode}");
    }
}

#[test]
fn cancel_on_a_locked_track_discards_the_take_without_placement() {
    let (_root, mut store, mut owner) = prepared_owner("cancel");
    store.project.track_mut("a1t").unwrap().locked = true;
    let before = store.project.clone();
    assert!(matches!(
        owner.cancel().unwrap(),
        VoiceoverTimelineStatus::Finished {
            outcome: VoiceoverCaptureOutcome::Cancelled,
            ..
        }
    ));
    assert_eq!(
        owner.place_materialization(&mut store).unwrap_err().code,
        error_codes::CONFLICT
    );
    assert_eq!(store.project, before);
}
