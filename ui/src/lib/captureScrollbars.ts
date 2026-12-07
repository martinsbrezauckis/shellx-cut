// captureScrollbars.ts — preserve exact scroll offsets, gutters, and scrollbar
// thumbs in detached SVG page captures without inventing extra SVG scrollbars.

export interface ScrollSnapshot {
  element: HTMLElement
  scrollTop: number
  scrollLeft: number
  clientWidth: number
  clientHeight: number
  scrollWidth: number
  scrollHeight: number
  overflowX: string
  overflowY: string
  paddingRight: number
  paddingBottom: number
  paddingLeft: number
  vGutter: number
  hGutter: number
  borderLeft: number
  borderTop: number
  position: string
  direction: 'ltr' | 'rtl'
  canBePositioned: boolean
  thumbColor: string
  thumbRadius: string
  trackBackground: string
  leftInRoot: number
  topInRoot: number
}

export interface AppliedScrollSnapshot {
  cloned: HTMLElement
  snap: ScrollSnapshot
}

/** Pure scrollbar thumb length + track offset matching classic/WebKit proportions. */
export function scrollbarThumbMetrics(
  clientSize: number,
  scrollSize: number,
  scrollOffset: number,
  trackSize: number,
  minThumb = 24,
): { offset: number; length: number } | null {
  const overflow = scrollSize - clientSize
  if (overflow <= 0.5 || clientSize <= 0 || trackSize <= 0) return null
  const clampedMin = Math.min(minThumb, trackSize)
  const length = Math.min(trackSize, Math.max(clampedMin, Math.round((clientSize / scrollSize) * trackSize)))
  const ratio = Math.min(1, Math.max(0, scrollOffset / overflow))
  const offset = Math.round(ratio * (trackSize - length))
  return { offset, length }
}

function px(value: string): number {
  const parsed = Number.parseFloat(value)
  return Number.isFinite(parsed) ? parsed : 0
}

function isStaticWithExternalAbsoluteChild(element: HTMLElement): boolean {
  for (const child of Array.from(element.querySelectorAll('*'))) {
    if (!(child instanceof HTMLElement)) continue
    if (getComputedStyle(child).position === 'absolute' && child.offsetParent !== null && !element.contains(child.offsetParent)) {
      return true
    }
  }
  return false
}

function resolveTrackBackground(element: HTMLElement): string {
  for (let cur: HTMLElement | null = element; cur; cur = cur.parentElement) {
    const bg = getComputedStyle(cur).backgroundColor
    if (bg && bg !== 'transparent' && bg !== 'rgba(0, 0, 0, 0)') return bg
  }
  return ''
}

/** Record live scroll offsets and scrollbar gutters before cloning `root`. */
export function collectScrollSnapshots(root: HTMLElement, attribute: string): ScrollSnapshot[] {
  const rootRect = root.getBoundingClientRect()
  const snapshots: ScrollSnapshot[] = []
  for (const element of [root, ...Array.from(root.querySelectorAll('*'))]) {
    if (!(element instanceof HTMLElement)) continue
    const rect = element.getBoundingClientRect()
    if (rect.width <= 0 || rect.height <= 0) continue
    const cs = getComputedStyle(element)
    const isScrollable = cs.overflowX === 'auto' || cs.overflowX === 'scroll' || cs.overflowY === 'auto' || cs.overflowY === 'scroll'
    const hasOffset = element.scrollTop !== 0 || element.scrollLeft !== 0
    if (!isScrollable && !hasOffset) continue

    const borderLeft = px(cs.borderLeftWidth)
    const borderRight = px(cs.borderRightWidth)
    const borderTop = px(cs.borderTopWidth)
    const borderBottom = px(cs.borderBottomWidth)
    const vGutterRaw = Math.max(0, element.offsetWidth - element.clientWidth - borderLeft - borderRight)
    const hGutterRaw = Math.max(0, element.offsetHeight - element.clientHeight - borderTop - borderBottom)
    const vGutter = vGutterRaw >= 2 && (cs.overflowY === 'scroll' || cs.overflowY === 'auto') ? vGutterRaw : 0
    const hGutter = hGutterRaw >= 2 && (cs.overflowX === 'scroll' || cs.overflowX === 'auto') ? hGutterRaw : 0
    const canBePositioned = cs.position !== 'static' || ((vGutter === 0 && hGutter === 0) || !isStaticWithExternalAbsoluteChild(element))

    const index = snapshots.length
    element.setAttribute(attribute, String(index))
    snapshots.push({
      element,
      scrollTop: element.scrollTop,
      scrollLeft: element.scrollLeft,
      clientWidth: element.clientWidth,
      clientHeight: element.clientHeight,
      scrollWidth: element.scrollWidth,
      scrollHeight: element.scrollHeight,
      overflowX: cs.overflowX,
      overflowY: cs.overflowY,
      paddingRight: px(cs.paddingRight),
      paddingBottom: px(cs.paddingBottom),
      paddingLeft: px(cs.paddingLeft),
      vGutter,
      hGutter,
      borderLeft,
      borderTop,
      position: cs.position,
      direction: cs.direction === 'rtl' ? 'rtl' : 'ltr',
      canBePositioned,
      thumbColor: cs.getPropertyValue('--hairline-2').trim() || cs.borderColor || 'currentColor',
      thumbRadius: cs.getPropertyValue('--radius-pill').trim(),
      trackBackground: resolveTrackBackground(element),
      leftInRoot: rect.left - rootRect.left,
      topInRoot: rect.top - rootRect.top,
    })
  }
  return snapshots
}

export function releaseScrollAttributes(snapshots: readonly ScrollSnapshot[], attribute: string): void {
  for (const { element } of snapshots) element.removeAttribute(attribute)
}

/** Freeze cloned scroll boxes to `overflow: hidden`, preserve gutters, and shift scrolled children. */
export function applyScrollSnapshots(
  page: HTMLElement,
  snapshots: readonly ScrollSnapshot[],
  attribute: string,
): AppliedScrollSnapshot[] {
  const applied: AppliedScrollSnapshot[] = []
  for (let index = 0; index < snapshots.length; index++) {
    const snap = snapshots[index]
    const selector = `[${attribute}="${index}"]`
    const cloned = page.matches(selector) ? page : page.querySelector(selector)
    if (!(cloned instanceof HTMLElement)) throw new Error('a scrolled view could not be placed in the app picture')
    cloned.removeAttribute(attribute)

    // Native SVG <foreignObject> scrollbars ignore ::-webkit-scrollbar and reset
    // scrollTop/scrollLeft to 0, shrinking clientWidth and creating extra bars.
    if (snap.overflowX === 'auto' || snap.overflowX === 'scroll') cloned.style.overflowX = 'hidden'
    if (snap.overflowY === 'auto' || snap.overflowY === 'scroll') cloned.style.overflowY = 'hidden'

    if (snap.vGutter >= 2) {
      if (snap.direction === 'rtl') cloned.style.paddingLeft = `${snap.paddingLeft + snap.vGutter}px`
      else cloned.style.paddingRight = `${snap.paddingRight + snap.vGutter}px`
    }
    if (snap.hGutter >= 2) {
      cloned.style.paddingBottom = `${snap.paddingBottom + snap.hGutter}px`
    }

    if (snap.scrollTop !== 0 || snap.scrollLeft !== 0) {
      for (const child of Array.from(cloned.children)) {
        if (!(child instanceof HTMLElement) || child.style.position === 'fixed') continue
        const transform = child.style.transform
        child.style.transform = `translate(${-snap.scrollLeft}px, ${-snap.scrollTop}px)${transform && transform !== 'none' ? ` ${transform}` : ''}`
      }
    }
    applied.push({ cloned, snap })
  }
  return applied
}

/** Paint static scrollbar thumbs after scroll shadows so thumbs sit on top at their live offsets. */
export function appendSyntheticScrollbars(page: HTMLElement, applied: readonly AppliedScrollSnapshot[]): void {
  for (const { cloned, snap } of applied) {

    const vThumb = snap.vGutter >= 2
      ? scrollbarThumbMetrics(snap.clientHeight, snap.scrollHeight, snap.scrollTop, snap.clientHeight)
      : null
    const hThumb = snap.hGutter >= 2
      ? scrollbarThumbMetrics(snap.clientWidth, snap.scrollWidth, snap.scrollLeft, snap.clientWidth)
      : null
    if (!vThumb && !hThumb) continue

    const host = snap.canBePositioned ? cloned : page
    if (snap.canBePositioned && snap.position === 'static') cloned.style.position = 'relative'
    const radiusRule = snap.thumbRadius ? `border-radius:${snap.thumbRadius};` : ''

    if (vThumb) {
      if (snap.trackBackground) {
        const track = document.createElement('div')
        track.setAttribute('data-cut-capture-scrollbar-track', 'vertical')
        track.setAttribute('aria-hidden', 'true')
        const trackPos = snap.canBePositioned
          ? `position:absolute;top:0;${snap.direction === 'rtl' ? 'left:0;' : 'right:0;'}`
          : `position:fixed;top:${snap.topInRoot + snap.borderTop}px;left:${snap.leftInRoot + snap.borderLeft + (snap.direction === 'rtl' ? 0 : snap.clientWidth)}px;`
        track.style.cssText = `${trackPos}width:${snap.vGutter}px;height:${snap.clientHeight + snap.hGutter}px;background:${snap.trackBackground};pointer-events:none;z-index:2147483646;`
        host.appendChild(track)
      }
      const thumb = document.createElement('div')
      thumb.setAttribute('data-cut-capture-scrollbar', 'vertical')
      thumb.setAttribute('aria-hidden', 'true')
      const pos = snap.canBePositioned
        ? `position:absolute;top:${vThumb.offset}px;${snap.direction === 'rtl' ? 'left:0;' : 'right:0;'}`
        : `position:fixed;top:${snap.topInRoot + snap.borderTop + vThumb.offset}px;left:${snap.leftInRoot + snap.borderLeft + (snap.direction === 'rtl' ? 0 : snap.clientWidth)}px;`
      thumb.style.cssText = `${pos}width:${snap.vGutter}px;height:${vThumb.length}px;${radiusRule}background:${snap.thumbColor};pointer-events:none;z-index:2147483647;`
      host.appendChild(thumb)
    }

    if (hThumb) {
      if (snap.trackBackground) {
        const track = document.createElement('div')
        track.setAttribute('data-cut-capture-scrollbar-track', 'horizontal')
        track.setAttribute('aria-hidden', 'true')
        const trackPos = snap.canBePositioned
          ? `position:absolute;left:${snap.direction === 'rtl' ? snap.vGutter : 0}px;bottom:0;`
          : `position:fixed;left:${snap.leftInRoot + snap.borderLeft + (snap.direction === 'rtl' ? snap.vGutter : 0)}px;top:${snap.topInRoot + snap.borderTop + snap.clientHeight}px;`
        track.style.cssText = `${trackPos}width:${snap.clientWidth}px;height:${snap.hGutter}px;background:${snap.trackBackground};pointer-events:none;z-index:2147483646;`
        host.appendChild(track)
      }
      const thumb = document.createElement('div')
      thumb.setAttribute('data-cut-capture-scrollbar', 'horizontal')
      thumb.setAttribute('aria-hidden', 'true')
      const pos = snap.canBePositioned
        ? `position:absolute;left:${(snap.direction === 'rtl' ? snap.vGutter : 0) + hThumb.offset}px;bottom:0;`
        : `position:fixed;left:${snap.leftInRoot + snap.borderLeft + (snap.direction === 'rtl' ? snap.vGutter : 0) + hThumb.offset}px;top:${snap.topInRoot + snap.borderTop + snap.clientHeight}px;`
      thumb.style.cssText = `${pos}width:${hThumb.length}px;height:${snap.hGutter}px;${radiusRule}background:${snap.thumbColor};pointer-events:none;z-index:2147483647;`
      host.appendChild(thumb)
    }
  }
}
