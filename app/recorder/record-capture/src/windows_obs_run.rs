//! Connect a selected OBS input to the same writer and publication path as MF.
use super::super::windows_camera_record::configure_obs_record;
use super::super::windows_obs::Graph;
use super::*;

impl NativeCameraRun {
    pub(super) fn start_obs(
        capture_directory: &Path,
        capture_id: &str,
        screen_origin: Instant,
        run_offset: u32,
        shared: Option<PauseGate>,
        com: CameraComApartment,
        mf: MediaFoundationLease,
    ) -> Result<Self> {
        // Hosts without pause support still need the same sample clock. Never
        // open a supplied gate here: the screen owner controls its boundaries.
        let gate = if let Some(gate) = shared {
            gate
        } else {
            let mut session = crate::PauseStreamCoordinator::new(
                crate::SelectedCaptureStreams::new(false, false, true, false),
                None,
            );
            if !session.start_at(screen_origin).changed() {
                return Err(camera_error(
                    "start OBS camera",
                    "camera clock did not start",
                ));
            }
            session.pause_gate()
        };
        let mut graph = Graph::prepare()?;
        let signals = Arc::new(CaptureSignals::new(screen_origin));
        let prepared = configure_obs_record(
            capture_directory,
            capture_id,
            run_offset,
            (graph.width, graph.height),
            graph.duration,
            gate.clone(),
            signals.clone(),
        )?;
        let start = prepared
            .gated
            .as_ref()
            .ok_or_else(|| camera_error("start OBS camera", "camera writer was not configured"))
            .and_then(|owner| graph.start(owner.record.clone(), signals.clone()))
            .and_then(|()| signals.wait_for_first_preview_frame(FIRST_FRAME_TIMEOUT));
        if let Err(error) = start {
            drop(graph);
            if let Some(owner) = &prepared.gated {
                let _ = owner.record.finalize();
            }
            // SAFETY: DirectShow callbacks are drained. Release all references
            // to the byte stream before the uncommitted stage is discarded.
            let _ = unsafe { prepared.output.Close() };
            drop(prepared.gated);
            drop(prepared.output);
            drop(prepared.writer_stream);
            drop(prepared.stage);
            return Err(error);
        }
        let mut stage = prepared.stage;
        stage.retain_unfinalized();
        Ok(Self {
            obs: Some(graph),
            engine: None,
            events: None,
            samples: None,
            record_samples: None,
            gated: prepared.gated,
            gate: Some(gate),
            last_generation: 0,
            output: Some(prepared.output),
            writer_stream: Some(prepared.writer_stream),
            signals,
            capture_id: capture_id.to_owned(),
            picture_deadline_origin: Instant::now(),
            stage: Some(stage),
            _mf: mf,
            _com: com,
        })
    }
}
