// MenuPanel: the surface of one menu, with the keyboard of the WAI-ARIA menu pattern and nothing that places or
// opens it (Menu, ContextMenu and the submenu wrap it: they decide where it floats and when it closes). Drawn
// alone it is the in-flow menu of the component sheet.
//
// Keyboard (focus is on the panel itself or on an item):
//   Down / Up     next / previous item (wraps); Home / End first / last
//   a character   type-ahead on the labels; Space with a word in progress is part of the word
//   Left          in a submenu: back to its row (the submenu closes)
//   Tab           closes the whole menu and focus returns to where it came from; inside a row that holds its own
//                 controls (MenuRow) Tab moves between them first
//   Enter, Space  the focused item acts (a native button click); on the panel itself they move to the first item
//   Escape        is owned by the layer stack (escapeStack.ts), not here
// A greyed item is a normal stop for all of these. Every key that starts inside the panel stays inside it: a menu
// opened from a blocking dialog or from a lane of the timeline must not also be a key or a click for them (React
// events bubble out of a portal).
import {
  useEffect, useLayoutEffect, useMemo, useRef, useState,
  type HTMLAttributes, type KeyboardEvent as ReactKeyboardEvent, type ReactNode, type Ref,
} from 'react'
import { cx, useMergedRefs, useStableId } from '../base'
import { isolated } from './isolate'
import { MenuContext, type MenuContextValue, type MenuSize } from './MenuContext'
import { ownsArrowKeys, isTextEntry, tabbables } from './focus'
import {
  createSubmenuIntent, EMPTY_TYPEAHEAD, isTypeaheadKey, moveIndex, TYPEAHEAD_RESET_MS, typeahead, type Move, type TypeaheadState,
} from './menuModel'

export type MenuInitialFocus = 'none' | 'panel' | 'first' | 'last'

export interface MenuPanelProps extends Omit<HTMLAttributes<HTMLDivElement>, 'role'> {
  ref?: Ref<HTMLDivElement>
  /** The menu's name for assistive technology. */
  label?: string
  size?: MenuSize
  /** Keep a column for check marks / icons on every item, so labels line up (the items form works it out itself). */
  reserveMark?: boolean
  reserveIcon?: boolean
  /** 0 = a root menu, 1 and up = a submenu. */
  level?: number
  rootId?: string
  /** Where focus goes when the panel appears. */
  initialFocus?: MenuInitialFocus
  /** Close the whole menu tree (an item ran, Tab was pressed). */
  closeAll?: () => void
  /** Left in a submenu: close it and return to its row. */
  onExit?: () => void
  /** Tab from an item or the panel; default: closeAll. */
  onTab?: (shift: boolean) => void
  /** Re-place the panel after an inline group changed its size (a no-op for an in-flow panel). */
  relayout?: () => void
  children?: ReactNode
}

// A section's next-step button (on its reason line) is reached by the arrow keys like an item.
const ITEMS = '[role="menuitem"],[role="menuitemcheckbox"],[role="menuitemradio"],.ds-reason__next'

function itemsOf(panel: HTMLElement): HTMLElement[] {
  return [...panel.querySelectorAll<HTMLElement>(ITEMS)].filter((item) => item.closest('[role="menu"]') === panel && !item.hidden)
}

/** The item a move from a focused element lands on; from a control inside a row, the nearest item after / before it. */
function targetItem(items: readonly HTMLElement[], from: HTMLElement | null, move: Move): HTMLElement | undefined {
  const at = from ? items.indexOf(from) : -1
  if (at >= 0 || !from || (move !== 'next' && move !== 'previous')) return items[moveIndex(items.length, at, move)]
  const following = items.findIndex((item) => Boolean(from.compareDocumentPosition(item) & Node.DOCUMENT_POSITION_FOLLOWING))
  if (move === 'next') return items[following < 0 ? 0 : following]
  return items[following < 0 ? items.length - 1 : (following - 1 + items.length) % items.length]
}

export function MenuPanel({
  label, size = 'md', reserveMark = false, reserveIcon = false, level = 0, rootId, initialFocus = 'none',
  closeAll, onExit, onTab, relayout, className, children, onKeyDown, ref, ...rest
}: MenuPanelProps) {
  const own = useRef<HTMLDivElement | null>(null)
  const setRef = useMergedRefs<HTMLDivElement>(ref, own)
  const ownRootId = useStableId('ds-menu-root')
  const typed = useRef<TypeaheadState>(EMPTY_TYPEAHEAD)
  const [openId, setOpenId] = useState<string | null>(null)
  const [focusOnOpen, setFocusOnOpen] = useState(false)
  const intent = useMemo(() => createSubmenuIntent(
    (id) => { setFocusOnOpen(false); setOpenId(id) },
    () => setOpenId(null),
  ), [])
  useEffect(() => () => intent.cancel(), [intent])

  const context = useMemo<MenuContextValue>(() => ({
    size, reserveMark, reserveIcon, level, rootId: rootId ?? ownRootId,
    closeAll: closeAll ?? (() => {}),
    relayout: relayout ?? (() => {}),
    sub: {
      openId, focusOnOpen, intent,
      open: (id, focus) => { intent.settle(id); setFocusOnOpen(focus); setOpenId(id) },
      close: () => { intent.settle(null); setOpenId(null) },
    },
  }), [size, reserveMark, reserveIcon, level, rootId, ownRootId, closeAll, relayout, openId, focusOnOpen, intent])

  useLayoutEffect(() => {
    const panel = own.current
    if (!panel || initialFocus === 'none') return
    const items = itemsOf(panel)
    const first = initialFocus === 'first' ? items[0] : initialFocus === 'last' ? items[items.length - 1] : undefined
    ;(first ?? panel).focus({ preventScroll: true })
    // Only when the panel appears.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    onKeyDown?.(event)
    // Whatever starts inside a menu is the menu's (see the file comment).
    event.stopPropagation()
    if (event.defaultPrevented) return
    const panel = own.current
    if (!panel) return
    const target = event.target as HTMLElement
    const items = itemsOf(panel)
    const textual = isTextEntry(target)
    const focusItem = (item: HTMLElement | undefined) => { if (item) { event.preventDefault(); item.focus({ preventScroll: false }) } }
    switch (event.key) {
      case 'ArrowDown':
      case 'ArrowUp':
        if (ownsArrowKeys(target)) return
        focusItem(targetItem(items, target, event.key === 'ArrowDown' ? 'next' : 'previous'))
        return
      case 'Home':
      case 'End':
        if (textual) return
        focusItem(targetItem(items, target, event.key === 'Home' ? 'first' : 'last'))
        return
      case 'ArrowLeft':
        if (level > 0 && !textual) { event.preventDefault(); onExit?.() }
        return
      case 'Tab': {
        // Controls of a row take Tab among themselves; from an item (or the panel) it leaves the menu.
        const stops = tabbables(panel).filter((element) => !element.matches(ITEMS))
        const at = stops.indexOf(target)
        const next = at < 0 ? undefined : stops[at + (event.shiftKey ? -1 : 1)]
        event.preventDefault()
        if (next) next.focus()
        else (onTab ?? closeAll)?.(event.shiftKey)
        return
      }
      case 'Enter':
      case ' ':
        if (target === panel) { focusItem(items[0]); return }
        if (event.key === ' ' && !textual && Date.now() - typed.current.at < TYPEAHEAD_RESET_MS && typed.current.text) break
        return
      default:
        break
    }
    if (textual || items.length === 0) return
    if (!isTypeaheadKey(event)) return
    event.preventDefault()
    const labels = items.map((item) => item.dataset.dsText ?? item.querySelector('.ds-menu__label')?.textContent ?? item.textContent ?? '')
    const result = typeahead(labels, items.indexOf(target), typed.current, event.key, Date.now())
    typed.current = result.state
    if (result.index >= 0) items[result.index].focus()
  }

  return (
    <MenuContext.Provider value={context}>
      <div
        {...rest}
        ref={setRef}
        role="menu"
        aria-label={label}
        aria-orientation="vertical"
        tabIndex={-1}
        data-ds-menu-root={context.rootId}
        data-ds-menu-level={level}
        className={cx('ds-menu', `ds-menu--${size}`, className)}
        onKeyDown={handleKeyDown}
        // Presses and clicks inside a menu are not for what it was opened from (see isolate.ts).
        {...isolated<HTMLDivElement>({ ...rest, onContextMenu: (event) => { rest.onContextMenu?.(event); event.preventDefault() } })}
        onKeyUp={(event) => { rest.onKeyUp?.(event); event.stopPropagation() }}
      >
        {children}
      </div>
    </MenuContext.Provider>
  )
}
