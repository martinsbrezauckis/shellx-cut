// Menu: a list of commands that opens from a button (Export options, More, Automate).
//
//   <Menu trigger={<Button>Export</Button>} items={[
//     { label: 'Current frame', icon: <Image />, onSelect: exportFrame },
//     { type: 'separator' },
//     { label: 'Delete render', danger: true, availability: noRender, onSelect: remove },
//   ]} />
//
// What it takes from the trigger: the trigger is an element (cloned: it must forward `ref` and spread its props on
// its button, as every shared control does) or a function that gets the props and draws the button. The menu adds
// aria-haspopup, aria-expanded and aria-controls, opens on a click, on Enter and Space, and on Arrow Down (first
// item) or Arrow Up (last item); a pointer open leaves no item highlighted (the first Down does it).
//
// The owner's rules, built in:
//   - a menu with nothing to offer does not open (`onEmpty` tells the caller);
//   - a menu whose every item is greyed for the SAME reason greys its TRIGGER with that one sentence and does not
//     open (GREYING.md P5): the trigger takes it as `availability` (the shared Button does), or a function trigger
//     reads `props.availability`; a trigger that has its own `availability` keeps it;
//   - a greyed item stays in place, focusable, with its reason as a second line; Enter explains and the menu stays.
//
// Closing: Escape (top layer only), a click on an item (unless keepOpen), Tab, a press outside. Focus returns to
// the trigger for all of them but the press outside.
import {
  cloneElement, isValidElement, useCallback, useMemo, useRef, useState,
  type KeyboardEvent as ReactKeyboardEvent, type MouseEvent as ReactMouseEvent, type ReactElement, type ReactNode, type Ref,
} from 'react'
import { announceReason } from '../../lib/availability/controlRegistry'
import { greyedPart } from '../../lib/availability/greyRules'
import type { ControlAnswer } from '../../lib/availability/types'
import {
  composeHandlers, cx, Layer, layerClassName, mergeIds, placeFloating, scopeOf, useFloatingPosition, useMergedRefs, useStableId,
  type Align, type Side,
} from '../base'
import { MenuPanel, type MenuInitialFocus } from './MenuPanel'
import type { MenuSize } from './MenuContext'
import { menuColumns, menuCommonGrey, renderEntries, usableCount, type MenuEntry } from './menuEntries'
import { useMenuRoot, type MenuCloseReason } from './useMenuRoot'
import { useControllable } from './useControllable'

/** What the menu gives its trigger. */
export interface MenuTriggerProps {
  ref: Ref<HTMLElement>
  id: string
  'aria-haspopup': 'menu'
  'aria-expanded': boolean
  'aria-controls': string | undefined
  onClick: (event: ReactMouseEvent<HTMLElement>) => void
  onKeyDown: (event: ReactKeyboardEvent<HTMLElement>) => void
  /** Set when every item of the menu is greyed for one reason (the trigger greys itself with it), unless the trigger has its own. */
  availability?: ControlAnswer
  'data-ds-menu-open'?: 'true'
}

export interface MenuEmptyInfo { cause: 'no-items' }

export interface MenuProps {
  trigger: ReactElement<Record<string, unknown>> | ((props: MenuTriggerProps) => ReactNode)
  /** The entries (see menuEntries.tsx), or draw the parts yourself as children (MenuItem, MenuSeparator, MenuGroup...). */
  items?: readonly MenuEntry[]
  children?: ReactNode
  /** The menu's name; default: it is named by its trigger. */
  label?: string
  open?: boolean
  defaultOpen?: boolean
  onOpenChange?: (open: boolean, reason: MenuCloseReason) => void
  size?: MenuSize
  side?: Side
  align?: Align
  /** Children form only: keep a column for check marks / icons (the items form works it out). */
  reserveMark?: boolean
  reserveIcon?: boolean
  /** The menu was asked to open and has nothing to show. */
  onEmpty?: (info: MenuEmptyInfo) => void
  className?: string
  'data-cut-menu'?: string
  [attribute: `data-${string}`]: string | number | boolean | undefined
}

export function Menu({
  trigger, items, children, label, open, defaultOpen = false, onOpenChange, size = 'md', side = 'bottom', align = 'start',
  reserveMark, reserveIcon, onEmpty, className, ...dataAttributes
}: MenuProps) {
  const reasonRef = useRef<MenuCloseReason>('select')
  const [isOpen, setOpenState] = useControllable(open, defaultOpen, (value) => onOpenChange?.(value, value ? 'trigger' : reasonRef.current))
  const [triggerElement, setTriggerElement] = useState<HTMLElement | null>(null)
  const [panel, setPanel] = useState<HTMLDivElement | null>(null)
  const startFocus = useRef<MenuInitialFocus>('panel')
  const triggerId = useStableId('ds-menu-trigger')
  const panelId = useStableId('ds-menu')

  const entries = items
  const hasItemsForm = entries !== undefined
  const usable = hasItemsForm ? usableCount(entries) : 1
  const shared = hasItemsForm ? menuCommonGrey(entries) : null
  const columns = useMemo(() => (hasItemsForm ? menuColumns(entries) : { reserveMark: Boolean(reserveMark), reserveIcon: Boolean(reserveIcon) }), [hasItemsForm, entries, reserveMark, reserveIcon])

  const elementTrigger = isValidElement(trigger) ? trigger : null
  const triggerOwn = elementTrigger?.props.availability as ControlAnswer | undefined
  const triggerGreyed = Boolean(triggerOwn && greyedPart(triggerOwn))
  // A trigger that is a component takes the shared reason as its availability; a plain element (a bare <button>) cannot.
  const triggerTakesAvailability = elementTrigger === null || typeof elementTrigger.type !== 'string'
  const sharedForTrigger = !triggerOwn && shared ? { ...shared } : undefined
  const blocked = triggerGreyed || Boolean(sharedForTrigger) || usable === 0

  const request = useCallback((next: boolean, reason: MenuCloseReason = 'trigger') => {
    reasonRef.current = reason
    setOpenState(next)
  }, [setOpenState])
  const { rootId, closeAll, onTab } = useMenuRoot({
    open: isOpen && !blocked,
    onClose: (reason) => request(false, reason),
    returnTo: () => triggerElement,
    insideTargets: () => [triggerElement],
    closeOnOutsidePress: true,
  })

  const shown = isOpen && !blocked && triggerElement !== null
  useFloatingPosition(triggerElement, panel, { open: shown, side, align, limitHeight: true })
  const relayout = useCallback(() => {
    if (panel && triggerElement) {
      // An inline group changed the panel's size: the observer places it again on the next frame; do it now so the
      // group can be scrolled into view in the same frame.
      placeFloating(triggerElement, panel, { side, align, limitHeight: true })
    }
  }, [panel, triggerElement, side, align])

  const mergedRef = useMergedRefs<HTMLElement>(
    elementTrigger ? (elementTrigger.props.ref as Ref<HTMLElement> | undefined) : undefined,
    setTriggerElement,
  )
  const openFrom = (mode: MenuInitialFocus) => {
    if (blocked) {
      if (usable === 0) onEmpty?.({ cause: 'no-items' })
      // A trigger that cannot show the shared reason itself says it (the app's announcement): never a dead click.
      else if (sharedForTrigger && !triggerTakesAvailability) announceReason(sharedForTrigger)
      return
    }
    startFocus.current = mode
    request(true)
  }
  const triggerProps: MenuTriggerProps = {
    ref: mergedRef,
    id: triggerId,
    'aria-haspopup': 'menu',
    'aria-expanded': shown,
    'aria-controls': shown ? panelId : undefined,
    onClick: (event) => {
      if (isOpen) { request(false, 'trigger'); return }
      // A click made by the keyboard (Enter, Space) has no pointer position: its first item takes focus.
      openFrom(event.detail === 0 ? 'first' : 'panel')
    },
    onKeyDown: (event) => {
      if (event.defaultPrevented) return
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        if (blocked) return
        event.preventDefault()
        if (shown) panel?.querySelector<HTMLElement>('[role^="menuitem"]')?.focus()
        else openFrom(event.key === 'ArrowDown' ? 'first' : 'last')
      }
    },
    ...(sharedForTrigger && triggerTakesAvailability ? { availability: sharedForTrigger } : {}),
    ...(shown ? { 'data-ds-menu-open': 'true' as const } : {}),
  }

  let triggerNode: ReactNode
  if (elementTrigger) {
    const theirs = elementTrigger.props as { onClick?: (event: ReactMouseEvent<HTMLElement>) => void; onKeyDown?: (event: ReactKeyboardEvent<HTMLElement>) => void; id?: string }
    triggerNode = cloneElement(elementTrigger, {
      ...triggerProps,
      id: theirs.id ?? triggerProps.id,
      onClick: composeHandlers(theirs.onClick, triggerProps.onClick),
      onKeyDown: composeHandlers(theirs.onKeyDown, triggerProps.onKeyDown),
    })
  } else {
    triggerNode = (trigger as (props: MenuTriggerProps) => ReactNode)(triggerProps)
  }

  const scope = scopeOf(triggerElement)
  const labelledBy = label ? undefined : mergeIds((elementTrigger?.props.id as string | undefined) ?? triggerId)
  return (
    <>
      {triggerNode}
      {shown ? (
        <Layer>
          <MenuPanel
            {...dataAttributes}
            ref={setPanel}
            id={panelId}
            label={label}
            aria-labelledby={labelledBy}
            size={size}
            rootId={rootId}
            reserveMark={columns.reserveMark}
            reserveIcon={columns.reserveIcon}
            initialFocus={startFocus.current}
            closeAll={closeAll}
            onTab={onTab}
            relayout={relayout}
            data-theme={scope.theme}
            className={cx(layerClassName('menu'), scope.media && 'ds-on-media', className)}
          >
            {hasItemsForm ? renderEntries(entries) : children}
          </MenuPanel>
        </Layer>
      ) : null}
    </>
  )
}
