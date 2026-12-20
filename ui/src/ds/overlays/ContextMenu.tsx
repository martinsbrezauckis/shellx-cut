// ContextMenu: the same menu, opened at the pointer by a right click, or at the focused element by the Menu key
// and Shift+F10. It is drawn while it is mounted: the caller keeps `{menu && <ContextMenu .../>}` as today's
// the shared overlay is used.
//
//   const context = useContextMenu<{ clipId: string }>()
//   <div {...context.bind({ clipId })}>...</div>
//   {context.state && <ContextMenu {...context.menuProps} label="Clip menu" items={clipItems(context.state.data)} />}
//
// "A menu FOR a thing is not built when the thing is missing" (GREYING.md P3, owner 2026-11-25): the caller does not
// mount a clip menu on an empty lane. Inside the menu:
//   - entries that do not apply are left out (`hidden`, or `false`); the dividers tidy themselves;
//   - a menu with nothing in it, or whose every item is greyed for the same reason, is NOT drawn: when the place has
//     a starting action (`starting`: Paste here, Add a track, Import) the menu holds just that; otherwise nothing is
//     drawn and `onEmpty` says why (the caller may speak the sentence). `onClose('empty')` follows, so the caller's
//     state is cleared at once.
// Opens at the pointer with its corner on it and stays inside the window (flips up and left at the edges); a press
// outside closes it and is NOT passed on (its backdrop takes it, as today); a right click elsewhere closes it and the
// browser then gives that click to the place under it, which can open its own menu.
import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type MouseEvent as ReactMouseEvent, type ReactNode } from 'react'
import type { GreyAnswer } from '../../lib/availability/types'
import { cx, Layer, layerClassName, placeFloating, scopeOf, useFloatingPosition, type PointAnchor } from '../base'
import { MenuPanel, type MenuInitialFocus } from './MenuPanel'
import type { MenuSize } from './MenuContext'
import { menuColumns, menuCommonGrey, renderEntries, usableCount, type MenuEntry, type MenuItemSpec } from './menuEntries'
import { isContextMenuKey } from './menuModel'
import { currentOpener } from './focus'
import { useMenuRoot, type MenuCloseReason } from './useMenuRoot'

export interface ContextMenuEmptyInfo {
  cause: 'no-items' | 'same-reason'
  /** For 'same-reason': the one answer that greys every item (its sentence is the person's words). */
  answer?: GreyAnswer
}

export interface ContextMenuProps {
  /** Where the pointer was (client coordinates). */
  at?: PointAnchor
  /** Or an element (opened from the keyboard): the menu opens under its start. */
  anchor?: Element | null
  /** The element the menu is FOR (what was right-clicked): the menu takes its colour scope, so a menu opened on the dark
   * monitor is dark in the Light theme too. Default: the anchor. */
  scopeElement?: Element | null
  items?: readonly MenuEntry[]
  children?: ReactNode
  /** What this place offers when nothing else applies (see the file comment). */
  starting?: MenuItemSpec
  /** The menu's name for assistive technology. */
  label?: string
  size?: MenuSize
  /** Opened by the keyboard: the first item takes focus. Opened by the pointer: the menu itself does. */
  openedBy?: 'pointer' | 'keyboard'
  /** Where focus returns when the menu closes; default: what had focus when it opened. */
  restoreFocusTo?: HTMLElement | null
  onClose: (reason: MenuCloseReason) => void
  onEmpty?: (info: ContextMenuEmptyInfo) => void
  reserveMark?: boolean
  reserveIcon?: boolean
  className?: string
  [attribute: `data-${string}`]: string | number | boolean | undefined
}

/** The default name of a context menu for assistive technology (a `label` replaces it). */
export const DEFAULT_CONTEXT_MENU_LABEL = 'Context menu'

export function ContextMenu({
  at, anchor, scopeElement, items, children, starting, label = DEFAULT_CONTEXT_MENU_LABEL, size = 'md', openedBy = 'pointer',
  restoreFocusTo, onClose, onEmpty, reserveMark, reserveIcon, className, ...dataAttributes
}: ContextMenuProps) {
  const [panel, setPanel] = useState<HTMLDivElement | null>(null)
  // What had focus when the menu opened (the layout effect of the first render reads it before the menu takes focus).
  const opener = useRef<HTMLElement | null | undefined>(undefined)
  if (opener.current === undefined) opener.current = currentOpener()

  const hasItemsForm = items !== undefined
  const usable = hasItemsForm ? usableCount(items) : 1
  const shared = hasItemsForm ? menuCommonGrey(items) : null
  // What is drawn: the entries; or just the starting action when the entries are nothing or one wall of the same grey.
  const useStarting = hasItemsForm && (usable === 0 || shared !== null) && starting !== undefined
  const drawn: readonly MenuEntry[] | undefined = useStarting ? [starting] : items
  const empty = hasItemsForm && !useStarting && (usable === 0 || shared !== null)

  const { rootId, close, closeAll, onTab } = useMenuRoot({
    open: !empty,
    onClose,
    returnTo: () => restoreFocusTo ?? opener.current,
    closeOnOutsidePress: false,
  })

  const told = useRef(false)
  useEffect(() => {
    if (!empty || told.current) return
    told.current = true
    onEmpty?.(shared ? { cause: 'same-reason', answer: shared } : { cause: 'no-items' })
    onClose('empty')
    // Once, when the menu turns out to be empty.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [empty])

  const point = useMemo<PointAnchor | null>(() => (at ? { x: at.x, y: at.y } : null), [at?.x, at?.y]) // eslint-disable-line react-hooks/exhaustive-deps
  const place = anchor ?? point
  useFloatingPosition(place, panel, { open: !empty && place !== null, side: 'bottom', align: 'start', limitHeight: true, slide: true })
  const relayout = useCallback(() => {
    if (panel && place) placeFloating(place, panel, { side: 'bottom', align: 'start', limitHeight: true, slide: true })
  }, [panel, place])

  if (empty) return null
  const columns = hasItemsForm && drawn ? menuColumns(drawn) : { reserveMark: Boolean(reserveMark), reserveIcon: Boolean(reserveIcon) }
  const scope = scopeOf(scopeElement ?? anchor ?? null)
  const initialFocus: MenuInitialFocus = openedBy === 'keyboard' ? 'first' : 'panel'
  return (
    <Layer>
      <div
        className={cx(layerClassName('menu'), 'ds-menu__backdrop')}
        data-ds-menu-backdrop=""
        // As today's backdrop: the press closes the menu and goes no further (the mouse down is the one that closes).
        onMouseDown={(event) => { event.preventDefault(); event.stopPropagation(); close('outside') }}
        onContextMenu={(event) => { event.preventDefault(); event.stopPropagation(); close('outside') }}
      />
      <MenuPanel
        {...dataAttributes}
        ref={setPanel}
        label={label}
        size={size}
        rootId={rootId}
        reserveMark={columns.reserveMark}
        reserveIcon={columns.reserveIcon}
        initialFocus={initialFocus}
        closeAll={closeAll}
        onTab={onTab}
        relayout={relayout}
        data-theme={scope.theme}
        className={cx(layerClassName('menu'), 'ds-menu--context', scope.media && 'ds-on-media', className)}
      >
        {hasItemsForm && drawn ? renderEntries(drawn) : children}
      </MenuPanel>
    </Layer>
  )
}

// ---------------------------------------------------------------- opening it

export interface ContextMenuState<D> {
  at?: PointAnchor
  anchor?: Element
  /** What was right-clicked (its colour scope goes to the menu). */
  source?: Element
  openedBy: 'pointer' | 'keyboard'
  /** What the place said about the thing it was opened on (`bind(data)`). */
  data: D
}

/** The state of a context menu and the handlers that open it: a right click opens it at the pointer, the Menu key and
 * Shift+F10 open it at the focused element. Spread `bind(data)` on the element (or the row) the menu is FOR; mount
 * `<ContextMenu {...menuProps} />` while `state` is set. */
export function useContextMenu<D = undefined>() {
  const [state, setState] = useState<ContextMenuState<D> | null>(null)
  const close = useCallback(() => setState(null), [])
  // On Windows the Menu key opens its menu on key UP with a contextmenu event after the key down we already handled.
  const keyboardAt = useRef(Number.NEGATIVE_INFINITY)
  const bind = useCallback((data: D) => ({
    onContextMenu: (event: ReactMouseEvent<HTMLElement>) => {
      event.preventDefault()
      event.stopPropagation()
      if (Date.now() - keyboardAt.current < 800) return
      setState({ at: { x: event.clientX, y: event.clientY }, source: event.currentTarget, openedBy: 'pointer', data })
    },
    onKeyDown: (event: ReactKeyboardEvent<HTMLElement>) => {
      if (event.defaultPrevented || !isContextMenuKey(event)) return
      event.preventDefault()
      event.stopPropagation()
      keyboardAt.current = Date.now()
      const target = event.target instanceof Element ? event.target : event.currentTarget
      setState({ anchor: target, source: target, openedBy: 'keyboard', data })
    },
  }), [])
  const menuProps = { at: state?.at, anchor: state?.anchor, scopeElement: state?.source, openedBy: state?.openedBy ?? ('pointer' as const), onClose: close }
  return { state, bind, close, menuProps }
}
