// A refused activation of a greyed item or row answers on the screen: its reason line (already visible as the second
// line) is stressed for a moment, so the person sees that the click or Enter was heard and WHY it did nothing. The
// availability hook explains in its own place (tooltip, line, announcement); this adds the visible answer where the
// line is in sight already. The element gets `data-ds-explained="true"` while stressed (overlays.css).
import { useCallback, useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type MouseEvent as ReactMouseEvent } from 'react'

/** How long a refused activation stresses the reason line. */
export const EXPLAIN_FLASH_MS = 700

export function useExplainFlash(greyed: boolean) {
  const [explained, setExplained] = useState(false)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  useEffect(() => () => { if (timer.current) clearTimeout(timer.current) }, [])
  const flash = useCallback(() => {
    setExplained(true)
    if (timer.current) clearTimeout(timer.current)
    timer.current = setTimeout(() => setExplained(false), EXPLAIN_FLASH_MS)
  }, [])
  const captureProps = greyed
    ? {
        onClickCapture: (_event: ReactMouseEvent<HTMLElement>) => flash(),
        onKeyDownCapture: (event: ReactKeyboardEvent<HTMLElement>) => { if (event.key === 'Enter' || event.key === ' ') flash() },
      }
    : {}
  return { explained, captureProps }
}
