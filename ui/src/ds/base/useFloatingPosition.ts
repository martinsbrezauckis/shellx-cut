// One hook that keeps a floating element (position: fixed, in the layer root)
// placed against its anchor while it is open: Tooltip, Popover, Menu, Select's
// list and the context menu all use it.
//
// - Measures before paint (layout effect), so the element never flashes at 0,0.
// - Follows the anchor: window resize, ANY scroll (capture: scrolling panels
//   included) and size changes of the anchor or the element (ResizeObserver),
//   at most once per frame.
// - Anchor inside a scrolling panel: when the panel has scrolled the anchor out
//   of sight, the element gets data-ds-detached and is hidden (base.css), and
//   comes back when the anchor does.
// - Gap and window margin come from CSS (--ds-float-offset, --ds-float-margin on
//   the element, base.css gives every .ds-layer a default), so no size is
//   written in script.
// It writes left / top / max-height / min-width straight onto the element (no
// re-render per scroll) and data-side / data-align for the CSS.

import { useLayoutEffect } from 'react'
import { registerOwner } from './ownerChain'
import { computePosition, visiblePart, type Align, type Box, type Side } from './position'

export interface FloatingOptions {
  open: boolean
  side?: Side
  align?: Align
  /** Lists and menus: scroll inside instead of leaving the window. */
  limitHeight?: boolean
  /** Select's list: at least as wide as its trigger. */
  matchWidth?: boolean
  /** Context menus: a menu that fits the window is shown whole (slid), never cut to one side of the pointer. */
  slide?: boolean
}

/** A point instead of an element (context menu at the pointer). */
export interface PointAnchor { x: number; y: number }

function pxVar(element: Element, name: string): number {
  const value = Number.parseFloat(getComputedStyle(element).getPropertyValue(name))
  return Number.isFinite(value) ? value : 0
}

/** A point, not an element (no instanceof Element: this also runs in server renders). */
const isPoint = (anchor: Element | PointAnchor): anchor is PointAnchor => typeof (anchor as Element).getBoundingClientRect !== 'function'

const boxOf = (rect: DOMRect): Box => ({ left: rect.left, top: rect.top, width: rect.width, height: rect.height })

/** The window and every ancestor that clips its overflow. */
export function clipBoxes(anchor: Element): Box[] {
  const root = document.documentElement
  const clips: Box[] = [{ left: 0, top: 0, width: root.clientWidth, height: root.clientHeight }]
  for (let node = anchor.parentElement; node && node !== document.body && node !== root; node = node.parentElement) {
    const style = getComputedStyle(node)
    if (style.overflowX !== 'visible' || style.overflowY !== 'visible') clips.push(boxOf(node.getBoundingClientRect()))
  }
  return clips
}

/** Place `floating` once, now. Exported for components that reposition after a
 * change the observers cannot see (an inline group opening inside a menu). */
export function placeFloating(anchor: Element | PointAnchor, floating: HTMLElement, options: Omit<FloatingOptions, 'open'> = {}): void {
  const box: Box = isPoint(anchor) ? { left: anchor.x, top: anchor.y, width: 0, height: 0 } : boxOf(anchor.getBoundingClientRect())
  const style = floating.style
  // Measure the natural size: at the window's corner (a fixed element near the right edge would shrink to the room
  // left of it) and without the height limit of the last placement. Clearing the limit resets a list's scroll
  // position, so it is kept and put back.
  const scrollTop = floating.scrollTop
  style.left = '0px'
  style.top = '0px'
  style.maxHeight = ''
  if (options.matchWidth) style.minWidth = `${box.width}px`
  const root = document.documentElement
  const result = computePosition({
    anchor: box,
    floating: { width: floating.offsetWidth, height: floating.offsetHeight },
    viewport: { width: root.clientWidth, height: root.clientHeight },
    side: options.side,
    align: options.align,
    offset: pxVar(floating, '--ds-float-offset'),
    margin: pxVar(floating, '--ds-float-margin'),
    limitHeight: options.limitHeight,
    slide: options.slide,
  })
  style.left = `${result.left}px`
  style.top = `${result.top}px`
  if (result.maxHeight !== undefined) style.maxHeight = `${result.maxHeight}px`
  if (scrollTop) floating.scrollTop = scrollTop
  floating.dataset.side = result.side
  floating.dataset.align = result.align
  // An element anchor that is gone or not drawn (display: none: a panel folded, a tab switched) has a 0 x 0 box
  // at the corner: hide the floating element instead of moving it there.
  const seen = isPoint(anchor)
    ? true
    : anchor.isConnected && (box.width > 0 || box.height > 0) && visiblePart(box, clipBoxes(anchor)) !== null
  floating.toggleAttribute('data-ds-detached', !seen)
}

export function useFloatingPosition(
  anchor: Element | PointAnchor | null,
  floating: HTMLElement | null,
  { open, side, align, limitHeight, matchWidth, slide }: FloatingOptions,
): void {
  const pointX = anchor && isPoint(anchor) ? anchor.x : null
  const pointY = anchor && isPoint(anchor) ? anchor.y : null
  const element = anchor && !isPoint(anchor) ? anchor : null
  useLayoutEffect(() => {
    if (!open || !floating) return
    const target: Element | PointAnchor | null = element ?? (pointX !== null && pointY !== null ? { x: pointX, y: pointY } : null)
    if (!target) return
    const place = () => placeFloating(target, floating, { side, align, limitHeight, matchWidth, slide })
    let frame = 0
    const schedule = () => {
      if (frame) return
      frame = requestAnimationFrame(() => { frame = 0; place() })
    }
    // The element's own scrolling (a long list) moves nothing.
    const onScroll = (event: Event) => {
      if (event.target instanceof Node && floating.contains(event.target)) return
      schedule()
    }
    // Whatever opened this layer owns it: a press in it counts as a press in the owner's overlay (ownerChain.ts).
    const unregister = element ? registerOwner(floating, element) : null
    place()
    window.addEventListener('resize', schedule)
    window.addEventListener('scroll', onScroll, true)
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(schedule)
    observer?.observe(floating)
    if (element) observer?.observe(element)
    return () => {
      if (frame) cancelAnimationFrame(frame)
      unregister?.()
      window.removeEventListener('resize', schedule)
      window.removeEventListener('scroll', onScroll, true)
      observer?.disconnect()
    }
  }, [open, floating, element, pointX, pointY, side, align, limitHeight, matchWidth, slide])
}
