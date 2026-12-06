import type { ProjectIdentity } from '../../lib/projectIdentity'
import { safeSystemText } from '../../lib/safeSystemText'

export interface RecordingRegionRect { left: number; top: number; width: number; height: number }
export interface RecordingRegionSelection {
  selectionId: string
  expiresAt: number
  displayLabel: string
  rect: RecordingRegionRect
  pixelWidth: number
  pixelHeight: number
  projectIdentity: ProjectIdentity | null
}
export interface RecordingRegionCapability { available: boolean; reason: string | null }

export const NO_REGION_SHELL: RecordingRegionCapability = {
  available: false, reason: 'Choose the area in the desktop app. Display recording is still available here.',
}

// The desktop shell and bridge use fixed Cut sentences when region selection is unavailable.
const REGION_DESKTOP_UNAVAILABLE = 'Choose the area in the desktop app.'
const REGION_BRIDGE_UNAVAILABLE = 'Choose the area in the desktop app connected to its own recording service. Reopen Cut if the connection stopped.'
const REGION_SELECTION_UNAVAILABLE = 'Region selection is not available.'

const object = (value: unknown): value is Record<string, unknown> => value !== null && typeof value === 'object' && !Array.isArray(value)
const even = (value: unknown): value is number => Number.isSafeInteger(value) && Number(value) >= 0 && Number(value) % 2 === 0

/** No browser pixel or display ordinal becomes capture authority. */
export function recordingRegionCapability(value: unknown): RecordingRegionCapability {
  if (!object(value) || typeof value.available !== 'boolean') return NO_REGION_SHELL
  if (value.available) return { available: true, reason: null }
  const reason =
    value.reason === REGION_BRIDGE_UNAVAILABLE
      ? REGION_BRIDGE_UNAVAILABLE
      : value.reason === REGION_DESKTOP_UNAVAILABLE
        ? REGION_DESKTOP_UNAVAILABLE
        : value.reason === NO_REGION_SHELL.reason
          ? NO_REGION_SHELL.reason
          : REGION_SELECTION_UNAVAILABLE
  return { available: false, reason }
}

export function regionRectError(rect: RecordingRegionRect, pixelWidth: number, pixelHeight: number): string | null {
  if (![rect.left, rect.top, rect.width, rect.height].every(even)) return 'Use even whole pixels for position and size.'
  if (rect.width < 32 || rect.height < 32) return 'Choose an area at least 32 × 32 pixels.'
  if (rect.left + rect.width > pixelWidth || rect.top + rect.height > pixelHeight) return 'Keep the whole area inside the selected display.'
  return null
}

/** Relative expiry is shortened by the whole request duration; preview never renews it. */
export function readRecordingRegionSelection(value: unknown, requestedAt: number, receivedAt: number, projectIdentity: ProjectIdentity | null): RecordingRegionSelection | null {
  if (!object(value) || typeof value.selection_id !== 'string' || !value.selection_id.trim()
    || value.selection_id !== value.selection_id.trim()
    || value.selection_id.length > 256 || !object(value.rect)
    || !Number.isSafeInteger(value.expires_in_ms) || Number(value.expires_in_ms) <= 0 || Number(value.expires_in_ms) > 90_000
    || !Number.isSafeInteger(value.pixel_width) || Number(value.pixel_width) < 32
    || !Number.isSafeInteger(value.pixel_height) || Number(value.pixel_height) < 32
    || typeof value.display_label !== 'string') return null
  const rect = value.rect as unknown as RecordingRegionRect
  if (regionRectError(rect, Number(value.pixel_width), Number(value.pixel_height))) return null
  const expiresAt = Math.min(requestedAt, receivedAt) + Number(value.expires_in_ms)
  if (expiresAt <= receivedAt) return null
  return {
    selectionId: value.selection_id, expiresAt,
    displayLabel: safeSystemText(value.display_label, 80) || 'Selected display',
    rect: { left: rect.left, top: rect.top, width: rect.width, height: rect.height },
    pixelWidth: Number(value.pixel_width), pixelHeight: Number(value.pixel_height), projectIdentity,
  }
}

export function recordingRegionSummary(selection: Pick<RecordingRegionSelection, 'displayLabel' | 'rect'>): string {
  return `${selection.displayLabel} · ${selection.rect.width} × ${selection.rect.height}`
}
