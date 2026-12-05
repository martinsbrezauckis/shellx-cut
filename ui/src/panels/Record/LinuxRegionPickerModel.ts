/** Geometry for the selected portal Monitor stream, never desktop coordinates. */
export interface LinuxPortalFrame {
  readonly dataUrl: string
  readonly streamWidth: number
  readonly streamHeight: number
  /** Decoded image size; the mailbox may scale this below the stream resolution. */
  readonly previewWidth: number
  readonly previewHeight: number
  /** Public Doctor/Start geometry_id projected from the preview owner. */
  readonly geometryId: string
  readonly monitorId: string
  readonly generation: number
}

export interface LinuxRegionRectangle {
  readonly left: number
  readonly top: number
  readonly width: number
  readonly height: number
}

export interface LinuxRegionChoice {
  readonly geometryId: string
  readonly monitorId: string
  readonly generation: number
  readonly streamWidth: number
  readonly streamHeight: number
  readonly rect: LinuxRegionRectangle
}

export type LinuxRegionDirection = 'left' | 'right' | 'up' | 'down'

export function frameProblem(frame: LinuxPortalFrame | null): string | null {
  if (!frame?.dataUrl.startsWith('data:image/')) return 'Share one display to see its picture before choosing an area.'
  if (!frame.geometryId || !frame.monitorId || !Number.isSafeInteger(frame.generation) || frame.generation < 0) return 'This display picture is no longer current. Choose the display again.'
  if (!Number.isSafeInteger(frame.streamWidth) || !Number.isSafeInteger(frame.streamHeight)
    || frame.streamWidth < 32 || frame.streamHeight < 32) return 'The shared display is too small to choose an area.'
  if (!Number.isSafeInteger(frame.previewWidth) || !Number.isSafeInteger(frame.previewHeight)
    || frame.previewWidth < 1 || frame.previewHeight < 1) return 'The shared display picture is unavailable. Choose the display again.'
  return null
}

/** Compare decoded pixels with the transport's declaration, not with stream pixels. */
export function previewSizeProblem(frame: LinuxPortalFrame, naturalWidth: number, naturalHeight: number): string | null {
  if (frameProblem(frame)) return 'The shared display picture is unavailable. Choose the display again.'
  if (naturalWidth !== frame.previewWidth || naturalHeight !== frame.previewHeight) {
    return 'The shared display picture changed size. Choose the display again.'
  }
  return null
}

/** An earlier image load cannot certify a newer frame, even when dimensions match. */
export function previewImageProblem(frame: LinuxPortalFrame, loadedDataUrl: string, naturalWidth: number, naturalHeight: number): string | null {
  if (loadedDataUrl !== frame.dataUrl) return 'The shared display picture is no longer current. Wait for the new picture.'
  return previewSizeProblem(frame, naturalWidth, naturalHeight)
}

export function rectangleProblem(rect: LinuxRegionRectangle, frame: LinuxPortalFrame): string | null {
  const entries = [rect.left, rect.top, rect.width, rect.height]
  if (entries.some((value) => !Number.isSafeInteger(value))) return 'Enter whole pixel numbers for the area.'
  if (entries.some((value) => value % 2 !== 0)) return 'Use even pixel numbers for the position and size.'
  if (rect.left < 0 || rect.top < 0 || rect.width < 32 || rect.height < 32) return 'Choose an area at least 32 × 32 pixels inside the shared display.'
  if (rect.left + rect.width > frame.streamWidth || rect.top + rect.height > frame.streamHeight) return 'Keep the whole area inside the shared display.'
  return null
}

export function parseRectangle(fields: Record<keyof LinuxRegionRectangle, string>, frame: LinuxPortalFrame): LinuxRegionRectangle | null {
  const values = [fields.left, fields.top, fields.width, fields.height]
  if (values.some((value) => !/^(0|[1-9]\d*)$/.test(value))) return null
  const rect = { left: Number(fields.left), top: Number(fields.top), width: Number(fields.width), height: Number(fields.height) }
  return rectangleProblem(rect, frame) ? null : rect
}

export function initialRectangle(frame: LinuxPortalFrame): LinuxRegionRectangle | null {
  return frameProblem(frame) ? null : { left: 0, top: 0, width: 32, height: 32 }
}

/** Pointer gestures snap visibly to even edges. Numeric and agent requests use strict validation. */
export function dragRectangle(start: { x: number; y: number }, end: { x: number; y: number }, frame: LinuxPortalFrame): LinuxRegionRectangle | null {
  if (frameProblem(frame) || ![start.x, start.y, end.x, end.y].every(Number.isFinite)) return null
  const left = Math.floor(Math.min(start.x, end.x) / 2) * 2
  const top = Math.floor(Math.min(start.y, end.y) / 2) * 2
  const right = Math.ceil(Math.max(start.x, end.x) / 2) * 2
  const bottom = Math.ceil(Math.max(start.y, end.y) / 2) * 2
  const rect = { left, top, width: right - left, height: bottom - top }
  return rectangleProblem(rect, frame) ? null : rect
}

function changed(rect: LinuxRegionRectangle, frame: LinuxPortalFrame, direction: LinuxRegionDirection, resize: boolean): LinuxRegionRectangle | null {
  const next = { ...rect }
  if (direction === 'left') next[resize ? 'width' : 'left'] += resize ? -2 : -2
  if (direction === 'right') next[resize ? 'width' : 'left'] += 2
  if (direction === 'up') next[resize ? 'height' : 'top'] += -2
  if (direction === 'down') next[resize ? 'height' : 'top'] += 2
  return rectangleProblem(next, frame) ? null : next
}

export function moveRectangle(rect: LinuxRegionRectangle, frame: LinuxPortalFrame, direction: LinuxRegionDirection): LinuxRegionRectangle | null {
  return changed(rect, frame, direction, false)
}

export function resizeRectangle(rect: LinuxRegionRectangle, frame: LinuxPortalFrame, direction: LinuxRegionDirection): LinuxRegionRectangle | null {
  return changed(rect, frame, direction, true)
}

export function selectionIsCurrent(frame: LinuxPortalFrame | null, choice: LinuxRegionChoice): boolean {
  return !!frame && !frameProblem(frame)
    && frame.geometryId === choice.geometryId && frame.monitorId === choice.monitorId && frame.generation === choice.generation
    && frame.streamWidth === choice.streamWidth && frame.streamHeight === choice.streamHeight
    && !rectangleProblem(choice.rect, frame)
}

export function choiceFor(frame: LinuxPortalFrame, rect: LinuxRegionRectangle): LinuxRegionChoice {
  return { geometryId: frame.geometryId, monitorId: frame.monitorId, generation: frame.generation, streamWidth: frame.streamWidth, streamHeight: frame.streamHeight, rect }
}
