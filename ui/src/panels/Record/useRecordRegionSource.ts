import { useEffect } from 'react'
import type { Project } from '../../lib/client'
import type { useAppRecordingSession } from '../../app/RecordingSessionContext'
import type { MonitorInfo, WindowInfo } from './RecordingSourceControl'
import type { RecordingSourceKind } from './regionPickerModel'
import { useRecordingRegion } from './useRecordingRegion'
import { useRecordingPortalRegion } from './useRecordingPortalRegion'
import { useRecordingSourcePreview } from './useRecordingSourcePreview'

type Session = Pick<ReturnType<typeof useAppRecordingSession>, 'setRegionConsumed' | 'setRegionBeforeStart' | 'setPreviewRelease' | 'clearTransientRegionDraft'>
interface Input {
  project: Project | null
  sourceKind: RecordingSourceKind
  monitors: readonly MonitorInfo[]
  monitorIdx: number | null
  windows: readonly WindowInfo[]
  windowTargetId: string | null
  recording: boolean
  pausedCaptureId?: string | null
  session: Session
}

/** Join both native selection methods to the one ordinary preview and Start owner. */
export function useRecordRegionSource({ project, session, ...input }: Input) {
  const nativeRegion = useRecordingRegion(project, input.sourceKind === 'region')
  const sourcePreview = useRecordingSourcePreview({
    ...input,
    region: nativeRegion.selection,
    nativeRegionReviewOpen: nativeRegion.reviewOpen,
  })
  const portalRegion = useRecordingPortalRegion(project, input.sourceKind === 'region', sourcePreview)
  const usesPortalRegion = sourcePreview.capability?.state === 'available' && sourcePreview.capability.region_selection === 'portal_frame'
  const region = usesPortalRegion ? {
    ...portalRegion,
    capability: { available: portalRegion.available, reason: portalRegion.reason },
    selection: portalRegion.source && portalRegion.choice ? { displayLabel: 'Shared display', rect: portalRegion.choice.rect } : null,
  } : nativeRegion
  const regionSource = usesPortalRegion ? portalRegion.source : nativeRegion.confirmed && nativeRegion.selection
    ? { kind: 'region' as const, selectionId: nativeRegion.selection.selectionId,
      expiresAt: nativeRegion.selection.expiresAt, projectIdentity: nativeRegion.selection.projectIdentity } : null
  useEffect(() => {
    session.setRegionBeforeStart(usesPortalRegion ? sourcePreview.beginPortalRegionHandoff : null)
    return () => session.setRegionBeforeStart(null)
  }, [session.setRegionBeforeStart, usesPortalRegion, sourcePreview.beginPortalRegionHandoff])
  useEffect(() => {
    if (!input.recording && !usesPortalRegion && nativeRegion.confirmed && sourcePreview.statusError) {
      session.clearTransientRegionDraft()
      nativeRegion.invalidate('The selected area is no longer available. Choose the area again.')
    }
  }, [input.recording, usesPortalRegion, nativeRegion.confirmed, nativeRegion.invalidate, sourcePreview.statusError, session.clearTransientRegionDraft])
  useEffect(() => {
    session.setRegionConsumed(region.consume)
    return () => session.setRegionConsumed(null)
  }, [session.setRegionConsumed, region.consume])
  useEffect(() => {
    session.setPreviewRelease(async () => { await sourcePreview.stop() })
    return () => session.setPreviewRelease(null)
  }, [session.setPreviewRelease, sourcePreview.stop])
  useEffect(() => () => session.clearTransientRegionDraft(), [session.clearTransientRegionDraft])
  return { nativeRegion, portalRegion, usesPortalRegion, region, regionSource, sourcePreview }
}
