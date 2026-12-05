import type { ProjectIdentity } from '../lib/projectIdentity'

/** A native picker ticket is live only in this app session and is one use. */
export interface RegionRecordingSource {
  kind: 'region'
  selectionId: string
  expiresAt: number
  projectIdentity: ProjectIdentity | null
}

/** Linux borrows the one consented Portal preview stream through Start. */
export interface PortalRegionRecordingSource {
  kind: 'portal_region'
  region: {
    monitor_id: string
    geometry_id: string
    rect: { left: number; top: number; width: number; height: number }
  }
  pixelWidth: number
  pixelHeight: number
  expiresAt: number
  projectIdentity: ProjectIdentity | null
  previewGeneration: number
  previewLeaseNonce: string
}

const object = (value: unknown): value is Record<string, unknown> =>
  value !== null && typeof value === 'object' && !Array.isArray(value)

function projectFailure(original: ProjectIdentity | null, current: ProjectIdentity | null): string | null {
  if (original === null) return current === null ? null : 'The open project changed after area selection. Choose area again.'
  return current !== null && original.origin_path_sha256 === current.origin_path_sha256
    && original.project_name === current.project_name
    ? null : 'The open project changed after area selection. Choose area again.'
}

export function regionSourceFailure(
  source: RegionRecordingSource | PortalRegionRecordingSource,
  currentProject: ProjectIdentity | null,
  now = Date.now(),
): string | null {
  if (!Number.isSafeInteger(source.expiresAt)) return 'The selected area could not be verified. Choose area again.'
  if (now >= source.expiresAt) return 'The selected area expired. Choose area again.'
  const project = projectFailure(source.projectIdentity, currentProject)
  if (project) return project
  if (source.kind === 'region') {
    if (!source.selectionId.trim() || source.selectionId !== source.selectionId.trim()) {
      return 'The selected area could not be verified. Choose area again.'
    }
    return null
  }
  const { monitor_id, geometry_id, rect } = source.region
  if (!monitor_id.trim() || !geometry_id.trim()
    || !Number.isSafeInteger(source.previewGeneration) || source.previewGeneration <= 0
    || !/^[a-f0-9]{32}$/.test(source.previewLeaseNonce)
    || !Number.isSafeInteger(source.pixelWidth) || !Number.isSafeInteger(source.pixelHeight)
    || source.pixelWidth < 32 || source.pixelHeight < 32
    || ![rect.left, rect.top, rect.width, rect.height].every(value => Number.isSafeInteger(value) && value >= 0 && value % 2 === 0)
    || rect.width < 32 || rect.height < 32
    || rect.left + rect.width > source.pixelWidth || rect.top + rect.height > source.pixelHeight) {
    return 'The selected area could not be verified. Choose area again.'
  }
  return null
}

/** Only the exact preview lease that supplied the reviewed frame can be consumed. */
export function portalRegionPreviewFailure(source: PortalRegionRecordingSource, value: unknown): string | null {
  if (!object(value) || value.state !== 'ready' || value.has_frame !== true
    || value.generation !== source.previewGeneration
    || value.lease_nonce !== source.previewLeaseNonce) {
    return 'The selected area is no longer connected to its screen preview. Choose area again.'
  }
  return null
}

/** Doctor must still see that grant's public geometry, not a desktop ordinal. */
export function portalRegionDoctorFailure(source: PortalRegionRecordingSource, value: unknown): string | null {
  const region = object(value) && object(value.region_selection) ? value.region_selection : null
  if (!region || region.supported !== true || !Array.isArray(region.displays)
    || !region.displays.some(row => object(row)
      && row.monitor_id === source.region.monitor_id
      && row.geometry_id === source.region.geometry_id
      && row.pixel_width === source.pixelWidth
      && row.pixel_height === source.pixelHeight)) {
    return 'The display or screen-sharing area changed. Choose area again.'
  }
  return null
}
