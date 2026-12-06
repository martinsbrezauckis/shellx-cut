// ui.* commands and the controls a person would use for the same thing
// (the greying contract (GREYING.md) section 11). When that control is greyed
// on screen, ui.state.controls lists it, and the command is refused with the
// control's own sentence (message and cause) and next step, not a generic
// retry. Only the UI's own view commands are gated here; engine verbs are
// never refused by a UI rule.
//
// Add a pair when you wire the person's control with useControl.

import type { ControlEntry } from '../lib/availability/types'
import type { UiCommandResult } from '../lib/events'
import type { UiObservableState } from './uiControlState'
import { uiSurface, type UiSurfaceAction } from './uiSurfaceRegistry'

type UiCommandError = NonNullable<UiCommandResult['error']>

/** Surfaces that exist only in the Edit or Library workspace: opening them
 * from Record leaves Record (the same move as the greyed Edit / Library tabs). */
export function leavesRecord(action: UiSurfaceAction | undefined): boolean {
  if (!action) return false
  if (action.kind === 'workspace') return action.workspace !== 'record'
  return action.kind === 'focus' || action.kind === 'left' || action.kind === 'find' || action.kind === 'generate'
    || action.kind === 'right' || action.kind === 'review' || action.kind === 'drawer' || action.kind === 'menu'
}

export interface UiCommandControl {
  verb: string
  /** The control's data-cut-action. */
  control: string
  /** Whether this request is what that control would do. */
  applies: (args: Record<string, unknown>, state: Pick<UiObservableState, 'active_workspace'>) => boolean
}

export const UI_COMMAND_CONTROLS: readonly UiCommandControl[] = [
  { verb: 'ui.open', control: 'export-btn', applies: (args) => args.panel === 'export-menu' },
  // Record's Edit tab (topbar/WorkspaceModeTabs.tsx) is greyed while a capture
  // must not be left; ui.open of an Edit or Library surface is the same move.
  {
    verb: 'ui.open',
    control: 'record-back-edit',
    applies: (args, state) => state.active_workspace === 'record' && leavesRecord(uiSurface(typeof args.panel === 'string' ? args.panel : '')?.action),
  },
]

function suggestedAction(entry: ControlEntry): string {
  if (entry.next?.verb) return `call ${entry.next.verb}, then retry`
  if (entry.next?.surface) return `ui.open {panel:'${entry.next.surface}'} first, then retry`
  return entry.state === 'busy'
    ? `wait until ui.state.controls no longer lists '${entry.id}', then retry`
    : `do what the reason says, then retry; ui.state.controls lists '${entry.id}' until then`
}

/** The refusal for a ui.* request whose person-equivalent control is greyed now, or null. */
export function uiCommandGateRefusal(
  verb: string,
  args: Record<string, unknown>,
  state: Pick<UiObservableState, 'active_workspace' | 'controls'>,
): { error: PageRefusal; selector: string } | null {
  for (const pair of UI_COMMAND_CONTROLS) {
    if (pair.verb !== verb || !pair.applies(args, state)) continue
    const entry = (state.controls ?? []).find(candidate => candidate.id === pair.control)
    if (!entry) continue
    return {
      error: { code: 'conflict', message: entry.reason, cause: entry.reason, suggested_action: suggestedAction(entry) },
      selector: `[data-cut-action="${entry.id}"]`,
    }
  }
  return null
}

/** A page-side decline: the same shape as every engine refusal. `message` says what happened, `cause` why (the person's
 * words, a sentence on its own), `suggested_action` what the agent does next. Every `reject` of the ui.* command
 * handlers takes this type, so a decline without a cause or a next step does not compile. */
export type PageRefusal = UiCommandError & { cause: string; suggested_action: string }

export function pageRefusal(code: UiCommandError['code'], message: string, suggestedAction: string, cause: string = message): PageRefusal {
  return { code, message, cause, suggested_action: suggestedAction }
}

/** A request for what is already shown: refused (nothing changed), with a next
 * action that says so instead of the server's generic "retry a valid target". */
export function alreadyApplied(message: string): PageRefusal {
  return pageRefusal('conflict', message, 'nothing to do: the UI already shows this; read ui.state to confirm')
}

const READ_STATE = 'read ui.state to see what the page shows now'

/** Every other page-side decline of a relayed ui.* command, in one place so each carries a message, a cause and a next action. */
export const pageRefusals = {
  playheadInvalid: () => pageRefusal('invalid_args', 'at_ms must be a non-negative safe integer',
    'send at_ms as a whole number of milliseconds, 0 or more, for example ui.playhead {at_ms: 1500}',
    'The playhead position was not a whole number of milliseconds of 0 or more.'),
  playheadNotCommitted: () => pageRefusal('conflict', 'playhead state did not commit before the confirmation deadline',
    `${READ_STATE}; if the playhead is not at the requested time, send ui.playhead again`,
    'The page did not show the new playhead position in time.'),
  selectInvalid: () => pageRefusal('invalid_args', 'clip_ids must be an array of strings',
    'send clip_ids as an array of clip id strings read from project.state, for example ui.select {clip_ids: ["c1"]}',
    'The clip list was not an array of clip ids.'),
  selectMissing: (id: string) => pageRefusal('not_found', `clip '${id}' is not present in the active sequence`,
    'read the clip ids of the active sequence from project.state (project.sequence_switch changes the sequence), then retry with one of them',
    `The clip '${id}' is not in the sequence that is open.`),
  selectNotCommitted: () => pageRefusal('conflict', 'selection state did not commit before the confirmation deadline',
    `${READ_STATE}; if the clips are not selected, send ui.select again`,
    'The page did not show the new selection in time.'),
  keymapNotCommitted: () => pageRefusal('conflict', 'The shortcut change did not appear in time.',
    'Check shortcuts in Settings, then retry.', 'The page did not show the shortcut change in time.'),
  themeInvalid: () => pageRefusal('invalid_args', 'Choose dark or light.', 'Set theme to dark or light.', 'The theme must be dark or light.'),
  themeNotCommitted: () => pageRefusal('conflict', 'The appearance did not update in time.',
    'Check the appearance in Settings, then retry.', 'The page did not show the new appearance in time.'),
  previewInvalid: () => pageRefusal('invalid_args', 'composed must be true or false',
    'send composed as true (the composed picture) or false (the live source), for example ui.preview {composed: true}',
    'The preview mode was not true or false.'),
  previewNotShown: () => pageRefusal('not_found', 'the preview monitor is not shown',
    "ui.open {panel:'preview'} to show the preview monitor, then retry ui.preview",
    'The preview monitor is not on screen, so there is no mode to change.'),
  previewNotCommitted: () => pageRefusal('conflict', 'the preview mode did not commit before the confirmation deadline',
    `${READ_STATE}; if the mode is not the requested one, send ui.preview again`,
    'The page did not show the new preview mode in time.'),
  viewInvalid: () => pageRefusal('invalid_args', 'ui.view needs at least one view setting with a valid value',
    'send one or more of timeline_zoom (a number above 0), preview_sound, guides (off, thirds, safe, both), tools_pinned, tools_collapsed, review_collapsed',
    'The request named no view setting, or a value of the wrong kind.'),
  viewTimelineNotShown: () => pageRefusal('not_found', 'the timeline is not shown',
    "ui.open {panel:'timeline'} to return to the editor, then retry ui.view",
    'The timeline is not on screen, so there is no zoom to change.'),
  viewZoomOutOfRange: (min: number, max: number) => pageRefusal('invalid_args', `timeline_zoom must be from ${min} to ${max}`,
    'read ui.state.timeline for min_zoom and max_zoom, then retry ui.view with a value in that range',
    'The timeline cannot be zoomed that far.'),
  viewPreviewNotShown: () => pageRefusal('not_found', 'the preview monitor is not shown',
    "ui.open {panel:'preview'} to show the preview monitor, then retry ui.view",
    'The preview monitor is not on screen, so its sound and guides cannot change.'),
  viewRailsNotShown: () => pageRefusal('not_found', 'the tool and Review panels are not shown',
    "ui.open {panel:'timeline'} to return to the editor, then retry ui.view",
    'The tool and Review panels belong to the editor, which is not on screen.'),
  viewNotCommitted: () => pageRefusal('conflict', 'the view settings did not change before the confirmation deadline',
    `${READ_STATE}; send ui.view again for any setting that is not as requested`,
    'The page did not show every requested view setting in time.'),
  noteInvalid: () => pageRefusal('invalid_args', 'job_id must name a status note',
    'send job_id from a failed_job entry of ui.state.notices',
    'The request did not name a status note.'),
  noteNotShown: (id: string) => pageRefusal('not_found', `no status note '${id}' is shown`,
    'read ui.state.notices and send the job_id of a failed_job entry; jobs.list still has the job records',
    `The status bar shows no note for '${id}'.`),
  noteNotCommitted: () => pageRefusal('conflict', 'the status note was not removed in time',
    `${READ_STATE}; if the note is still in ui.state.notices, send ui.dismiss_note again`,
    'The page still showed the note at the deadline.'),
  noteDismissFailed: (id: string, reason: 'engine_refused' | 'transport_error' = 'engine_refused') => pageRefusal(
    'conflict',
    `the interrupted status note '${id}' could not be dismissed`,
    'check jobs.interrupted and ui.state.notices, then retry ui.dismiss_note or jobs.interrupted_dismiss',
    reason === 'transport_error'
      ? 'The engine could not be reached to record the dismissal of this interrupted-work notice, so the note stays shown.'
      : 'The engine refused to record the dismissal of this interrupted-work notice, so the note stays shown.',
  ),
  highlightNothingToClear: () => alreadyApplied('there is no active highlight to clear'),
  highlightClearNotCommitted: () => pageRefusal('conflict', 'highlight did not clear before the confirmation deadline',
    `${READ_STATE}; send ui.highlight {clear:true} again if a highlight is still shown`,
    'The page did not remove the highlight in time.'),
  highlightTargetMissing: (selector: string) => pageRefusal('not_found', `highlight target '${selector}' is not visible`,
    'open the surface that holds it with ui.open, or read ui.state for a selector that is on screen, then retry ui.highlight',
    `Nothing matching '${selector}' is on screen.`),
  highlightNotAligned: () => pageRefusal('conflict', 'highlight did not become visibly aligned before the confirmation deadline',
    'scroll the target into view or choose a smaller target (a panel or a control), then retry ui.highlight',
    'The target could not be shown inside the window with a complete ring.'),
  openUnknownSurface: (panel: string) => pageRefusal('not_found', `surface '${panel || '(empty)'}' is not agent-openable`,
    'send panel as one of the surface ids listed in ui.state (open_surface_ids and the surface list), then retry ui.open',
    `There is no surface called '${panel || '(empty)'}' that ui.open can open.`),
  openAlreadyOpen: (panel: string) => alreadyApplied(`surface '${panel}' is already open`),
  openNoOpener: (panel: string) => pageRefusal('not_found', `surface '${panel}' has no available opener`,
    `${READ_STATE}; the surface cannot be opened from the current screen, so open its workspace first`,
    `The surface '${panel}' has no way to open from the screen that is shown now.`),
  openBlocked: (message: string, suggestedAction: string) => pageRefusal('conflict', message, suggestedAction),
  openBodyBlocked: (panel: string, status: string) => pageRefusal('conflict', `surface '${panel}' body is ${status}; use the recovery control to load it`,
    'press the recovery control named in `selector` (ui.highlight shows it), then read ui.state',
    `The body of '${panel}' is ${status}.`),
  openNotConfirmed: (panel: string) => pageRefusal('conflict', `surface '${panel}' was not confirmed in time`,
    `inspect ui.state and verify '${panel}' is not obstructed, then retry ui.open`,
    `The page did not show '${panel}' in time.`),
  voiceoverInvalid: () => pageRefusal('invalid_args', 'voiceover playback request has an invalid correlated identity or range',
    'start the take again with voiceover.start and use the identity and range it returns',
    'The voiceover playback request did not match the take it names.'),
  voiceoverStale: () => pageRefusal('conflict', 'voiceover playback request is stale for the current project revision',
    'read project.state for the current project_revision, then start the take again with voiceover.start',
    'The project changed after the take was reserved.'),
  voiceoverNotOwner: () => pageRefusal('conflict', 'this Preview tab does not own the active voiceover take',
    'send the playback request to the page that started the take (the session in the voiceover.start result), or start the take again',
    'The page that received the request is not the one running the take.'),
  voiceoverTrackGone: (found: boolean) => pageRefusal(found ? 'conflict' : 'not_found', 'voiceover playback target is no longer an unlocked audio track',
    'unlock the audio track with edit.track_lock {track, on:false} or choose another audio track, then start the take again with voiceover.start',
    'The audio track of the take is missing or locked.'),
  voiceoverPlayheadNotCommitted: () => pageRefusal('conflict', 'voiceover playhead did not commit before playback',
    'send ui.playhead to the take start, then start playback again',
    'The playhead did not move to the start of the take in time.'),
  voiceoverNotPlaying: () => pageRefusal('conflict', 'Preview did not begin voiceover playback',
    `${READ_STATE}; open the preview with ui.open {panel:'preview'} and start the take again`,
    'The Preview did not start playing the take.'),
} as const
