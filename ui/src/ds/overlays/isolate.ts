// A floating surface is drawn in the layer root, but React events still bubble through the React tree to whatever
// rendered it: the lane of the timeline that opened a clip menu, the row that opened a popover. A press or a click
// inside a menu, popover, dialog or drawer is not for them (a clip menu item must not also select the clip under
// it). `isolated(props)` gives the handlers that stop the pointer events at the surface; the caller's own handlers
// of the same names still run first. (Key events are handled by each surface: menus and popovers stop them, a
// blocking dialog stops them through useBlockingOverlay.)
import type { DOMAttributes, SyntheticEvent } from 'react'

const NAMES = ['onMouseDown', 'onMouseUp', 'onPointerDown', 'onPointerUp', 'onClick', 'onDoubleClick', 'onContextMenu'] as const
type Name = typeof NAMES[number]

export function isolated<E extends Element>(own: Partial<Pick<DOMAttributes<E>, Name>> = {}): Pick<DOMAttributes<E>, Name> {
  const out: Record<string, (event: SyntheticEvent<E>) => void> = {}
  for (const name of NAMES) {
    const theirs = own[name] as ((event: SyntheticEvent<E>) => void) | undefined
    out[name] = (event) => {
      theirs?.(event)
      event.stopPropagation()
    }
  }
  return out as Pick<DOMAttributes<E>, Name>
}
