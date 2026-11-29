// useDismiss: the one definition of "a floating thing goes away on its own" that Select, ColorField, Popover and
// Menu used to write four times (the overhaul's connect lane, wp01b NEEDS-FROM-BASE 4):
//   - a press outside it (document pointerdown, capture phase, so no stopPropagation below can hide it): outside
//     is everything that is not the floating element, not the anchor that opened it (the anchor toggles itself) and
//     not in a layer that was opened from within it (the owner chain, ownerChain.ts: a list, menu or picker opened from a button in a
//     popover floats elsewhere in the layer and is still "inside"), and not what `inside` claims;
//   - the anchor gone: the button scrolled out of its panel or left the page (`anchorGone`, checked once a frame
//     after any scroll; the thing is closed, not left hanging over nothing);
//   - the window losing focus (`windowBlur`): a list that stays over another application is dismissed.
// The last two are opt-in because only the lists want them today. The press is never stopped here: a button menu
// and a popover let it go on to what it hit. The caller says WHY it closes through `onDismiss(cause)`.
import { useEffect, useRef } from 'react'
import { isInsideOwned } from './ownerChain'
import { isShown } from './useControlAvailability'

export type DismissCause = 'outside' | 'anchor-gone' | 'blur'

export interface DismissOptions {
  /** What opened it. A press on it is not outside. Several places: pass an array (a function is read at each press). */
  anchor?: Element | null | readonly (Element | null | undefined)[] | (() => readonly (Element | null | undefined)[])
  /** The floating element: a press in it is not outside; a scroll in it does not count as the anchor moving. */
  floating?: Element | null
  /** More places that count as inside (by the pressed element). */
  inside?: (target: Element) => boolean
  onDismiss: (cause: DismissCause) => void
  /** Dismiss when the anchor is scrolled out of sight or not drawn (needs a single `anchor` element). */
  anchorGone?: boolean
  windowBlur?: boolean
}

const anchorsOf = (anchor: DismissOptions['anchor']): readonly (Element | null | undefined)[] => {
  if (typeof anchor === 'function') return anchor()
  if (Array.isArray(anchor)) return anchor
  return [anchor as Element | null | undefined]
}

export function useDismiss(open: boolean, options: DismissOptions): void {
  const latest = useRef(options)
  latest.current = options
  const { anchorGone = false, windowBlur = false } = options
  const floating = options.floating
  useEffect(() => {
    if (!open) return
    const onPress = (event: Event) => {
      const target = event.target
      if (!(target instanceof Node)) return
      const element = target instanceof Element ? target : target.parentElement
      const { anchor, floating: panel, inside, onDismiss } = latest.current
      if (panel?.contains(target)) return
      if (anchorsOf(anchor).some((a) => a?.contains(target))) return
      // A layer that was opened from within this one (a list, a menu, a picker, a fly-out) is inside it too: the owner chain (ownerChain.ts).
      if (isInsideOwned(target, [panel, ...anchorsOf(anchor)])) return
      if (element && inside?.(element)) return
      onDismiss('outside')
    }
    document.addEventListener('pointerdown', onPress, true)
    let frame = 0
    const onScroll = (event: Event) => {
      const { floating: panel, anchor, onDismiss } = latest.current
      if (event.target instanceof Node && panel?.contains(event.target)) return
      if (frame) return
      frame = requestAnimationFrame(() => {
        frame = 0
        const first = anchorsOf(anchor)[0]
        if (first && !isShown(first)) onDismiss('anchor-gone')
      })
    }
    const onBlur = () => latest.current.onDismiss('blur')
    if (anchorGone) window.addEventListener('scroll', onScroll, true)
    if (windowBlur) window.addEventListener('blur', onBlur)
    return () => {
      if (frame) cancelAnimationFrame(frame)
      document.removeEventListener('pointerdown', onPress, true)
      window.removeEventListener('scroll', onScroll, true)
      window.removeEventListener('blur', onBlur)
    }
  }, [open, anchorGone, windowBlur, floating])
}
