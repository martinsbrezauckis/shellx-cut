import type { MutableRefObject } from 'react'
import type { DismissStatusNoteResult } from '../topbar/useTopbarJobs'
import type { UiObservableState } from './uiControlState'
import { waitForCommittedState } from './uiCommandCommit'
import { alreadyApplied, pageRefusals, type PageRefusal } from './uiCommandGate'

type Answer = (requested: Record<string, unknown>, state: UiObservableState) => void
type Reject = (requested: Record<string, unknown>, error: PageRefusal) => void

const GUIDES = ['off', 'thirds', 'safe', 'both']
const SWITCHES = ['preview_sound', 'tools_pinned', 'tools_collapsed', 'review_collapsed']
const SETTINGS = ['timeline_zoom', 'guides', ...SWITCHES]

const sameZoom = (left: number, right: number) => Math.abs(left - right) < 1e-9

/** What ui.state shows now for one ui.view setting. */
function shown(state: UiObservableState, name: string): unknown {
  switch (name) {
    case 'timeline_zoom': return state.timeline?.zoom
    case 'preview_sound': return state.preview?.sound
    case 'guides': return state.preview?.guides
    case 'tools_pinned': return state.right.pinned
    case 'tools_collapsed': return state.right.collapsed
    default: return state.right.review_collapsed
  }
}

const matches = (state: UiObservableState, requested: Record<string, unknown>) =>
  Object.entries(requested).every(([name, value]) => name === 'timeline_zoom'
    ? typeof state.timeline?.zoom === 'number' && sameZoom(state.timeline.zoom, value as number)
    : shown(state, name) === value)

/** The refusal for settings that cannot be applied from this screen, or null.
 * Checked before anything changes, so a request is applied whole or not at all. */
function unavailable(state: UiObservableState, requested: Record<string, unknown>): PageRefusal | null {
  const editing = state.active_workspace === 'edit'
  const zoom = requested.timeline_zoom
  if (typeof zoom === 'number') {
    const timeline = state.timeline
    if (!editing || !timeline) return pageRefusals.viewTimelineNotShown()
    if (!sameZoom(zoom, timeline.zoom) && (zoom < timeline.min_zoom || zoom > timeline.max_zoom)) {
      return pageRefusals.viewZoomOutOfRange(timeline.min_zoom, timeline.max_zoom)
    }
  }
  if (('preview_sound' in requested || 'guides' in requested) && !state.preview?.mode) return pageRefusals.viewPreviewNotShown()
  if (!editing && Object.keys(requested).some((name) => name.startsWith('tools_') || name === 'review_collapsed')) {
    return pageRefusals.viewRailsNotShown()
  }
  return null
}

/** ui.view: the view settings a person changes with the timeline zoom buttons,
 * the preview's Audio and Framing guides buttons and the tool rail's pin, close
 * and Review collapse buttons. The owning component applies each one; the
 * answer waits for a later ui-state revision that reports all of them. Full
 * screen is not here: it stays the person's own control. */
export async function handleViewCommand({
  args, before, stateRef, answer, reject,
}: {
  args: Record<string, unknown>
  before: UiObservableState
  stateRef: MutableRefObject<UiObservableState>
  answer: Answer
  reject: Reject
}): Promise<void> {
  const requested = Object.fromEntries(
    SETTINGS.filter((name) => args[name] !== undefined).map((name) => [name, args[name]]),
  )
  const zoom = requested.timeline_zoom
  const valid = Object.keys(requested).length > 0
    && (zoom === undefined || (typeof zoom === 'number' && Number.isFinite(zoom) && zoom > 0))
    && (requested.guides === undefined || GUIDES.includes(requested.guides as string))
    && SWITCHES.every((name) => requested[name] === undefined || typeof requested[name] === 'boolean')
  if (!valid) {
    reject({}, pageRefusals.viewInvalid())
    return
  }
  const refusal = unavailable(before, requested)
  if (refusal) {
    reject(requested, refusal)
    return
  }
  if (matches(before, requested)) {
    reject(requested, alreadyApplied('the view settings are already as requested'))
    return
  }
  if (typeof zoom === 'number') {
    document.dispatchEvent(new CustomEvent('cut:set-timeline-zoom', { detail: { zoom } }))
  }
  document.dispatchEvent(new CustomEvent('cut:set-preview-view', {
    detail: { sound: requested.preview_sound, guides: requested.guides },
  }))
  document.dispatchEvent(new CustomEvent('cut:set-tool-layout', {
    detail: {
      pinned: requested.tools_pinned,
      collapsed: requested.tools_collapsed,
      reviewCollapsed: requested.review_collapsed,
    },
  }))
  const state = await waitForCommittedState(stateRef, before.state_revision, (current) => matches(current, requested))
  if (state) answer(requested, state)
  else reject(requested, pageRefusals.viewNotCommitted())
}

const showsNote = (state: UiObservableState, jobId: string) =>
  state.notices.some((notice) => notice.kind === 'failed_job' && notice.job_id === jobId)

/** ui.dismiss_note: the Dismiss button of one status note that ui.state.notices
 * lists now. Only the note goes; the job record stays in jobs.list. */
export async function handleDismissNoteCommand({
  args, before, stateRef, dismiss, answer, reject,
}: {
  args: Record<string, unknown>
  before: UiObservableState
  stateRef: MutableRefObject<UiObservableState>
  dismiss: (jobId: string) => DismissStatusNoteResult | Promise<DismissStatusNoteResult | void> | void
  answer: Answer
  reject: Reject
}): Promise<void> {
  const jobId = args.job_id
  if (typeof jobId !== 'string' || !jobId) {
    reject({}, pageRefusals.noteInvalid())
    return
  }
  const requested = { job_id: jobId }
  if (!showsNote(before, jobId)) {
    reject(requested, pageRefusals.noteNotShown(jobId))
    return
  }
  const outcome = await dismiss(jobId)
  if (outcome && !outcome.ok) {
    reject(requested, pageRefusals.noteDismissFailed(jobId, outcome.kind))
    return
  }
  const state = await waitForCommittedState(stateRef, before.state_revision, (current) => !showsNote(current, jobId))
  if (state) answer(requested, state)
  else reject(requested, pageRefusals.noteNotCommitted())
}
