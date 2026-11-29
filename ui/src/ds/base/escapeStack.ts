// Who owns Escape when floating things are stacked (a submenu over a menu over a popover over a dialog).
//
// Each open menu panel and non-modal popover registers here while it is open. A document listener in the CAPTURE
// phase gives Escape to the TOP entry only: it stops the key before the editor's global handlers and before a
// blocking dialog behind it (useBlockingOverlay would close the dialog too, because React events bubble out of a
// portal), and closes just that one layer. A blocking dialog or drawer keeps useBlockingOverlay's own Escape
// (its contract stays); it is below every entry of this stack by construction (menus and popovers float above
// dialogs, base.css layer order).

import { useEffect, useRef } from 'react'

interface Entry { close: () => void }
const stack: Entry[] = []
let installed = false

function onKeyDown(event: KeyboardEvent): void {
  if (event.key !== 'Escape' || event.defaultPrevented) return
  const top = stack[stack.length - 1]
  if (!top) return
  event.preventDefault()
  event.stopPropagation()
  top.close()
}

function install(): void {
  if (installed || typeof document === 'undefined') return
  installed = true
  document.addEventListener('keydown', onKeyDown, true)
}

/** While `active`, Escape closes this layer when it is the top one. */
export function useEscapeLayer(active: boolean, onEscape: () => void): void {
  const run = useRef(onEscape)
  run.current = onEscape
  useEffect(() => {
    if (!active) return
    install()
    const entry: Entry = { close: () => run.current() }
    stack.push(entry)
    return () => {
      const at = stack.indexOf(entry)
      if (at >= 0) stack.splice(at, 1)
    }
  }, [active])
}

/** For tests: how many layers are registered. */
export function escapeLayerCount(): number {
  return stack.length
}
