// Toolbar (design 8.1 Toolbar): a row (or column) of buttons that is ONE tab stop.
//
//   <Toolbar label="Timeline tools" size="sm">
//     <IconButton label="Razor" icon={<Icon name="split" />} pressed={razor} onClick={toggleRazor} />
//     <ToolbarSeparator />
//     <IconButton label="Zoom out" ... />
//   </Toolbar>
//
// role="toolbar" with a label and aria-orientation. Tab enters on the current button (the first,
// then the one last used) and leaves; Left / Right (Up / Down when vertical) move the focus, Home /
// End jump; the focus does not wrap (WAI-ARIA toolbar). A greyed button is still an item (it can be
// focused, so its reason shows). The items are found in the DOM (buttons, role=button, links,
// checkboxes), so a toolbar can hold today's plain buttons while a screen is being migrated; a
// segmented control, tabs or a radio group inside manage their own keys and are left alone. A text
// field inside takes its own keys. Exclusive tools (one of several tools) are buttons with
// aria-pressed, exactly one pressed. Its look does not depend on the size: buttons bring their own.

import { useEffect, useLayoutEffect, useRef, type HTMLAttributes, type KeyboardEvent, type FocusEvent, type Ref } from 'react'
import { cx, useMergedRefs } from '../base'
import { isRovingKey, isTypingTarget, nextRovingIndex, type Orientation } from './roving'

export interface ToolbarProps extends Omit<HTMLAttributes<HTMLDivElement>, 'role'> {
  ref?: Ref<HTMLDivElement>
  /** The toolbar's accessible name ("Timeline tools"). Or aria-labelledby. */
  label?: string
  orientation?: Orientation
}

const ITEM = 'button:not([role="tab"]):not([role="radio"]):not([data-ds-seg-option]), [role="button"], a[href], input[type="checkbox"]'

function itemsOf(root: HTMLElement): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>(ITEM)].filter((item) => item.getClientRects().length > 0 && !item.closest('[data-ds-roving-own]'))
}

export function Toolbar({ label, orientation = 'horizontal', className, children, onKeyDown, onFocus, ref, ...rest }: ToolbarProps) {
  const root = useRef<HTMLDivElement | null>(null)
  const merged = useMergedRefs<HTMLDivElement>(ref, root)
  const current = useRef<HTMLElement | null>(null)

  // One tab stop: the current item has tabindex 0, the others -1. Re-applied after every render of the
  // toolbar and whenever its content changes (a button that appears later must not become a second stop).
  const apply = () => {
    const element = root.current
    if (!element) return
    const items = itemsOf(element)
    if (items.length === 0) return
    if (!current.current || !items.includes(current.current)) current.current = items[0]
    for (const item of items) item.tabIndex = item === current.current ? 0 : -1
  }
  useLayoutEffect(apply)
  useEffect(() => {
    const element = root.current
    if (!element || typeof MutationObserver === 'undefined') return
    const observer = new MutationObserver(apply)
    observer.observe(element, { childList: true, subtree: true })
    return () => observer.disconnect()
  }, [])

  const focused = (event: FocusEvent<HTMLDivElement>) => {
    onFocus?.(event)
    const element = root.current
    const target = event.target as HTMLElement
    if (!element || !element.contains(target)) return
    const items = itemsOf(element)
    const item = items.find((candidate) => candidate === target || candidate.contains(target))
    if (item && item !== current.current) {
      current.current = item
      for (const other of items) other.tabIndex = other === item ? 0 : -1
    }
  }
  const keys = (event: KeyboardEvent<HTMLDivElement>) => {
    onKeyDown?.(event)
    const element = root.current
    if (!element || event.defaultPrevented || isTypingTarget(event.target) || !isRovingKey(event.key, orientation)) return
    if (event.altKey || event.ctrlKey || event.metaKey) return
    const target = event.target as HTMLElement
    if (!element.contains(target)) return // an overlay opened from a button reaches here through the React tree
    const items = itemsOf(element)
    const here = items.findIndex((item) => item === target)
    if (here < 0) return
    const next = nextRovingIndex(event.key, here, items.length, { orientation, wrap: false })
    if (next === null) return
    event.preventDefault()
    items[next].focus()
  }
  return (
    <div {...rest} ref={merged} role="toolbar" aria-label={label} aria-orientation={orientation} className={cx('ds-toolbar', orientation === 'vertical' && 'ds-toolbar--vertical', className)} onKeyDown={keys} onFocus={focused}>
      {children}
    </div>
  )
}

/** A hairline between groups of a toolbar. Decorative. */
export function ToolbarSeparator({ className }: { className?: string }) {
  return <span className={cx('ds-toolbar__sep', className)} role="separator" aria-hidden="true" />
}
