import { useCallback, useLayoutEffect, useRef, useState, type ReactNode } from 'react'

/** One movable control of the toolbar: how it looks in the bar (its menu entries are written in the
 * More menu itself, in TimelineToolbar, so that every id is a literal there). */
export interface OverflowItem {
  /** Stable name; also the key the measured width is kept under. */
  key: string
  /** Changes whenever the item's drawn width may change (a label that follows state): forces a new measure. */
  sig: string
  /** Items of one group are kept together in the menu; a separator sits between groups. */
  group: number
  bar: ReactNode
  /** Pushed to the right end of the bar when there is room (Ask agent). */
  right?: boolean
}

const GAP = 4
/** Room kept for the More button before the first measure (an extra-small icon button plus the gap). */
const MORE_ROOM = 28

/** The toolbar's tools strip. The always-visible controls come first; the items follow, and
 * the ones that do not fit leave the bar from the right and become entries of the More menu:
 * nothing is ever reachable only by scrolling a bar. The widths are measured, not guessed: all
 * items are drawn once (before the browser paints), measured, and the strip then draws the
 * longest run that fits plus More. A changed item (`sig`), a new item or a new width measures
 * again. */
export function useOverflowFit(items: readonly OverflowItem[]) {
  const strip = useRef<HTMLDivElement | null>(null)
  const widths = useRef(new Map<string, { sig: string; width: number }>())
  const [limit, setLimit] = useState(items.length)
  const shown = Math.min(limit, items.length)

  const fit = useCallback(() => {
    const root = strip.current
    if (!root) return
    // Measure what is drawn now.
    let alwaysWidth = 0
    let alwaysCount = 0
    for (const child of Array.from(root.children) as HTMLElement[]) {
      const width = child.getBoundingClientRect().width
      const key = child.dataset.tlItem
      if (key !== undefined) {
        const item = items.find((candidate) => candidate.key === key)
        if (item) widths.current.set(key, { sig: item.sig, width })
      } else if (child.dataset.tlAlways !== undefined) {
        alwaysWidth += width
        alwaysCount += 1
      }
    }
    const known = (item: OverflowItem) => widths.current.get(item.key)?.sig === item.sig
    if (!items.every(known)) {
      // Something new or changed has no width yet: draw everything once so it can be measured.
      if (limit < items.length) setLimit(items.length)
      return
    }
    const available = root.clientWidth
    const moreRoom = MORE_ROOM + GAP
    let used = alwaysWidth + alwaysCount * GAP
    let count = 0
    for (const item of items) {
      const width = (widths.current.get(item.key)?.width ?? 0) + GAP
      const rest = items.length - count - 1
      if (used + width + (rest > 0 ? moreRoom : 0) <= available) { used += width; count += 1 } else break
    }
    if (count !== limit) setLimit(count)
  }, [items, limit])

  // After every render: the measure and the fit happen before the browser paints.
  useLayoutEffect(fit)
  useLayoutEffect(() => {
    const root = strip.current
    if (!root) return
    const observer = new ResizeObserver(() => fit())
    observer.observe(root)
    return () => observer.disconnect()
  }, [fit])

  return { strip, shown }
}
