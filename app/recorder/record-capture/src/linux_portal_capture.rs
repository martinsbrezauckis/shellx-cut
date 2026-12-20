//! Portal grant for an ordinary display take or one reviewed Region stream.

use crate::linux_runtime::cap_err;
use crate::linux_token::{read_token, write_token};
use crate::{cursor_correlation, linux_portal, CaptureRegion, LinuxRegionCaptureGrant};
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, Session};
use enumflags2::BitFlags;
use record_core::Result;
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(test)]
pub(crate) static FAIL_NEXT_DISPLAY_REOPEN: AtomicBool = AtomicBool::new(false);

enum SessionOwner {
    Display(Session<Screencast>),
    Region(LinuxRegionCaptureGrant),
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinuxResumePortalKind {
    Display,
    Window,
}

/// A separate, person-approved portal session waiting for one Resume generation.
pub struct LinuxPortalCaptureGrant {
    portal: Option<CapturePortal>,
    kind: LinuxResumePortalKind,
}

impl LinuxPortalCaptureGrant {
    pub fn kind(&self) -> LinuxResumePortalKind {
        self.kind
    }

    pub(crate) fn take_portal(&mut self) -> Option<CapturePortal> {
        self.portal.take()
    }
}

pub(crate) struct CapturePortal {
    pub node: u32,
    pub width: u32,
    pub height: u32,
    /// GNOME may deliver a selected window inside display-sized PipeWire caps.
    pub window_source: bool,
    pub cursor_geometry: Option<cursor_correlation::PortalCursorGeometry>,
    remote: Option<OwnedFd>,
    owner: SessionOwner,
}

impl CapturePortal {
    pub(crate) fn source_serial(&self) -> Option<u64> {
        match &self.owner {
            SessionOwner::Region(grant) => Some(grant.source_serial()),
            SessionOwner::Display(_) | SessionOwner::Closed => None,
        }
    }

    pub(crate) fn region_validity(&self) -> Option<crate::LinuxRegionValidity> {
        match &self.owner {
            SessionOwner::Region(grant) => Some(grant.validity()),
            SessionOwner::Display(_) | SessionOwner::Closed => None,
        }
    }
    pub(crate) fn take_remote(&mut self) -> Option<OwnedFd> {
        self.remote.take()
    }
    pub(crate) async fn reopen_remote(&self, stop: &AtomicBool) -> Result<OwnedFd> {
        match &self.owner {
            SessionOwner::Region(grant) => grant.reopen_remote(stop).await,
            SessionOwner::Display(session) => {
                #[cfg(test)]
                if FAIL_NEXT_DISPLAY_REOPEN.swap(false, Ordering::AcqRel) {
                    return Err(cap_err(
                        "reopen display stream",
                        "test forced a closed portal session",
                    ));
                }
                let proxy = Screencast::new()
                    .await
                    .map_err(|e| cap_err("connect ScreenCast portal", e))?;
                linux_portal::await_pre_first_frame(
                    "reopen display stream",
                    stop,
                    linux_portal::pre_first_frame_deadline(),
                    async {
                        proxy
                            .open_pipe_wire_remote(session, Default::default())
                            .await
                            .map_err(|e| cap_err("reopen pipewire remote", e))
                    },
                )
                .await
            }
            SessionOwner::Closed => Err(cap_err(
                "reopen shared display",
                "The portal session has ended. Choose another source.",
            )),
        }
    }
    pub(crate) async fn close(&mut self) {
        close_owner(std::mem::replace(&mut self.owner, SessionOwner::Closed)).await;
    }
}

async fn close_owner(owner: SessionOwner) {
    match owner {
        SessionOwner::Region(mut grant) => grant.close().await,
        SessionOwner::Display(session) => linux_portal::close_session(&session).await,
        SessionOwner::Closed => {}
    }
}

impl Drop for CapturePortal {
    fn drop(&mut self) {
        let owner = std::mem::replace(&mut self.owner, SessionOwner::Closed);
        if let Ok(runtime) = crate::linux_runtime::shared_runtime() {
            runtime.spawn(close_owner(owner));
        }
    }
}

/// Acquire a new display or window only from an explicit paused source choice.
/// This grant has no restore token and cannot be reopened after its owner drops.
pub async fn choose_linux_resume_portal_source(
    kind: LinuxResumePortalKind,
    stop: &AtomicBool,
) -> Result<LinuxPortalCaptureGrant> {
    let deadline = linux_portal::pre_first_frame_deadline();
    let proxy = linux_portal::await_pre_first_frame(
        "connect paused ScreenCast picker",
        stop,
        deadline,
        async {
            Screencast::new()
                .await
                .map_err(|error| cap_err("connect paused ScreenCast picker", error))
        },
    )
    .await?;
    let session = linux_portal::await_pre_first_frame(
        "create paused ScreenCast session",
        stop,
        deadline,
        async {
            proxy
                .create_session(Default::default())
                .await
                .map_err(|error| cap_err("create paused ScreenCast session", error))
        },
    )
    .await?;
    let result: Result<(u32, u32, u32, Option<cursor_correlation::PortalCursorGeometry>, OwnedFd)> = async {
        let requested = match kind {
            LinuxResumePortalKind::Display => SourceType::Monitor,
            LinuxResumePortalKind::Window => SourceType::Window,
        };
        let options = SelectSourcesOptions::default()
            .set_cursor_mode(CursorMode::Metadata)
            .set_sources(BitFlags::from(requested))
            .set_multiple(false);
        linux_portal::await_pre_first_frame(
            "choose paused portal source",
            stop,
            deadline,
            async {
                proxy
                    .select_sources(&session, options)
                    .await
                    .map_err(|error| cap_err("choose paused portal source", error))
            },
        )
        .await?;
        let streams = linux_portal::await_pre_first_frame(
            "confirm paused portal source",
            stop,
            deadline,
            async {
                let parent = linux_portal::portal_parent_window();
                proxy
                    .start(&session, parent.as_ref(), Default::default())
                    .await
                    .map_err(|error| cap_err("confirm paused portal source", error))
            },
        )
        .await?
        .response()
        .map_err(linux_portal::portal_response_error)?;
        let selected = streams
            .streams()
            .first()
            .ok_or_else(|| cap_err("paused portal source", "The sharing picker granted no screen."))?;
        if selected.source_type() != Some(requested) {
            return Err(cap_err(
                "paused portal source",
                "The sharing picker granted a different source type. Choose the requested source again.",
            ));
        }
        let node = selected.pipe_wire_node_id();
        let (width, height) = selected
            .size()
            .map(|(width, height)| (width.max(0) as u32, height.max(0) as u32))
            .unwrap_or_default();
        let cursor_geometry = cursor_correlation::PortalCursorGeometry::from_portal(
            selected.position(),
            selected.size(),
        );
        let remote = linux_portal::await_pre_first_frame(
            "open paused PipeWire source",
            stop,
            deadline,
            async {
                proxy
                    .open_pipe_wire_remote(&session, Default::default())
                    .await
                    .map_err(|error| cap_err("open paused PipeWire source", error))
            },
        )
        .await?;
        Ok((node, width, height, cursor_geometry, remote))
    }
    .await;
    if stop.load(Ordering::Acquire) {
        linux_portal::close_session(&session).await;
        return Err(cap_err(
            "choose paused portal source",
            "This recording is ending. The new shared source was released.",
        ));
    }
    match result {
        Ok((node, width, height, cursor_geometry, remote)) => Ok(LinuxPortalCaptureGrant {
            portal: Some(CapturePortal {
                node,
                width,
                height,
                window_source: kind == LinuxResumePortalKind::Window,
                cursor_geometry,
                remote: Some(remote),
                owner: SessionOwner::Display(session),
            }),
            kind,
        }),
        Err(error) => {
            linux_portal::close_session(&session).await;
            Err(error)
        }
    }
}

pub(crate) async fn open(
    region: Option<CaptureRegion>,
    grant: Option<LinuxRegionCaptureGrant>,
    stop_async: &AtomicBool,
    wayland_pw: bool,
) -> Result<CapturePortal> {
    if let Some(region) = region {
        crate::linux_region::validate_region(region)?;
        let mut grant = grant.ok_or_else(|| {
            crate::linux_region::region_error(
                "No current shared display belongs to this area. Choose it again before Start.",
            )
        })?;
        let (_, _, _, _, width, height) = region.native_parts();
        grant.validate_stream_size((width, height))?;
        let remote = match grant.take_initial_remote() {
            Some(remote) => remote,
            None => grant.reopen_remote(stop_async).await?,
        };
        grant.validate_stream_size((width, height))?;
        let (position, logical_size) = grant.portal_geometry();
        return Ok(CapturePortal {
            node: grant.node(),
            width,
            height,
            window_source: false,
            cursor_geometry: cursor_correlation::PortalCursorGeometry::from_portal(
                position,
                logical_size,
            ),
            remote: Some(remote),
            owner: SessionOwner::Region(grant),
        });
    }
    if grant.is_some() {
        return Err(crate::linux_region::region_error(
            "A shared area needs its exact rectangle.",
        ));
    }
    let portal_deadline = linux_portal::pre_first_frame_deadline();
    let proxy = linux_portal::await_pre_first_frame(
        "connect ScreenCast portal",
        stop_async,
        portal_deadline,
        async {
            Screencast::new()
                .await
                .map_err(|e| cap_err("connect ScreenCast portal", e))
        },
    )
    .await?;
    let session = linux_portal::await_pre_first_frame(
        "create portal session",
        stop_async,
        portal_deadline,
        async {
            proxy
                .create_session(Default::default())
                .await
                .map_err(|e| cap_err("create portal session", e))
        },
    )
    .await?;

    let mut opts = SelectSourcesOptions::default()
        // Wayland-pw needs the cursor as METADATA; the gst path hides it (we
        // re-render a synthetic cursor) and reads position from rdevin/evdev.
        .set_cursor_mode(if wayland_pw {
            CursorMode::Metadata
        } else {
            CursorMode::Hidden
        })
        .set_sources(BitFlags::from(SourceType::Monitor))
        .set_multiple(false)
        // ExplicitlyRevoked (NOT Application): captures are short-lived, and
        // PersistMode::Application scopes the grant to the *running application's*
        // lifetime — so it lapses when the capture/app exits and the cached restore
        // token is re-prompted on the next run. ExplicitlyRevoked keeps the grant
        // (and token) valid until the user revokes screen sharing in desktop settings,
        // which is what makes
        // unattended / agent-driven re-captures skip the consent dialog. The first
        // capture still prompts once to mint the durable token.
        .set_persist_mode(PersistMode::ExplicitlyRevoked);
    if let Some(tok) = read_token() {
        // set_restore_token copies internally, so the borrow need only last the call.
        opts = opts.set_restore_token(tok.as_str());
    }
    if let Err(error) = linux_portal::await_pre_first_frame(
        "select portal sources",
        stop_async,
        portal_deadline,
        async {
            proxy
                .select_sources(&session, opts)
                .await
                .map_err(|e| cap_err("select portal sources", e))
        },
    )
    .await
    {
        linux_portal::close_session(&session).await;
        return Err(error);
    }

    let streams = match linux_portal::await_pre_first_frame(
        "start portal cast (consent)",
        stop_async,
        portal_deadline,
        async {
            let parent_window = linux_portal::portal_parent_window();
            proxy
                .start(&session, parent_window.as_ref(), Default::default())
                .await
                .map_err(|e| cap_err("start portal cast (consent)", e))
        },
    )
    .await
    {
        Ok(request) => match request
            .response()
            .map_err(linux_portal::portal_response_error)
        {
            Ok(streams) => streams,
            Err(error) => {
                linux_portal::close_session(&session).await;
                return Err(error);
            }
        },
        Err(error) => {
            linux_portal::close_session(&session).await;
            return Err(error);
        }
    };
    let sv = streams.streams();
    let stream = sv
        .first()
        .ok_or_else(|| cap_err("portal granted no streams", "empty stream list"))?;
    let node = stream.pipe_wire_node_id();
    let (width, height) = stream
        .size()
        .map(|(w, h)| (w.max(0) as u32, h.max(0) as u32))
        .unwrap_or((1920, 1080));
    let cursor_geometry =
        cursor_correlation::PortalCursorGeometry::from_portal(stream.position(), stream.size());
    if let Some(tok) = streams.restore_token() {
        write_token(tok);
    }
    let pw_fd = match linux_portal::await_pre_first_frame(
        "open PipeWire stream",
        stop_async,
        portal_deadline,
        async {
            proxy
                .open_pipe_wire_remote(&session, Default::default())
                .await
                .map_err(|e| cap_err("open pipewire remote", e))
        },
    )
    .await
    {
        Ok(fd) => fd,
        Err(error) => {
            linux_portal::close_session(&session).await;
            return Err(error);
        }
    };

    Ok(CapturePortal {
        node,
        width,
        height,
        window_source: false,
        cursor_geometry,
        remote: Some(pw_fd),
        owner: SessionOwner::Display(session),
    })
}
