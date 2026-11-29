/** Measured screen rectangles used by the highlight placement calculation. */
export interface HighlightBox { left: number; top: number; width: number; height: number }
export interface HighlightSize { width: number; height: number }
const EDGE = 8
const GAP = 8

const intersects = (a: HighlightBox, b: HighlightBox) => a.left < b.left + b.width && a.left + a.width > b.left && a.top < b.top + b.height && a.top + a.height > b.top
const distance = (a: HighlightBox, b: HighlightBox) => Math.hypot(Math.max(b.left - a.left - a.width, a.left - b.left - b.width, 0), Math.max(b.top - a.top - a.height, a.top - b.top - b.height, 0))

/** Find the closest in-window chip position without covering the ring, open surfaces or top bar. */
export function placeMeasuredChip(ring: HighlightBox, width: number, height: number, size: HighlightSize, surfaces: readonly HighlightBox[], topbar: HighlightBox | null): { left: number; top: number } {
  const clampX = (value: number) => Math.max(EDGE, Math.min(value, width - EDGE - size.width))
  const clampY = (value: number) => Math.max(EDGE, Math.min(value, height - EDGE - size.height))
  const bounds = [ring, ...surfaces, ...(topbar ? [topbar] : [])]
  const xs = [ring.left, ring.left + ring.width - size.width, EDGE, width - EDGE - size.width,
    ...bounds.flatMap(box => [box.left - size.width - GAP, box.left + box.width + GAP])].map(clampX)
  const ys = [ring.top + ring.height + GAP, ring.top - size.height - GAP, ring.top, ring.top + ring.height - size.height, EDGE, height - EDGE - size.height,
    ...bounds.flatMap(box => [box.top - size.height - GAP, box.top + box.height + GAP])].map(clampY)
  const candidates = [...new Set(xs)].flatMap(left => [...new Set(ys)].map(top => ({ left, top, ...size })))
  const direction = (box: HighlightBox) => box.top >= ring.top + ring.height ? 0 : box.top + box.height <= ring.top ? 1 : box.left + box.width <= ring.left ? 2 : 3
  const fit = (ignoreBar: boolean) => candidates.filter(box => box.left >= EDGE && box.top >= EDGE && box.left + box.width <= width - EDGE && box.top + box.height <= height - EDGE && !intersects(box, ring) && !surfaces.some(surface => intersects(box, surface)) && (ignoreBar || !topbar || !intersects(box, topbar)))
    .sort((a, b) => distance(a, ring) - distance(b, ring) || direction(a) - direction(b) || Math.abs(a.left - ring.left) - Math.abs(b.left - ring.left) || Math.abs(a.top - ring.top) - Math.abs(b.top - ring.top))[0]
  const best = fit(false) ?? fit(true)
  if (best) return { left: best.left, top: best.top }
  // Last resort: the previous below/above placement, when no clear rectangle fits.
  const below = ring.top + ring.height + GAP
  return { left: Math.max(EDGE, Math.min(ring.left, width - EDGE - size.width)), top: below + size.height < height ? below : Math.max(EDGE, ring.top - size.height) }
}
