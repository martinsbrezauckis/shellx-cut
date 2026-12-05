import type { StudioCameraShape } from './studioTypes'
import type { ProjectIdentity } from '../../lib/projectIdentity'
import {
  regionSourceFailure,
  type PortalRegionRecordingSource,
  type RegionRecordingSource,
} from '../../app/regionRecordingSource'

export type RecordingResumeMode = 'retry' | 'camera_only'

export type RecordingPausedSource =
  | { kind: 'display'; monitor_id: string }
  | { kind: 'window'; window: string }
  | { kind: 'portal'; portal_kind: 'display' | 'window' }
  | { kind: 'region'; selection_id: string }
  | { kind: 'region_exact'; monitor_id: string; geometry_id: string; rect: { left: number; top: number; width: number; height: number };
      preview_generation: number; preview_lease_nonce: string }

/** Use the normal Region picker's current ticket or consented Portal lease. */
export function recordingPausedRegionSource(
  source: RegionRecordingSource | PortalRegionRecordingSource | null,
  project: ProjectIdentity | null,
  now = Date.now(),
): RecordingPausedSource | null {
  if (!source || regionSourceFailure(source, project, now)) return null
  if (source.kind === 'region') return { kind: 'region', selection_id: source.selectionId }
  return {
    kind: 'region_exact',
    monitor_id: source.region.monitor_id,
    geometry_id: source.region.geometry_id,
    rect: { ...source.region.rect },
    preview_generation: source.previewGeneration,
    preview_lease_nonce: source.previewLeaseNonce,
  }
}

export interface RecordingPausedCameraLayout {
  presentation: 'separate' | 'baked'
  x: number
  y: number
  size: number
  shape: StudioCameraShape
}

export type RecordingPausedCamera = { enabled: false } | {
  enabled: true
  device_id: string
  layout: RecordingPausedCameraLayout
}

export interface RecordingPausedSettingsPatch {
  source?: RecordingPausedSource
  camera?: RecordingPausedCamera
  microphone?: { enabled: boolean; device?: string }
  system_audio?: boolean
}

export interface RecordingResumeRequest {
  mode?: RecordingResumeMode
  settings?: RecordingPausedSettingsPatch
  expectedRevision?: number
  onSettingsStaged?: (revision: number) => void
}

/** Read the acknowledgement that owns the next Resume request. */
export function pausedSettingsRevision(value: unknown, captureId: string): number | undefined {
  if (!value || typeof value !== 'object') return undefined
  const { capture_id, state, revision } = value as Record<string, unknown>
  if (capture_id !== captureId || state !== 'paused'
    || typeof revision !== 'number' || !Number.isSafeInteger(revision) || revision < 0) return undefined
  return revision
}
