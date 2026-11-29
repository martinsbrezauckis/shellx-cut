// Placing a floating element (tooltip, popover, menu, Select's list, context
// menu) against its anchor: pure geometry, no DOM. useFloatingPosition
// (./useFloatingPosition.ts) measures and calls it; tests call it directly.
//
// Order of decisions, the same for every floating thing:
//   1. side: the preferred side; flip to the opposite side when the element
//      does not fit and the opposite side has more room (or fits);
//   2. height: with limitHeight, a list taller than the room on its side gets
//      maxHeight = that room (it scrolls inside) instead of leaving the window;
//   3. alignment along the anchor (start / center / end); start and end flip to
//      the other edge when that keeps the element inside;
//      `slide` (context menus): a thing that fits the window but neither side of the anchor stays on the preferred side, whole, and
//      step 4 slides it up (y = window height - height - margin); only a thing taller than the window is height-limited;
//   4. shift: finally clamp into the window, `margin` away from each edge. An
//      element wider than the window is pinned to the left margin.
// A point anchor (a right-click) is a box of zero size at the pointer.

export type Side = 'top' | 'bottom' | 'left' | 'right'
export type Align = 'start' | 'center' | 'end'

export interface Box { left: number; top: number; width: number; height: number }
export interface Size { width: number; height: number }

export interface PositionInput {
  anchor: Box
  floating: Size
  viewport: Size
  /** Preferred side; default bottom. */
  side?: Side
  /** Alignment along the anchor; default center. */
  align?: Align
  /** Gap between the anchor and the element. */
  offset?: number
  /** Least distance to every window edge. */
  margin?: number
  /** Limit the height to the room on the chosen side (lists, menus). */
  limitHeight?: boolean
  /** A thing that fits the window is shown WHOLE: it keeps the preferred side and slides along the main axis instead of being cut to the room on one side.
   * Only one taller than the window (minus the margins) is height-limited. Off by default (Menu, Popover, Select, Tooltip are unchanged). */
  slide?: boolean
}

export interface PositionResult {
  left: number
  top: number
  side: Side
  align: Align
  /** Set only when the element must scroll inside to stay in the window. */
  maxHeight?: number
}

const OPPOSITE: Record<Side, Side> = { top: 'bottom', bottom: 'top', left: 'right', right: 'left' }

const clamp = (value: number, min: number, max: number) => Math.max(min, Math.min(value, max))

/** Room for the element on one side of the anchor, inside the window margin. */
export function roomOn(side: Side, anchor: Box, viewport: Size, offset = 0, margin = 0): number {
  switch (side) {
    case 'top': return anchor.top - offset - margin
    case 'bottom': return viewport.height - (anchor.top + anchor.height) - offset - margin
    case 'left': return anchor.left - offset - margin
    case 'right': return viewport.width - (anchor.left + anchor.width) - offset - margin
  }
}

export function computePosition(input: PositionInput): PositionResult {
  const { anchor, floating, viewport } = input
  const offset = input.offset ?? 0
  const margin = input.margin ?? 0
  const preferred = input.side ?? 'bottom'
  const vertical = preferred === 'top' || preferred === 'bottom'
  const need = vertical ? floating.height : floating.width

  // 1. side
  const here = roomOn(preferred, anchor, viewport, offset, margin)
  const there = roomOn(OPPOSITE[preferred], anchor, viewport, offset, margin)
  const fitsWindow = need <= (vertical ? viewport.height : viewport.width) - 2 * margin
  const sliding = Boolean(input.slide) && fitsWindow && need > here && need > there
  const side = sliding ? preferred : need > here && (need <= there || there > here) ? OPPOSITE[preferred] : preferred

  // 2. height
  let height = floating.height
  let maxHeight: number | undefined
  if (input.limitHeight && !(input.slide && fitsWindow)) {
    const room = vertical ? roomOn(side, anchor, viewport, offset, margin) : viewport.height - 2 * margin
    if (height > room) {
      height = Math.max(0, room)
      maxHeight = height
    }
  }

  // 3. alignment on the cross axis
  const crossSize = vertical ? floating.width : height
  const crossStart = vertical ? anchor.left : anchor.top
  const crossLength = vertical ? anchor.width : anchor.height
  const crossEnd = (vertical ? viewport.width : viewport.height) - margin
  const at = (align: Align) => align === 'start' ? crossStart
    : align === 'end' ? crossStart + crossLength - crossSize
    : crossStart + (crossLength - crossSize) / 2
  let align = input.align ?? 'center'
  if (align === 'start' && at('start') + crossSize > crossEnd && at('end') >= margin) align = 'end'
  else if (align === 'end' && at('end') < margin && at('start') + crossSize <= crossEnd) align = 'start'

  // 4. main axis, then shift both axes into the window
  const main = side === 'top' ? anchor.top - offset - height
    : side === 'bottom' ? anchor.top + anchor.height + offset
    : side === 'left' ? anchor.left - offset - floating.width
    : anchor.left + anchor.width + offset
  const cross = clamp(at(align), margin, crossEnd - crossSize)
  const left = vertical ? cross : clamp(main, margin, viewport.width - margin - floating.width)
  const top = vertical ? clamp(main, margin, viewport.height - margin - height) : cross
  return { left: Math.round(left), top: Math.round(top), side, align, ...(maxHeight !== undefined ? { maxHeight: Math.floor(maxHeight) } : {}) }
}

/** The part of the window where `anchor` can be seen: the window intersected
 * with every scrolling or clipping ancestor (pure; the hook supplies the boxes).
 * Null when nothing of it is visible. */
export function visiblePart(anchor: Box, clips: readonly Box[]): Box | null {
  let left = anchor.left
  let top = anchor.top
  let right = anchor.left + anchor.width
  let bottom = anchor.top + anchor.height
  for (const clip of clips) {
    left = Math.max(left, clip.left)
    top = Math.max(top, clip.top)
    right = Math.min(right, clip.left + clip.width)
    bottom = Math.min(bottom, clip.top + clip.height)
  }
  // A point anchor (zero size) is visible while it lies inside every clip.
  if (right < left || bottom < top) return null
  return { left, top, width: right - left, height: bottom - top }
}
