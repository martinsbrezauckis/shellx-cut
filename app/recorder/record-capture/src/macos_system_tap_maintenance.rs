//! Retire an untimed Core Audio tap off the picture capture thread.

use super::*;
use crate::pause_audio::{AudioRestart, AudioRestartAction, AudioSource};
use crate::RecordingStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

pub(super) struct TapMaintenance {
    stop: Arc<AtomicBool>,
    worker: JoinHandle<()>,
}

impl TapMaintenance {
    pub(super) fn start(
        context: NonNull<c_void>,
        gate: crate::PauseGate,
        source: Arc<AudioSource>,
    ) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = stop.clone();
        // The native context stays owned by SystemAudioTap. Only this worker
        // changes its device, while copy_new touches PCM under the native mutex.
        // SystemAudioTap joins the worker before native Stop destroys context.
        let address = context.as_ptr() as usize;
        let worker = thread::Builder::new()
            .name("cut-system-audio-refresh".into())
            .spawn(move || {
                let mut restart = AudioRestart::default();
                while !stop_worker.load(Ordering::Acquire) {
                    restart.poll(&gate, RecordingStream::SystemAudio, &source, |action| {
                        let context = address as *mut c_void;
                        let status = unsafe {
                            match action {
                                AudioRestartAction::Retire => sxc_sysaudio_retire(context),
                                AudioRestartAction::Reopen => sxc_sysaudio_reopen(context),
                            }
                        };
                        status == 0
                    });
                    thread::sleep(Duration::from_millis(10));
                }
            })
            .ok()?;
        Some(Self { stop, worker })
    }

    pub(super) fn finish(self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.worker.join();
    }
}

impl SystemAudioTap {
    pub(super) fn finish_maintenance(&mut self) {
        if let Some(worker) = self.maintenance.take() {
            worker.finish();
        }
    }

    pub(super) fn retain_gate_if_needed(&mut self, rc: i32) {
        if rc == TEARDOWN_FAILED {
            std::mem::forget(self.pause_gate.take());
        }
    }
}
