import { useCallback, useEffect, useState, type Dispatch, type RefObject, type SetStateAction } from 'react'
import { LAYOUT_BOUNDS, LAYOUT_DEFAULTS, type LayoutState } from '../layout/useLayout'
import type { SplitterKeys } from './useAppLayoutController'

/** Tools and Review share the rail; store a fraction so the choice follows window height. */
export function useRailSplit(ref: RefObject<HTMLDivElement | null>, layout: LayoutState, setLayout: Dispatch<SetStateAction<LayoutState>>, visible: boolean) {
  const [height, setHeight] = useState(0)
  useEffect(() => {
    const el = ref.current
    if (!el || !visible) return
    const observer = new ResizeObserver(() => setHeight(el.clientHeight))
    observer.observe(el)
    setHeight(el.clientHeight)
    return () => observer.disconnect()
  }, [ref, visible])
  const [low, high] = LAYOUT_BOUNDS.toolsShare
  // Keep the Tools composer and Review tabs usable, including at the native minimum height.
  const min = Math.min(height * high, Math.max(height * low, 200))
  const max = Math.max(min, Math.min(height * high, height - 160))
  const value = Math.min(max, Math.max(min, height * layout.toolsShare))
  const resize = useCallback((px: number) => {
    if (height <= 0) return
    setLayout(l => ({ ...l, toolsShare: Math.min(high, Math.max(low, px / height)) }))
  }, [height, high, low, setLayout])
  const keys: SplitterKeys = {
    value, min, max, onResize: resize,
    onReset: () => setLayout(l => ({ ...l, toolsShare: LAYOUT_DEFAULTS.toolsShare })),
  }
  const drag = useCallback((_x: number, y: number) => {
    const box = ref.current?.getBoundingClientRect()
    if (box) resize(Math.min(max, Math.max(min, y - box.top)))
  }, [ref, resize, min, max])
  return { keys, drag, toolsHeight: height > 0 ? value : undefined }
}
