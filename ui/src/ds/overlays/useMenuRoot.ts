// What the ROOT of a menu tree needs, whether it opens from a button (Menu) or at a point (ContextMenu):
//  - Escape closes the top layer only (escapeStack), whichever element has focus;
//  - a press outside closes it (a button menu: the press goes on to what it hit, as for any drop-down; a context
//    menu has a backdrop instead, which swallows the press, as today's does);
//  - closing returns focus to where the menu came from, but only when focus is still inside the menu or lost
//    (a command that moved focus on purpose, or a press that moved it elsewhere, keeps it). The opener is
//    focused BEFORE the commands' own effects run, so a dialog that a command opens remembers the opener as the
//    place to return to (and not the item that is about to be removed).
import { useCallback, useRef } from 'react'
import { useDismiss, useStableId } from '../base'
import { useEscapeLayer } from './escapeStack'
import { restoreFocus } from './focus'

export type MenuCloseReason = 'select' | 'escape' | 'outside' | 'tab' | 'trigger' | 'empty'

export interface MenuRootOptions {
  open: boolean
  /** Ask the owner to close (it may be controlled). */
  onClose: (reason: MenuCloseReason) => void
  /** Where focus returns; for a button menu its trigger. */
  returnTo: () => HTMLElement | null | undefined
  /** A press on these does not count as outside (the trigger toggles itself). */
  insideTargets?: () => ReadonlyArray<Element | null | undefined>
  /** Close on a press outside (a button menu). A context menu's backdrop does it. */
  closeOnOutsidePress: boolean
}

export function useMenuRoot({ open, onClose, returnTo, insideTargets, closeOnOutsidePress }: MenuRootOptions) {
  const rootId = useStableId('ds-menu-root')
  const latest = useRef({ onClose, returnTo, insideTargets })
  latest.current = { onClose, returnTo, insideTargets }

  const close = useCallback((reason: MenuCloseReason) => {
    if (reason !== 'outside' && reason !== 'empty') {
      const active = document.activeElement
      const inMenu = active instanceof Element && active.closest(`[data-ds-menu-root="${rootId}"]`) !== null
      if (!active || active === document.body || inMenu) restoreFocus(latest.current.returnTo())
    }
    latest.current.onClose(reason)
  }, [rootId])

  useEscapeLayer(open, () => close('escape'))

  useDismiss(open && closeOnOutsidePress, {
    anchor: () => latest.current.insideTargets?.() ?? [],
    inside: (target) => target.closest(`[data-ds-menu-root="${rootId}"]`) !== null,
    onDismiss: () => close('outside'),
  })

  const closeAll = useCallback(() => close('select'), [close])
  const onTab = useCallback(() => close('tab'), [close])
  return { rootId, close, closeAll, onTab }
}
