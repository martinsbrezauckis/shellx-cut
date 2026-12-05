//! One PipeWire input stream. Replacing this owner retires queued native buffers.

use super::{capture_error, packet, system_audio_properties, State, CHANNELS, SAMPLE_RATE};
use crate::pause_audio::AudioSource;
use crate::{PauseGate, RecordingStream};
use pipewire as pw;
use pw::spa;
use pw::spa::param::audio::{AudioFormat, AudioInfoRaw};
use pw::spa::param::ParamType;
use pw::spa::pod::Pod;
use record_core::Result;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

pub(super) struct NativeStream {
    listener: pw::stream::StreamListener<()>,
    stream: pw::stream::StreamRc,
}

impl NativeStream {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn open(
        core: pw::core::CoreRc,
        sink: &str,
        state: Rc<RefCell<State>>,
        error_loop: pw::main_loop::MainLoopWeak,
        capture_started: Instant,
        pause_gate: Option<PauseGate>,
        source: Rc<AudioSource>,
        cycle_time: bool,
        reopened: bool,
    ) -> Result<Self> {
        let properties = system_audio_properties(sink);
        let stream = pw::stream::StreamRc::new(core, "shellx-cut-system-audio", properties)
            .map_err(|error| capture_error("create PipeWire system-audio stream", error))?;
        let state_format = state.clone();
        let state_process = state.clone();
        let format_gate = pause_gate.clone();
        let format_source = source.clone();
        let state_gate = pause_gate.clone();
        let state_source = source.clone();
        let process_gate = pause_gate.clone();
        let process_source = source.clone();
        let listener = stream
            .add_local_listener_with_user_data(())
            .state_changed(move |_, _, old, new| {
                if reopened
                    && (matches!(new, pw::stream::StreamState::Error(_))
                        || (old != pw::stream::StreamState::Unconnected
                            && new == pw::stream::StreamState::Unconnected))
                {
                    if let Some(gate) = state_gate.as_ref() {
                        state_source.fail(gate, RecordingStream::SystemAudio);
                    }
                }
            })
            .param_changed(move |_, _, id, param| {
                let Some(param) = param else { return };
                if id != ParamType::Format.as_raw() {
                    return;
                }
                let mut format = AudioInfoRaw::new();
                if format.parse(param).is_err() {
                    return;
                }
                let mut state = state_format.borrow_mut();
                if format.format() != AudioFormat::S16LE
                    || format.rate() != SAMPLE_RATE
                    || format.channels() != CHANNELS
                {
                    if reopened {
                        if let Some(gate) = format_gate.as_ref() {
                            format_source.fail(gate, RecordingStream::SystemAudio);
                        }
                    } else {
                        packet::set_error(
                            &mut state,
                            format!(
                                "PipeWire negotiated unsupported system-audio format {:?}/{}/{}",
                                format.format(),
                                format.rate(),
                                format.channels()
                            ),
                        );
                    }
                    return;
                }
                state.format = format;
            })
            .process(move |stream, _| {
                let received_at = Instant::now();
                let Some(mut buffer) = packet::AudioBuffer::dequeue(stream) else {
                    return;
                };
                let Ok(mut state) = state_process.try_borrow_mut() else {
                    return;
                };
                if state.error.is_some() || process_source.failed() {
                    return;
                }
                if state.format.format() != AudioFormat::S16LE {
                    if reopened {
                        if let Some(gate) = process_gate.as_ref() {
                            process_source.fail(gate, RecordingStream::SystemAudio);
                        }
                    } else {
                        packet::set_error(
                            &mut state,
                            "PipeWire delivered audio before format negotiation",
                        );
                        if let Some(mainloop) = error_loop.upgrade() {
                            mainloop.quit();
                        }
                    }
                    return;
                }
                let clock = process_gate.as_ref().map(|_| buffer.clock(cycle_time));
                let Some(data) = buffer.data() else {
                    packet::set_error(
                        &mut state,
                        "PipeWire delivered a system-audio buffer without data",
                    );
                    return;
                };
                let chunk = data.chunk();
                let Ok(offset) = usize::try_from(chunk.offset()) else {
                    packet::set_error(&mut state, "PipeWire system-audio buffer offset overflowed");
                    return;
                };
                let Ok(size) = usize::try_from(chunk.size()) else {
                    packet::set_error(&mut state, "PipeWire system-audio buffer size overflowed");
                    return;
                };
                if size == 0 {
                    return;
                }
                let Some(end) = offset.checked_add(size) else {
                    packet::set_error(&mut state, "PipeWire system-audio buffer range overflowed");
                    return;
                };
                let Some(bytes) = data.data().and_then(|data| data.get(offset..end)) else {
                    packet::set_error(&mut state, "PipeWire system-audio payload was not mappable");
                    return;
                };
                if let Err(error) = packet::record_packet_with_pause_gate(
                    &mut state,
                    bytes,
                    capture_started,
                    received_at,
                    process_gate.as_ref(),
                    clock.and_then(|clock| packet::capture_time(stream, clock, size)),
                    Some(&process_source),
                ) {
                    packet::set_error(&mut state, error);
                    if let Some(mainloop) = error_loop.upgrade() {
                        mainloop.quit();
                    }
                }
            })
            .register()
            .map_err(|error| capture_error("register PipeWire system-audio stream", error))?;

        let format = packet::serialize_param(packet::format_param())
            .map_err(|error| capture_error("serialize PipeWire system-audio format", error))?;
        let header = packet::serialize_param(packet::header_param())
            .map_err(|error| capture_error("build PipeWire system-audio format", error))?;
        let mut params = [
            Pod::from_bytes(&format).ok_or_else(|| {
                capture_error("build PipeWire system-audio format", "invalid format pod")
            })?,
            Pod::from_bytes(&header).expect("serialized header pod"),
        ];
        stream
            .connect(
                spa::utils::Direction::Input,
                None,
                pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
                &mut params,
            )
            .map_err(|error| capture_error("connect PipeWire system-audio stream", error))?;
        Ok(Self { listener, stream })
    }

    pub(super) fn disconnect(self) -> Result<()> {
        drop(self.listener);
        self.stream
            .disconnect()
            .map_err(|error| capture_error("disconnect PipeWire system-audio stream", error))
    }
}
