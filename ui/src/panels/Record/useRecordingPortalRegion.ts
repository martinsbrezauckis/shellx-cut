import { useCallback, useEffect, useRef, useState } from 'react'
import type { Project } from '../../lib/client'
import { projectIdentityKey, type ProjectIdentity } from '../../lib/projectIdentity'
import type { PortalRegionRecordingSource } from '../../app/regionRecordingSource'
import { selectionIsCurrent, type LinuxRegionChoice } from './LinuxRegionPickerModel'
import { useRecordingSourcePreview } from './useRecordingSourcePreview'

type Preview = ReturnType<typeof useRecordingSourcePreview>
const REVIEW_MS = 90_000

function identityOf(project: Project | null): ProjectIdentity | null {
  const identity = project?.project_identity
  return identity ? {
    schema: 'shellx-cut/project-identity/1',
    origin_path_sha256: identity.origin_path_sha256,
    project_name: identity.project_name,
  } : null
}

/** A Portal display grant remains process-local and belongs to the preview owner. */
export function useRecordingPortalRegion(project: Project | null, enabled: boolean, preview: Preview) {
  const [reviewOpen, setReviewOpen] = useState(false)
  const [choice, setChoice] = useState<LinuxRegionChoice | null>(null)
  const [refusal, setRefusal] = useState<string | null>(null)
  const [expiresAt, setExpiresAt] = useState<number | null>(null)
  const [now, setNow] = useState(Date.now())
  const [activeArea, setActiveArea] = useState<{ displayLabel: string; rect: LinuxRegionChoice['rect'] } | null>(null)
  const requestProject = useRef<ProjectIdentity | null>(null)
  const requestKey = useRef<string | null>(null)
  const projectKey = JSON.stringify([projectIdentityKey(project), project?.project_identity?.project_name ?? project?.name ?? null])
  const available = preview.capability?.state === 'available'
    && preview.capability.source_selection === 'portal'
    && preview.capability.region_selection === 'portal_frame'
  const reason = available ? null : 'Display area selection is unavailable on this recorder.'
  const frame = available && preview.status.state === 'ready' ? preview.portalFrame : null
  const lease = available ? preview.portalLease : null
  const valid = enabled && !!choice && !!frame && !!lease && !reviewOpen && expiresAt !== null
    && Date.now() < expiresAt && selectionIsCurrent(frame, choice)
    && requestKey.current === projectKey && preview.status.state === 'ready'
  const source: PortalRegionRecordingSource | null = valid ? {
    kind: 'portal_region',
    region: { monitor_id: choice.monitorId, geometry_id: choice.geometryId, rect: { ...choice.rect } },
    pixelWidth: choice.streamWidth, pixelHeight: choice.streamHeight,
    expiresAt: expiresAt!, projectIdentity: requestProject.current,
    previewGeneration: choice.generation, previewLeaseNonce: lease!.expected_lease_nonce,
  } : null

  const cancel = useCallback(() => {
    setReviewOpen(false)
    setChoice(null)
    setExpiresAt(null)
    requestProject.current = null
    requestKey.current = null
    void preview.stop()
  }, [preview.stop])
  const consume = useCallback((accepted?: boolean) => {
    if (accepted && choice) setActiveArea({ displayLabel: 'Shared display', rect: { ...choice.rect } })
    // Keep ownership through the Start reply. On refusal release the exact
    // lease; on success the server has consumed it and local refs detach.
    if (accepted) preview.transferPortalRegion()
    else if (accepted === false) void preview.abortPortalRegionHandoff()
    setReviewOpen(false)
    setChoice(null)
    setExpiresAt(null)
    requestProject.current = null
    requestKey.current = null
  }, [choice, preview.transferPortalRegion, preview.abortPortalRegionHandoff])
  const choose = useCallback(() => {
    if (!available || !enabled) { setRefusal(reason ?? 'Choose area as the recording source first.'); return }
    setChoice(null)
    setReviewOpen(true)
    setRefusal(null)
    setExpiresAt(Date.now() + REVIEW_MS)
    requestProject.current = identityOf(project)
    requestKey.current = projectKey
    void preview.startPortalRegion()
  }, [available, enabled, reason, preview.startPortalRegion, project, projectKey])
  const confirm = useCallback((next: LinuxRegionChoice) => {
    if (!reviewOpen || !lease || !selectionIsCurrent(frame, next) || requestKey.current !== projectKey
      || expiresAt === null || Date.now() >= expiresAt) {
      setRefusal('The shared display or area changed. Choose the area again.')
      cancel()
      return
    }
    setChoice(next)
    setReviewOpen(false)
    setNow(Date.now())
  }, [reviewOpen, lease, frame, projectKey, expiresAt, cancel])
  useEffect(() => {
    if (!reviewOpen && !choice) return
    const timer = window.setInterval(() => {
      const current = Date.now()
      setNow(current)
      if (expiresAt !== null && current >= expiresAt) {
        cancel()
        setRefusal('This area selection expired. Choose the area again before recording.')
      }
    }, 250)
    return () => window.clearInterval(timer)
  }, [reviewOpen, choice, expiresAt, cancel])
  useEffect(() => {
    if ((reviewOpen || choice) && (requestKey.current !== projectKey || !available || !enabled)) cancel()
  }, [reviewOpen, choice, projectKey, available, enabled, cancel])
  useEffect(() => () => { void preview.stop() }, [preview.stop])

  return {
    available, reason, reviewOpen, choice, confirmed: !!source, source, frame,
    currentGeometryId: frame?.geometryId ?? null,
    currentGeneration: lease?.expected_generation ?? null,
    activeArea, refusal: refusal ?? preview.statusError, busy: preview.busy,
    expiresIn: expiresAt === null ? 0 : Math.max(0, Math.ceil((expiresAt - now) / 1000)),
    choose, cancel, confirm, consume,
    croppedPreview: source && frame ? { frameUrl: frame.dataUrl, streamWidth: frame.streamWidth,
      streamHeight: frame.streamHeight, rect: { ...choice!.rect } } : null,
  }
}
