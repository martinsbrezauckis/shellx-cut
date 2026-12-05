import type { ScreenRecordSourcePreviewFrameResult } from '../../lib/clientResults'
import { recordingSourcePreviewLeaseMatches } from './recordingSourcePreviewLease'
import type { LinuxPortalFrame } from './LinuxRegionPickerModel'

/** Treat one frame result as an atomic lease, pixels and geometry observation. */
export function admittedPortalRegionFrame(
  snapshot: ScreenRecordSourcePreviewFrameResult,
  expectedGeneration: number | null,
  expectedLeaseNonce: string | null,
): LinuxPortalFrame | null {
  const { status, frame, region_selection: region } = snapshot
  if (!frame || !region || status.state !== 'ready' || !status.has_frame
    || !recordingSourcePreviewLeaseMatches(status, expectedGeneration, expectedLeaseNonce)
    || frame.generation !== expectedGeneration || region.generation !== expectedGeneration
    || frame.mime !== 'image/bmp' || !Number.isSafeInteger(frame.bytes) || frame.bytes <= 0 || frame.bytes > 4 * 1024 * 1024
    || !frame.base64 || !region.monitor_id || !region.geometry_id
    || !Number.isSafeInteger(region.pixel_width) || region.pixel_width < 32
    || !Number.isSafeInteger(region.pixel_height) || region.pixel_height < 32
    || !Number.isSafeInteger(region.preview_width) || region.preview_width < 1
    || !Number.isSafeInteger(region.preview_height) || region.preview_height < 1) return null
  return {
    dataUrl: `data:image/bmp;base64,${frame.base64}`,
    monitorId: region.monitor_id, geometryId: region.geometry_id,
    streamWidth: region.pixel_width, streamHeight: region.pixel_height,
    previewWidth: region.preview_width, previewHeight: region.preview_height,
    generation: region.generation,
  }
}
