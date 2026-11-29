// Split button (design 8.1 Split button): a default action plus a caret that opens related choices
// (Export). Two controls that share one outline, EACH with its own availability: the action can be
// greyed while the choices still open, and the other way round.
//
//   <SplitButton variant="secondary" availability={exportAnswer} onClick={exportNow} menuLabel="Export options"
//     menuOpen={open} onMenuOpenChange={setOpen} menuId="export-menu" menuRef={caretRef}>Export</SplitButton>
//
// With `menuItems` the split button draws the choices itself: the overlays family's Menu, opened from the caret
// and aligned to its end (Escape, a press outside, Tab and a command close it and the focus returns to the caret;
// a greyed caret opens nothing and says why). Without `menuItems` it does not draw a menu: the caller's own Menu
// anchors to `menuRef` or to the whole group via `groupRef`, and the split owns the caret's semantics
// (aria-haspopup="menu", aria-expanded, aria-controls, its own name) and the keys. Either way: Enter / Space on the
// action runs it; Down arrow or Alt+Down on EITHER part asks to open the menu; the caret's click toggles it. When
// the menu part is greyed, Down arrow clicks it, so the refusal explains itself.
// Every native prop goes to the action button; the caret's native props are `menuProps`.

import { useCallback, useRef, type KeyboardEvent, type MouseEvent, type Ref } from 'react'
import { ChevronDown } from 'lucide-react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, useMergedRefs } from '../base'
import { Menu, type MenuTriggerProps } from '../overlays/Menu'
import type { MenuEntry } from '../overlays/menuEntries'
import { Button, type ButtonProps } from './Button'
import { IconButton, type IconButtonProps } from './IconButton'

export const DEFAULT_MENU_LABEL = 'More options'

export interface SplitButtonProps extends Omit<ButtonProps, 'pressed' | 'iconRight' | 'block' | 'variant' | 'size'> {
  /** Default `secondary`; `primary` when it is the primary action of the view. */
  variant?: 'secondary' | 'primary'
  size?: 'sm' | 'md' | 'lg'
  /** The caret's accessible name ("Export options"). Default "More options". */
  menuLabel?: string
  menuOpen?: boolean
  /** Asked to open (true) or to toggle closed (false): the caret's click, Down arrow, Alt+Down. */
  onMenuOpenChange?: (open: boolean) => void
  /** The menu part's own answer. */
  menuAvailability?: ControlAnswer
  menuId?: string
  /** The caret button (anchor for the menu). */
  menuRef?: Ref<HTMLButtonElement>
  /** The whole split (outline), another anchor for the menu. */
  groupRef?: Ref<HTMLDivElement>
  menuTooltip?: string
  /** The choices: draws the overlays family's Menu from the caret (see the file comment). */
  menuItems?: readonly MenuEntry[]
  /** The menu's accessible name; default: named by the caret. */
  menuListLabel?: string
  /** Every item of the menu is gone or there is nothing to show. */
  onMenuEmpty?: () => void
  /** Native attributes and `data-cut-*` hooks of the caret. */
  menuProps?: Omit<IconButtonProps, 'label' | 'icon' | 'glyph' | 'size' | 'variant' | 'availability' | 'pressed' | 'ref' | 'className'>
}

export function SplitButton({
  variant = 'secondary', size = 'md', menuLabel = DEFAULT_MENU_LABEL, menuOpen, onMenuOpenChange, menuAvailability, menuId, menuRef, groupRef,
  menuTooltip, menuProps, menuItems, menuListLabel, onMenuEmpty, className, onKeyDown, children, ...rest
}: SplitButtonProps) {
  const caret = useRef<HTMLButtonElement | null>(null)
  const caretRef = useMergedRefs<HTMLButtonElement>(menuRef, caret)
  const hasMenu = menuItems !== undefined
  const menuBlocked = Boolean(menuAvailability && menuAvailability.state !== 'ready')
  const requestOpen = (event: KeyboardEvent<HTMLElement>) => {
    if (event.key !== 'ArrowDown' || event.defaultPrevented) return false
    event.preventDefault()
    if (menuBlocked) caret.current?.click() // the greyed caret explains itself
    else if (hasMenu) {
      // The drawn menu opens from the caret's own key handling (first item focused): hand it the key.
      caret.current?.focus()
      caret.current?.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true }))
    } else onMenuOpenChange?.(true)
    return true
  }
  const { onClick: caretClick, onKeyDown: caretKeys, ...caretRest } = menuProps ?? {}
  const menuTrigger = useRef<MenuTriggerProps | null>(null)
  // One stable ref for the caret: the Menu's trigger ref, the caller's `menuRef` and our own.
  const attachCaret = useCallback((element: HTMLButtonElement | null) => {
    caretRef(element)
    const target = menuTrigger.current?.ref
    if (typeof target === 'function') target(element)
    else if (target) (target as { current: HTMLElement | null }).current = element
  }, [caretRef])
  const caretButton = (extra: Partial<MenuTriggerProps> = {}) => {
    menuTrigger.current = extra.ref ? (extra as MenuTriggerProps) : null
    return (
      <IconButton
        {...caretRest}
        data-cut-part="menu"
        ref={attachCaret}
        label={menuLabel}
        tooltip={menuTooltip}
        icon={<ChevronDown />}
        size={size}
        variant={variant}
        availability={menuAvailability ?? extra.availability}
        className="ds-split__caret"
        aria-haspopup="menu"
        aria-expanded={hasMenu ? extra['aria-expanded'] ?? false : menuOpen ?? false}
        aria-controls={hasMenu ? extra['aria-controls'] : menuId}
        id={extra.id ?? caretRest.id}
        {...(hasMenu && extra['data-ds-menu-open'] ? { 'data-ds-menu-open': 'true' } : {})}
        onClick={(event: MouseEvent<HTMLButtonElement>) => {
          caretClick?.(event)
          if (event.defaultPrevented) return
          if (hasMenu) extra.onClick?.(event)
          else onMenuOpenChange?.(!menuOpen)
        }}
        onKeyDown={(event: KeyboardEvent<HTMLButtonElement>) => {
          caretKeys?.(event)
          if (requestOpenFromCaret(event)) return
          if (hasMenu && !menuBlocked) extra.onKeyDown?.(event)
        }}
      />
    )
  }
  const requestOpenFromCaret = (event: KeyboardEvent<HTMLElement>) => {
    // On the caret itself the menu's own handler opens it; only the non-drawn form and the greyed case are ours.
    if (event.key !== 'ArrowDown' || event.defaultPrevented) return false
    if (hasMenu && !menuBlocked) return false
    event.preventDefault()
    if (menuBlocked) caret.current?.click()
    else onMenuOpenChange?.(true)
    return true
  }
  return (
    <div ref={groupRef} role="group" className={cx('ds-split', `ds-split--${variant}`, `ds-split--${size}`)} data-ds-split="">
      <Button
        {...rest}
        data-cut-part="action"
        variant={variant}
        size={size}
        className={cx('ds-split__main', className)}
        onKeyDown={(event: KeyboardEvent<HTMLButtonElement>) => { onKeyDown?.(event); requestOpen(event) }}
      >
        {children}
      </Button>
      {hasMenu ? (
        <Menu
          items={menuItems}
          label={menuListLabel}
          align="end"
          open={menuOpen === undefined ? undefined : menuOpen}
          onOpenChange={(open) => onMenuOpenChange?.(open)}
          onEmpty={onMenuEmpty}
          trigger={(props) => caretButton(props)}
        />
      ) : caretButton()}
    </div>
  )
}
