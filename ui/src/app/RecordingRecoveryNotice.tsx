// Tells the person about recordings that were interrupted or saved while the
// app was closing, at start and whenever the open project changes, and offers
// to add what was saved to the timeline. Uses the recording banner style.

import { useCallback, useEffect, useRef, useState } from 'react'
import { isProjectIdentity, projectIdentityKey } from '../lib/projectIdentity'
import { displayMediaPath } from '../lib/mediaPath'
import { events } from '../lib/events'
import { callVerb, currentEditorProjectOrigin } from '../lib/client'
import { usePublishedUiNotices, type UiNotice } from '../lib/uiNotices'
import { greyAnswer } from '../lib/availability/greyRules'
import { Button } from '../ds/controls'
import { projectChangeRefusal, publishProjectChangeRefusal, type ProjectChangeRefusal, type RetryChange } from '../lib/projectChangeRefusal'
import {
  pendingNotices,
  PAUSED_RECOVERY_MESSAGE,
  projectCaptureNotices,
  recoverOutcome,
  recoveredClipIds,
  timelineClipIds,
  type RecoveryNotice,
} from './recordingRecoveryModel'
import { beforePreparationDeadline, checkPreparationDeadline, PreparationTimedOut, startPreparationWait, waitForLocalRecoveryPreparation, waitForRecoveryPreparation, type PreparationWaitOptions } from './recoveryPreparation'
import { humanRecoveryRefusal } from './recoveryRefusal'

export const OPEN_RECORDING_RECOVERY_EVENT = 'cut:open-recording-recovery'

/** `ownerKey` identifies the project owning a capture offer or finished outcome; `startKey` tracks synchronization after an open. */
export type Row = RecoveryNotice & { busy?: boolean; failed?: boolean; result?: string; clipIds?: string[]; ownerKey?: string | null; startKey?: string | null }
export type Outcome = Partial<Pick<Row, 'busy' | 'failed' | 'result' | 'clipIds' | 'canRecover' | 'ownerKey' | 'startKey'>>

/** A received paused capture can share an id with a pending note from another project. */
export function recoveryRowKey(row: Row): string {
  return row.situation === 'project_capture' && !row.canRecover && row.message === PAUSED_RECOVERY_MESSAGE
    ? `paused:${row.ownerKey ?? ''}:${row.captureId}` : row.captureId
}

/** What the two row actions need from the app, passed in so the actions can be
 *  tested without a mounted page. */
export interface RecoveryEffects {
  call: typeof callVerb
  update: (row: Row, patch: Outcome) => void
  /** Short limits can be injected by focused tests; normal use takes the shared defaults. */
  preparation?: PreparationWaitOptions
  /** The engine refused to open the recording's project because the old project's work is still stopping: the refusal and the retry of this
   *  same recovery (the banner shows both; the row keeps its Add to timeline). */
  refused?: (refusal: ProjectChangeRefusal, retry: RetryChange) => void
}

/** "Add to timeline": open the recording's project when it is another one,
 *  then recover the capture and show what happened. */
export async function recoverRecording(row: Row, effects: RecoveryEffects, announce = true): Promise<ProjectChangeRefusal | null> {
  const { call, update } = effects
  const wait = startPreparationWait(effects.preparation)
  let expected_project_origin_sha256 = row.ownerKey && /^sha256:[a-f0-9]{64}$/.test(row.ownerKey)
    ? row.ownerKey : currentEditorProjectOrigin()
  update(row, { busy: true, failed: false, result: row.projectPath ? `Opening “${row.projectName ?? 'the project'}”…` : 'Recovering…' })
  try {
    if (row.projectPath) {
      const opened = await beforePreparationDeadline(wait, (signal) => call('project.open', { path: row.projectPath! }, signal))
      if (!opened.ok) {
        const refusal = projectChangeRefusal(opened.error)
        if (refusal && effects.refused) {
          // Nothing is lost: the row goes back to offering Add to timeline, and the refusal shows with a Try again that repeats this recovery.
          update(row, { busy: false, result: undefined })
          if (announce) effects.refused(refusal, () => recoverRecording(row, effects, false))
          return refusal
        }
        update(row, { busy: false, failed: true, result: `The project could not be opened: ${opened.error?.message ?? 'unknown error'}.` })
        return null
      }
      const identity = (opened.result as { project?: { project_identity?: unknown } } | undefined)?.project?.project_identity
      if (!isProjectIdentity(identity)) {
        update(row, { busy: false, failed: true, result: 'Cut could not identify the opened project. Open the recording’s project again and retry.' })
        return null
      }
      const ownerKey = identity.origin_path_sha256
      expected_project_origin_sha256 = ownerKey
      update(row, { result: 'This recording is still being prepared. Cut will try to add it when preparation finishes.', ownerKey })
      if (await waitForRecoveryPreparation(call, opened.result, wait)) {
        const current = await beforePreparationDeadline(wait, (signal) => call('project.state', {}, signal))
        if (!current.ok || projectIdentityKey(current.result) !== ownerKey) throw new Error('the project changed while the recording was being prepared; open it and try again')
      }
      update(row, { result: 'Recovering…', ownerKey })
    } else {
      update(row, { result: 'This recording is still being prepared. Cut will try to add it when preparation finishes.' })
      if (await waitForLocalRecoveryPreparation(call, wait)) {
        const current = await beforePreparationDeadline(wait, (signal) => call('project.state', {}, signal))
        if (!current.ok || projectIdentityKey(current.result) !== row.ownerKey) throw new Error('the project changed while the recording was being prepared; open it and try again')
      }
      update(row, { result: 'Recovering…' })
    }
    checkPreparationDeadline(wait)
    if (!expected_project_origin_sha256) {
      update(row, { busy: false, failed: true, result: 'Wait for this project to finish loading, then try adding the recording again.' })
      return null
    }
    const reply = await call('screen_record.recover', { capture_id: row.captureId, expected_project_origin_sha256 })
    const clipIds = reply.ok ? recoveredClipIds(reply.result) : undefined
    update(row, {
      busy: false,
      failed: !reply.ok,
      canRecover: !reply.ok && reply.error?.code !== 'nothing_recoverable' && row.canRecover,
      result: reply.ok ? recoverOutcome(reply) : humanRecoveryRefusal(reply.error, row.filesFolder),
      ...(clipIds ? { clipIds } : {}),
    })
  } catch (error) {
    update(row, { busy: false, failed: true, result: error instanceof PreparationTimedOut ? error.message : `Recovery failed: ${error instanceof Error ? error.message : 'server unavailable'}.` })
  }
  return null
}

/** "Dismiss" / "Later" / "OK": acknowledge app-wide offers and refusals
 *  with the engine, then hide the row. Successful outcomes have no pending note. */
export async function dismissRecording(
  row: Row,
  { call, update, forget, hide }: RecoveryEffects & { forget: (captureId: string) => void; hide: (captureId: string) => void },
): Promise<void> {
  if (row.situation !== 'project_capture' && (!row.result || row.failed)) {
    const reply = await call('screen_record.pending_dismiss', { capture_id: row.captureId })
    if (!reply.ok && reply.error?.code !== 'not_found') {
      update(row, { failed: true, result: `Could not dismiss: ${reply.error?.message ?? 'unknown error'}.` })
      return
    }
  }
  forget(row.captureId)
  hide(row.captureId)
}

/** One banner row with its two actions. */
export function RecoveryRowView({ row, onRecover, onDismiss }: {
  row: Row
  onRecover: () => void
  onDismiss: () => void
}) {
  // Dismiss waits while this row's recovery runs (the row's own button shows its work as busy).
  const dismissAnswer = greyAnswer({ 'record.recovery-running': row.busy === true })
  return (
    <div
      className="app__recording-session"
      data-cut-recording-session={row.result && !row.busy ? (row.failed ? 'error' : 'done') : 'recovery'}
      data-cut-recording-recovery-capture={row.captureId}
      data-cut-recording-recovery-situation={row.situation}
      role="status"
    >
      <span>
        {row.result ?? row.message}
        {!row.result && !row.canRecover && row.filesFolder && <> The files stay in {displayMediaPath(row.filesFolder)}.</>}
      </span>
      {row.canRecover && (
        <Button size="sm" variant="quiet" data-cut-action="recording-recover" busy={row.busy === true} onClick={onRecover}>
          Add to timeline
        </Button>
      )}
      <Button size="sm" variant="quiet" data-cut-action="recording-recovery-dismiss" availability={dismissAnswer} onClick={onDismiss}>
        {row.result && !row.failed ? 'OK' : row.situation === 'project_capture' && !row.failed ? 'Later' : 'Dismiss'}
      </Button>
    </div>
  )
}

/** The `ui.state.notices` entries for the rows shown (at most three) and the rest. */
export function recoveryNotices(visible: readonly Row[]): UiNotice[] {
  const shown: UiNotice[] = visible.slice(0, 3).map((row) => ({
    kind: 'recording_recovery',
    capture_id: row.captureId,
    situation: row.situation,
    can_recover: row.canRecover,
    ...(row.recoveredExtentState ? { recovered_extent_state: row.recoveredExtentState } : {}),
    ...(row.recoveredMs !== undefined
      ? { recovered_ms: row.recoveredMs, recorded_ms_at_least: row.recordedMsAtLeast, recorded_longer_unknown: row.recordedLongerUnknown }
      : {}),
    state: row.busy ? 'busy' : row.result ? 'done' : 'offered',
  }))
  return visible.length > 3 ? [...shown, { kind: 'recording_recovery_more', count: visible.length - 3 }] : shown
}

// Opening the recording's project re-renders the app and can remount this
// banner while a recovery is still running. Outcomes therefore live outside
// the component, and every mounted banner refreshes when one changes.
const outcomes = new Map<string, Row>()
const CHANGED_EVENT = 'cut:recording-recovery-changed'
function setOutcome(row: Row, outcome: Outcome): void {
  const key = recoveryRowKey(row)
  outcomes.set(key, { ...row, ...outcomes.get(key), ...outcome })
  window.dispatchEvent(new Event(CHANGED_EVENT))
}

/** Preparation seals the measured extent; refresh the existing banner then. */
export function subscribeRecoveryPreparation(refresh: () => void, source: Pick<typeof events, 'subscribe'> = events): () => void {
  return source.subscribe((event) => {
    if (event.type === 'job_progress' && event.kind === 'recording_recovery' && event.terminal) refresh()
  })
}

/** Close a completed recovery notice once an undo or restore removes its landed clips. */
export function subscribeRecoveryLandingUndo(onUndo: () => void, source: Pick<typeof events, 'subscribe'> = events): () => void {
  return source.subscribe((event) => {
    if (event.type === 'op_applied' && (event.op.verb === 'project.undo' || event.op.verb === 'edit.restore')) onUndo()
  })
}

export default function RecordingRecoveryNotice({ projectKey, onVisibleChange }: {
  projectKey: string | null
  /** The app gives the notice its own layout row only while it shows. */
  onVisibleChange?: (visible: boolean) => void
}) {
  const [rows, setRows] = useState<Row[]>([])
  const keyRef = useRef(projectKey)
  keyRef.current = projectKey
  const [hidden, setHidden] = useState<ReadonlySet<string>>(new Set())

  const refresh = useCallback(async () => {
    try {
      const pending = await callVerb('screen_record.pending', {})
      const notices = pending.ok ? pendingNotices(pending.result) : []
      const known = new Set(notices.map((notice) => notice.captureId))
      let local: RecoveryNotice[] = []
      if (projectKey) {
        const status = await callVerb('screen_record.recovery_status', { limit: 100 })
        if (status.ok) local = projectCaptureNotices(status.result, known).map((notice) => ({ ...notice, ownerKey: projectKey }))
      }
      if (keyRef.current !== projectKey) return
      setRows(() => {
        const listed = [...notices, ...local]
        // Retain in-flight or completed outcomes even after the engine stops listing them.
        const kept = [...outcomes.values()].filter((row) => !listed.some((notice) => recoveryRowKey(notice) === recoveryRowKey(row)))
        return [...kept, ...listed].map((row) => ({ ...row, ...outcomes.get(recoveryRowKey(row)) }))
      })
    } catch { /* the engine is unreachable; the next refresh tries again */ }
  }, [projectKey])

  // Another client can recover a take without changing the open project.
  const recoveryOffered = rows.some((row) => row.canRecover && !row.result)
  useEffect(() => {
    if (!recoveryOffered) return
    const timer = window.setInterval(() => { void refresh() }, 1500)
    return () => window.clearInterval(timer)
  }, [recoveryOffered, refresh])

  // A remount may still carry the pre-open key while the app is synchronizing.
  const priorKey = useRef<string | null | undefined>(undefined)
  useEffect(() => {
    const initial = priorKey.current === undefined
    priorKey.current = projectKey
    for (const [id, row] of outcomes) {
      if (row.busy || !row.result) continue
      if (row.ownerKey === projectKey) outcomes.set(id, { ...row, startKey: projectKey })
      else if (!(initial && row.startKey === projectKey) && !(projectKey === null && row.startKey !== row.ownerKey)) outcomes.delete(id)
    }
    setRows((current) => current.filter((row) => {
      if (row.busy) return true
      if (row.result) return outcomes.has(recoveryRowKey(row))
      return row.situation !== 'project_capture' || row.ownerKey === projectKey
    }))
  }, [projectKey])
  useEffect(() => { void refresh() }, [refresh])
  useEffect(() => subscribeRecoveryPreparation(() => { void refresh() }), [refresh])
  const pruneUndone = useCallback(async () => {
    const tracked = [...outcomes.entries()].filter(([, row]) => (
      !row.busy && row.result && row.clipIds && row.clipIds.length > 0
      && (row.ownerKey === projectKey || (projectKey !== null && row.startKey === projectKey))
    ))
    if (tracked.length === 0) return
    try {
      const state = await callVerb('project.state', {})
      if (!state.ok || !state.result || keyRef.current !== projectKey) return
      if (projectKey !== null && projectIdentityKey(state.result) !== projectKey) return
      const present = timelineClipIds(state.result)
      if (!present) return
      const removed = new Set<string>()
      for (const [captureId, row] of tracked) {
        if (!row.clipIds!.some((id) => present.has(id))) {
          outcomes.delete(captureId)
          removed.add(captureId)
        }
      }
      if (removed.size > 0) {
        setRows((current) => current.filter((row) => !removed.has(recoveryRowKey(row))))
        window.dispatchEvent?.(new Event(CHANGED_EVENT))
      }
    } catch { /* ignore transient state read failures */ }
  }, [projectKey])
  useEffect(() => subscribeRecoveryLandingUndo(() => { void pruneUndone() }), [pruneUndone])
  useEffect(() => {
    const open = () => { setHidden(new Set()); void refresh() }
    const changed = () => {
      setRows((current) => current.map((row) => ({ ...row, ...outcomes.get(recoveryRowKey(row)) })))
      void refresh()
    }
    window.addEventListener(OPEN_RECORDING_RECOVERY_EVENT, open)
    window.addEventListener(CHANGED_EVENT, changed)
    return () => {
      window.removeEventListener(OPEN_RECORDING_RECOVERY_EVENT, open)
      window.removeEventListener(CHANGED_EVENT, changed)
    }
  }, [refresh])

  const update = (row: Row, patch: Outcome) => {
    const key = recoveryRowKey(row)
    const combined = { ...row, ...outcomes.get(key), ...patch }
    if (!combined.busy && combined.result && keyRef.current !== combined.ownerKey && keyRef.current !== combined.startKey && !(keyRef.current === null && combined.ownerKey !== combined.startKey)) {
      outcomes.delete(key)
      void refresh()
      return
    }
    setRows((current) => current.map((item) => (recoveryRowKey(item) === key ? { ...item, ...patch } : item)))
    setOutcome(row, patch)
  }

  const effects: RecoveryEffects = { call: callVerb, update, refused: (refusal, retry) => publishProjectChangeRefusal({ refusal, retry }) }
  const recover = (row: Row) => recoverRecording({ ...row, ownerKey: projectKey, startKey: projectKey }, effects)
  const dismiss = (row: Row) => dismissRecording(row, {
    ...effects,
    forget: () => { outcomes.delete(recoveryRowKey(row)) },
    hide: () => setHidden((current) => new Set([...current, recoveryRowKey(row)])),
  })

  const visible = rows.filter((row) => !hidden.has(recoveryRowKey(row))
    && (row.busy || !row.result || row.ownerKey === projectKey || (projectKey !== null && row.startKey === projectKey)))
  const shown = visible.length > 0
  useEffect(() => { onVisibleChange?.(shown) }, [onVisibleChange, shown])
  usePublishedUiNotices('recording-recovery', recoveryNotices(visible))
  if (!shown) return null
  return (
    <div data-cut-recording-recovery-notice="true">
      {visible.slice(0, 3).map((row) => (
        <RecoveryRowView key={recoveryRowKey(row)} row={row} onRecover={() => void recover(row)} onDismiss={() => void dismiss(row)} />
      ))}
      {visible.length > 3 && (
        <div className="app__recording-session" data-cut-recording-session="recovery" role="status">
          <span>{visible.length - 3} more recordings need attention. Handle the ones above first.</span>
        </div>
      )}
    </div>
  )
}
