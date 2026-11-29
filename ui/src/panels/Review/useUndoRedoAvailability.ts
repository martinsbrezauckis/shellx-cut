import { useCallback, useEffect, useRef, useState } from 'react'
import { callVerb, type OpRecord, type Project } from '../../lib/client'
import { availabilitySentence } from '../../lib/availability/rules'
import { formatSentence } from '../../lib/jobFailureText'
import { isAgentInstruction } from '../../lib/userActionFeedback'

/** `read`: known = the engine answered for this project after the last action;
 * pending = a read is due or in flight (after an action, or a new project);
 * failed = the read failed. Only `known` may grey Undo/Redo (GREYING.md P6):
 * pending and failed leave them usable and the engine answers the click. */
export type UndoRedoAvailability = { undo: boolean; redo: boolean; unavailable: boolean; read: 'pending' | 'known' | 'failed' }
type OwnedAvailability = UndoRedoAvailability & { projectKey: string | null }
const EMPTY: UndoRedoAvailability = { undo: false, redo: false, unavailable: false, read: 'pending' }

/** What a person reads when the engine refuses a history step (Ctrl+Z with the
 * Edit history not on screen): at the start or the end of the history, the same
 * sentence the greyed button shows; otherwise the engine's own plain words. */
export function historyRefusalSentence(verb: 'project.undo' | 'project.redo', error: { code?: string; message?: string } | null | undefined): string {
  if (error?.code === 'guardrail' && /^nothing to (undo|redo)\b/i.test(error.message ?? '')) {
    return availabilitySentence(verb === 'project.undo' ? 'history.nothing-to-undo' : 'history.nothing-to-redo')
  }
  const message = error?.message?.trim() ?? ''
  return message && !isAgentInstruction(message) ? formatSentence(message) : 'Could not step through the edit history.'
}

/** The greying conditions of the Edit history Undo / Redo buttons and Ctrl+Z / Ctrl+Shift+Z. */
export function undoRedoConditions(availability: UndoRedoAvailability) {
  const known = availability.read === 'known'
  return {
    undo: { 'history.nothing-to-undo': known && !availability.undo },
    redo: { 'history.nothing-to-redo': known && !availability.redo },
  }
}

export function useUndoRedoAvailability(project: Project | null, ops: OpRecord[], tab: string) {
  const projectKey = project
    ? project.project_identity?.origin_path_sha256 || `name:${project.name}`
    : null
  const [owned, setOwned] = useState<OwnedAvailability>({ ...EMPTY, projectKey })
  const scheduleRef = useRef<() => void>(() => {})

  useEffect(() => {
    let alive = true
    let requestId = 0
    let timer: number | null = null
    setOwned(previous => previous.projectKey === projectKey ? previous : { ...EMPTY, projectKey })

    const refresh = async () => {
      const id = ++requestId
      try {
        const response = await callVerb('project.ops', {})
        const result = response.result
        if (!response.ok || typeof result?.undo_available !== 'boolean' || typeof result.redo_available !== 'boolean') {
          throw new Error('History availability response is unavailable')
        }
        if (alive && id === requestId) {
          setOwned({ projectKey, undo: result.undo_available, redo: result.redo_available, unavailable: false, read: 'known' })
        }
      } catch {
        if (alive && id === requestId) setOwned({ projectKey, undo: false, redo: false, unavailable: true, read: 'failed' })
      }
    }

    const schedule = () => {
      // An action invalidates reads started before it and any earlier delayed read.
      ++requestId
      if (timer !== null) window.clearTimeout(timer)
      setOwned({ projectKey, ...EMPTY })
      timer = window.setTimeout(() => { timer = null; void refresh() }, 350)
    }
    scheduleRef.current = schedule
    if (projectKey !== null) void refresh()
    return () => {
      alive = false
      ++requestId
      if (timer !== null) window.clearTimeout(timer)
      if (scheduleRef.current === schedule) scheduleRef.current = () => {}
    }
  }, [projectKey, ops, tab])

  const scheduleRefresh = useCallback(() => scheduleRef.current(), [])
  return {
    availability: owned.projectKey === projectKey ? owned : { ...EMPTY, projectKey },
    scheduleRefresh,
  }
}
