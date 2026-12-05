import { useCallback, useEffect, useRef, useState } from 'react'
import type { Project } from '../../lib/client'
import { projectIdentityKey, type ProjectIdentity } from '../../lib/projectIdentity'
import { regionSelectionCommand } from '../../lib/regionSelectionBridge'
import { NO_REGION_SHELL, readRecordingRegionSelection, recordingRegionCapability, type RecordingRegionRect, type RecordingRegionSelection } from './recordingRegionSelection'

/** Owns one transient shell ticket. No value is restored from a project or storage. */
export function useRecordingRegion(project: Project | null, enabled: boolean) {
  const [capability, setCapability] = useState(NO_REGION_SHELL)
  const [selection, setSelection] = useState<RecordingRegionSelection | null>(null)
  const [reviewOpen, setReviewOpen] = useState(false)
  const [confirmed, setConfirmed] = useState(false)
  const [busy, setBusy] = useState(false)
  const [refusal, setRefusal] = useState<string | null>(null)
  const [now, setNow] = useState(Date.now())
  const [activeArea, setActiveArea] = useState<Pick<RecordingRegionSelection, 'displayLabel' | 'rect'> | null>(null)
  const mounted = useRef(false)
  const epoch = useRef(0)
  const inFlight = useRef<number | null>(null)
  const pending = useRef<RecordingRegionSelection | null>(null)
  const projectKey = JSON.stringify([projectIdentityKey(project), project?.project_identity?.project_name ?? project?.name ?? null])
  const context = useRef({ projectKey, enabled, project })
  context.current = { projectKey, enabled, project }
  const retire = useCallback(async (value: Pick<RecordingRegionSelection, 'selectionId'> | null) => {
    if (!value) return
    const retiredAt = epoch.current
    try { await regionSelectionCommand('cancel_region_selection', { selectionId: value.selectionId }) }
    catch { if (mounted.current && retiredAt === epoch.current) setRefusal(current => current ?? 'Could not release the chosen area. Choose again before recording.') }
  }, [])
  const clear = useCallback(() => {
    ++epoch.current
    const old = pending.current
    pending.current = null
    setSelection(null); setReviewOpen(false); setConfirmed(false); setActiveArea(null); setBusy(inFlight.current !== null)
    void retire(old)
  }, [retire])
  const consume = useCallback(() => {
    ++epoch.current
    const value = pending.current
    if (value) setActiveArea({ displayLabel: value.displayLabel, rect: { ...value.rect } })
    pending.current = null
    setReviewOpen(false); setConfirmed(false); setSelection(null)
  }, [])
  useEffect(() => {
    mounted.current = true
    let stale = false
    void regionSelectionCommand('get_region_selection_capability').then(value => {
      if (!stale) setCapability(recordingRegionCapability(value))
    }).catch(() => { if (!stale) setCapability(NO_REGION_SHELL) })
    return () => { stale = true; mounted.current = false; ++epoch.current; void retire(pending.current); pending.current = null }
  }, [retire])
  useEffect(() => {
    clear()
    setRefusal(null)
  }, [clear, projectKey, enabled])
  useEffect(() => {
    if (!selection) return
    const tick = () => {
      const current = Date.now(); setNow(current)
      if (current >= selection.expiresAt) {
        clear(); setRefusal('This area selection expired. Choose the area again before recording.')
      }
    }
    tick()
    const timer = window.setInterval(tick, 250)
    return () => window.clearInterval(timer)
  }, [selection, clear])
  const request = useCallback(async (rect?: RecordingRegionRect) => {
    if (!capability.available || !context.current.enabled || inFlight.current !== null) return
    const old = pending.current
    if (rect && !old) return
    const command = ++epoch.current
    inFlight.current = command
    const startContext = context.current
    const identity = startContext.project?.project_identity
    const projectIdentity: ProjectIdentity | null = identity
      ? { schema: 'shellx-cut/project-identity/1', origin_path_sha256: identity.origin_path_sha256, project_name: identity.project_name }
      : null
    pending.current = null
    setSelection(null); setConfirmed(false); setBusy(true); setRefusal(null)
    const requestedAt = Date.now()
    try {
      if (!rect) await retire(old)
      const value = await regionSelectionCommand(rect ? 'adjust_region_selection' : 'choose_region_selection', rect && old ? { selectionId: old.selectionId, rect } : undefined)
      const result = readRecordingRegionSelection(value, requestedAt, Date.now(), projectIdentity)
      if (!mounted.current || command !== epoch.current || context.current.projectKey !== startContext.projectKey || !context.current.enabled) {
        await retire(result); return
      }
      if (value && typeof value === 'object' && 'cancelled' in value && value.cancelled === true) {
        setReviewOpen(false); setRefusal('No area was chosen. Choose an area when you are ready.'); return
      }
      if (!result) {
        if (value && typeof value === 'object' && 'selection_id' in value && typeof value.selection_id === 'string') {
          await retire({ selectionId: value.selection_id })
        }
        setReviewOpen(false); setRefusal('The area could not be confirmed. Choose it again.'); return
      }
      pending.current = result
      setSelection(result); setReviewOpen(true); setNow(Date.now())
    } catch {
      if (mounted.current && command === epoch.current) {
        setReviewOpen(false); setRefusal('Could not choose the area. Keep the desktop app focused, check screen-recording permission, then choose again.')
      }
    } finally {
      if (inFlight.current === command) { inFlight.current = null; if (mounted.current) setBusy(false) }
    }
  }, [capability.available, retire])
  const valid = selection && enabled && selection.expiresAt > now
  return {
    capability, selection: valid ? selection : null, activeArea, reviewOpen, confirmed: confirmed && Boolean(valid), busy, refusal,
    expiresIn: valid ? Math.max(0, Math.ceil((selection.expiresAt - now) / 1000)) : 0,
    choose: () => request(), adjust: (rect: RecordingRegionRect) => request(rect),
    cancel: clear, consume,
    invalidate: (reason: string) => { clear(); setRefusal(reason) },
    confirm: () => { if (pending.current && pending.current.expiresAt > Date.now()) { setConfirmed(true); setReviewOpen(false) } },
  }
}
