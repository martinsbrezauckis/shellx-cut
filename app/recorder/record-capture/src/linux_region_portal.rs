//! The one Monitor grant used by the Linux Region review and recording phases.

use std::fs::File;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::sync::atomic::AtomicBool;

use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, Session};
use enumflags2::BitFlags;
use record_core::{error_codes, RecordError, Result};

use crate::linux_portal;
use crate::linux_runtime::cap_err;

pub(crate) type PortalGeometry = (Option<(i32, i32)>, Option<(i32, i32)>);
pub(crate) type PortalMonitorSession = (
    Session<Screencast>,
    u32,
    Option<(i32, i32)>,
    Option<(i32, i32)>,
    OwnedFd,
);

pub(crate) fn open_monitor_session(
    runtime: &tokio::runtime::Runtime,
    stop: &AtomicBool,
) -> Result<PortalMonitorSession> {
    runtime.block_on(async {
        let deadline = linux_portal::pre_first_frame_deadline();
        let proxy = linux_portal::await_pre_first_frame(
            "connect Region screen sharing",
            stop,
            deadline,
            async {
                Screencast::new()
                    .await
                    .map_err(|e| portal_error("connect Region portal", e))
            },
        )
        .await?;
        let session = linux_portal::await_pre_first_frame(
            "create Region screen sharing",
            stop,
            deadline,
            async {
                proxy
                    .create_session(Default::default())
                    .await
                    .map_err(|e| portal_error("create Region portal session", e))
            },
        )
        .await?;
        let result: Result<_> = async {
            let cursor_mode =
                if crate::cursor_correlation::session_input_mode().use_pipewire_metadata {
                    CursorMode::Metadata
                } else {
                    CursorMode::Hidden
                };
            let options = SelectSourcesOptions::default()
                .set_cursor_mode(cursor_mode)
                .set_sources(BitFlags::from(SourceType::Monitor))
                .set_multiple(false)
                .set_persist_mode(PersistMode::DoNot);
            linux_portal::await_pre_first_frame("select Region display", stop, deadline, async {
                proxy
                    .select_sources(&session, options)
                    .await
                    .map_err(|e| portal_error("select Region display", e))
            })
            .await?;
            let streams = linux_portal::await_pre_first_frame(
                "grant Region display",
                stop,
                deadline,
                async {
                    let parent = linux_portal::portal_parent_window();
                    proxy
                        .start(&session, parent.as_ref(), Default::default())
                        .await
                        .map_err(|e| portal_error("grant Region display", e))
                },
            )
            .await?
            .response()
            .map_err(linux_portal::portal_response_error)?;
            let stream = match streams.streams() {
                [stream]
                    if stream
                        .source_type()
                        .is_none_or(|kind| kind == SourceType::Monitor) =>
                {
                    stream
                }
                _ => {
                    return Err(unavailable(
                        "Choose exactly one display in the sharing dialog.",
                        "the portal did not identify one Monitor stream",
                    ))
                }
            };
            // The portal's compositor geometry is optional and is never the
            // authority for physical-pixel crop coordinates. X11 needs both
            // values for global input mapping; Wayland uses PipeWire metadata.
            let position = stream.position();
            let logical_size = stream.size().filter(|(w, h)| *w > 0 && *h > 0);
            let remote = linux_portal::await_pre_first_frame(
                "open Region display stream",
                stop,
                deadline,
                async {
                    proxy
                        .open_pipe_wire_remote(&session, Default::default())
                        .await
                        .map_err(|e| portal_error("open Region PipeWire remote", e))
                },
            )
            .await?;
            Ok((stream.pipe_wire_node_id(), position, logical_size, remote))
        }
        .await;
        match result {
            Ok((node, position, logical_size, remote)) => {
                Ok((session, node, position, logical_size, remote))
            }
            Err(error) => {
                linux_portal::close_session(&session).await;
                Err(error)
            }
        }
    })
}

pub(crate) fn new_id_pair() -> Result<(String, String)> {
    let mut random = [0u8; 32];
    File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut random))
        .map_err(|e| cap_err("make Region selection identity", e))?;
    Ok((
        format!("linux-region-monitor-{}", hex(&random[..16])),
        format!("linux-region-geometry-{}", hex(&random[16..])),
    ))
}

pub(crate) fn unavailable(message: &str, cause: &str) -> RecordError {
    RecordError::new(error_codes::CAPTURE, message, cause)
        .with_action("choose the area again in Record, then press Start")
}

fn portal_error(stage: &str, error: ashpd::Error) -> RecordError {
    match error {
        ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled)
        | ashpd::Error::Portal(ashpd::PortalError::Cancelled(_)) => RecordError::new(
            "screen_share_cancelled",
            "The screen sharing question was closed without a choice.",
            format!("Region portal {stage}: user canceled the request"),
        )
        .with_action("Start again and choose a display to share."),
        ashpd::Error::Portal(ashpd::PortalError::NotAllowed(_)) => RecordError::new(
            "screen_share_denied",
            "Screen sharing was denied by the desktop portal.",
            "Screen sharing was denied by the desktop portal.",
        )
        .with_action("Allow screen sharing in the desktop permission dialog, then try again."),
        other => cap_err(stage, other),
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    const CHARS: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        result.push(CHARS[usize::from(byte >> 4)] as char);
        result.push(CHARS[usize::from(byte & 15)] as char);
    }
    result
}
