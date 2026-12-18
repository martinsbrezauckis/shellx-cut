# ShellX Cut Feature Surface Contract

This public reference describes how supported capabilities are represented to
people and agents. It covers observable product surfaces, not internal
implementation, change-control, packaging, or release procedures.

## Supported exposure taxonomy

Each verb's `ui_exposure` value uses one of these supported categories:

| Exposure | Public meaning | Observable expectation |
| --- | --- | --- |
| `human` | A person can use the capability in the editor. | It has a discoverable UI path, stable `data-cut-*` selectors where automation or assistive tooling needs them, and a matching `ui.open` or `ui.state` inspection route when applicable. |
| `agent_only` | The capability is intentionally callable by an agent without a human editor control. | Its `schema/verbs.json` contract, `skill/shellx-cut/SKILL.md`, and `skill/shellx-cut/reference.md` describe the supported behavior and result. |
| `internal` | The capability is an implementation detail, not an advertised human or agent feature. | Public references do not present it as available functionality. |
| `rig_only` | The capability exists only for a deterministic verification rig or fixture. | Public references do not represent it as product availability. |

Standalone `project.checkpoint` is agent-only. Use the direct REST API or the
`project_checkpoint` MCP tool outside Agent Chat to name a point. Review →
Compare edits reads existing points, including those saved automatically
before recipe runs. Opening Recipes or previewing a plan saves no point.

The agent-only `comment.list` reads comments already shown in the Comments panel.
`library.use` records explicit use telemetry. Adding an item to the project
already updates that count. `screen_record.autoedit` is agent-only as a
standalone call. The recording workflow requests its plan through
`screen_record.stop`.

Live scene switching (`screen_record.scene_activate`) is agent-only. Use the
direct REST API or the `screen_record_scene_activate` MCP tool outside Agent Chat.
Record sets the initial scene before Start and locks the camera switch while
recording. Live camera layout adjustments and the on-video timer
(`screen_record.scene_timer`) remain editor controls.

The agent-only `media.index_status` reads existing visual indexes. Find moment
shows coverage using `media.intelligence_status`. The legacy `media.index` and
`media.search` verbs are internal. Their MCP entries remain for compatibility.
Use `media.intelligence_search` for cited results.

## Observable product expectations

- A callable supported capability has a machine-readable `schema/verbs.json`
  contract and is observable through the documented Debug API or MCP surface.
- A visible human capability has a clear editor route and exposes truthful
  state through `ui.open` and `ui.state` when those surfaces apply. Use
  `ui.screenshot` for visual inspection when a screenshot is the relevant
  observable result. Its notes identify the picture route and any fallback:
  on Windows and Linux the desktop app can use its painted view, while other cases use the page.
  If the window is minimized, hidden, or covered, call `ui.focus_window` to
  restore or bring the desktop window to the front (or use `render.frame` for
  the composed frame); `ui.state.window_visible` and
  `ui.state.window_covered` report the selected window’s visibility.
- Optional capabilities and installables communicate the user outcome,
  readiness/degraded state, one primary next action, and concise requirements;
  implementation details belong in Advanced details.
- A desktop-only UI affordance may be unavailable in a browser. Its visible
  refusal explains that boundary, and any native request remains scoped to the
  registered product identity rather than a caller-supplied filesystem path.
- User-facing behavior is described consistently in the public `README.md`,
  `docs/public/FEATURES.md`, and user manual when those surfaces cover it.
- Agent-facing behavior is available through the installed skill/reference and
  the bundled agent-doc index exposed by `GET /api/agent`.
- For Record, the human view and agent inspection must agree on the exact
  capture ID, current native preview frame or unavailable reason, F9 observed
  scope, active/terminal/unknown Stop state, selected Raw or Polished outcome,
  saved original MP4, optional editable polished clip, camera corner/reset,
  and applied on-video timer. New `data-cut-*` selectors and `ui.state` fields
  should be checked against the implemented view before publication; a mock
  frame, configured shortcut, or source test alone is not installed proof.

On Windows, if the camera cannot start or stops sending picture during a
screen take, Record shows the camera warning while screen and selected sound
continue. Use Stop to save the take and check the camera before the next one.

## Editing a recording

For new polished recordings, select the screen clip in Edit and use the Inspector
Zoom card to select, add or delete zooms and change strength, target, timing or
speed. Redo automatic zooms keeps your own zooms. Update video applies the changes
to the picture; playback keeps the previous zooms until the update finishes.
Earlier polished recordings (0.6.116–0.6.118) stay unchanged on open and can be
turned into editable takes on demand via Zoom -> Make editable
(`screen_record.make_editable`) when their recording files still exist; one Undo
goes back and the original video stays.

A separate camera track is on by default for new polished recordings. Select the
Camera track clip for the Inspector Camera section: corner and center presets,
size, Circle / Rounded / Rectangle, ring, and Back to as recorded. Move it on the
preview; split at both ends and delete a piece to hide it for a stretch. Camera
edits and reset support Undo. Before recording, turn off Edit the camera later (own
track) on the Record page to bake the bubble in instead.
Agents use `screen_record.zoom_list`, the `screen_record.zoom_*` edits and
`screen_record.take_refresh` for zooms; `edit.transform` and
`screen_record.camera_reset{clip}` change the camera.

The live verb registry remains the source of truth for callable behavior:
`GET /api/verbs` from a running Cut server, or `schema/verbs.json` from the
matching source or installed agent-doc bundle.
