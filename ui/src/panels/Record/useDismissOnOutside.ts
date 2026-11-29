import { useEffect, type RefObject } from 'react'
import { isInsideOwned } from '../../ds/base'

/**
 * Calls `onDismiss` when `isOpen()` and a click or the keyboard focus lands
 * outside `ref`. Clicks on the scrollbar of a scrolling child count as inside,
 * because their target is that child. Same document-level `mousedown` check as
 * the other drop-downs (topbar menus, attachment picker); `focusin` adds the
 * keyboard route (Tab or Shift+Tab out of the list). `isOpen` reads the live
 * state (here the open state of the technical-checks list), so there is no render in
 * between that could leave a just-opened list without its listeners.
 */
export function useDismissOnOutside(ref: RefObject<HTMLElement | null>, isOpen: () => boolean, onDismiss: () => void) {
  useEffect(() => {
    // Inside = in the list, or in a shared layer opened from within it (a menu, a select list, a picker floats in the layer root: owner chain).
    const outside = (event: Event) => isOpen() && !(event.target instanceof Node && isInsideOwned(event.target, [ref.current]))
    const onDown = (event: MouseEvent) => { if (outside(event)) onDismiss() }
    const onFocusIn = (event: FocusEvent) => { if (outside(event)) onDismiss() }
    // Capture phase: a handler that stops the event further down must not keep the list open.
    document.addEventListener('mousedown', onDown, true)
    document.addEventListener('focusin', onFocusIn, true)
    return () => {
      document.removeEventListener('mousedown', onDown, true)
      document.removeEventListener('focusin', onFocusIn, true)
    }
  }, [ref, isOpen, onDismiss])
}
