// The parts a menu is made of: MenuItem (command, check mark, radio), MenuSeparator, MenuLabel (a section
// overline), MenuRow (a row that holds its own controls: an inline editor), MenuGroup (an inline disclosure that
// opens its items under the row, as today's clip menu does for Audio, Speed, Replace) and MenuSubmenu (a flyout
// that opens beside the row, on Right and on hover after a short delay).
//
// A greyed item (`availability` from useControl, GREYING.md section 6): aria-disabled, never `disabled`, so it
// stays focusable; its reason is its SECOND LINE (reason place `menu`); Enter, Space and a click explain and never
// act and never close the menu; the line is stressed for a moment so the refusal is seen. Everything the
// availability hook does for a button it does here (useControlAvailability: one call wires the element).
import { Check, ChevronDown, ChevronRight, ChevronUp, Circle } from 'lucide-react'
import {
  useCallback, useContext, useLayoutEffect, useRef, useState,
  type ButtonHTMLAttributes, type FocusEvent as ReactFocusEvent,
  type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent, type ReactNode, type Ref,
} from 'react'
import { greyedPart, groupReasonId } from '../../lib/availability/greyRules'
import type { ControlAnswer } from '../../lib/availability/types'
import { composeHandlers, cx, useStableId, useControlAvailability, useMergedRefs, Layer, layerClassName, scopeOf, useFloatingPosition, ReasonLine, reasonStep, type ReasonNext } from '../base'
import { Kbd } from '../controls/Kbd'
import { MenuContext, MenuSectionContext, useMenuContext, type MenuContextValue } from './MenuContext'
import { MenuPanel } from './MenuPanel'
import { useControllable } from './useControllable'
import { useEscapeLayer } from './escapeStack'
import { useExplainFlash } from './useExplainFlash'

export interface MenuItemProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'role' | 'onSelect' | 'children'> {
  ref?: Ref<HTMLButtonElement>
  /** The label. A long one is cut with an ellipsis; its full text is the item's title while it is cut. */
  children: ReactNode
  /** The text type-ahead matches, when the label is not a plain string. */
  textValue?: string
  icon?: ReactNode
  /** Shown right-aligned as a key cap, as the toolbar and the keyboard use it ("Ctrl+C"). */
  shortcut?: string
  /** Defined = a check item (menuitemcheckbox); with `radio`, a radio item (menuitemradio). */
  checked?: boolean
  radio?: boolean
  /** A destructive command: red; the caller puts it last, after a separator. */
  danger?: boolean
  /** Drawn after the label (a chevron of a group or a submenu). */
  trailing?: ReactNode
  availability?: ControlAnswer
  /** Do not close the menu after the command ran (it closes by default; `event.preventDefault()` in onSelect keeps it open too). */
  keepOpen?: boolean
  /** The command. Not called while the item is greyed. */
  onSelect?: (event: ReactMouseEvent<HTMLButtonElement>) => void
}

export function MenuItem({
  children, textValue, icon, shortcut, checked, radio, danger, trailing, availability, keepOpen, onSelect,
  className, title, onClick, onPointerMove, onPointerEnter, onFocus, ref, ...rest
}: MenuItemProps) {
  const menu = useMenuContext()
  const section = useContext(MenuSectionContext)
  // Inside a section that is greyed for one reason the section's answer is the item's: its line is the reason.
  if (section) availability = { ...section.answer, group: section.id } as ControlAnswer
  const role = radio ? 'menuitemradio' : checked !== undefined ? 'menuitemcheckbox' : 'menuitem'
  const grey = availability ? greyedPart(availability) : null
  const labelRef = useRef<HTMLSpanElement>(null)
  const [clipped, setClipped] = useState(false)
  const { explained, captureProps } = useExplainFlash(Boolean(grey))
  const measure = () => {
    const label = labelRef.current
    if (label) setClipped(label.scrollWidth > label.clientWidth)
  }

  const handleClick = (event: ReactMouseEvent<HTMLButtonElement>) => {
    onClick?.(event)
    if (event.defaultPrevented) return
    onSelect?.(event)
    if (!keepOpen && !event.defaultPrevented) menu.closeAll()
  }
  const handleMove = (event: ReactPointerEvent<HTMLButtonElement>) => {
    // The pointer takes the highlight, but only a real movement does: a list that scrolls under a still pointer
    // (arrow keys) must not steal the focus. (The caller's handler runs AFTER this: a submenu row schedules its own
    // open there, and the "left for another item" cancel above must not undo it.)
    if (event.pointerType !== 'touch' && (event.movementX !== 0 || event.movementY !== 0) && document.activeElement !== event.currentTarget) {
      event.currentTarget.focus({ preventScroll: true })
      menu.sub.intent.enterOther()
    }
    onPointerMove?.(event)
  }
  const handleFocus = (event: ReactFocusEvent<HTMLButtonElement>) => {
    onFocus?.(event)
    measure()
  }

  const av = useControlAvailability(
    { availability, reason: 'menu' },
    {
      type: 'button' as const,
      role,
      tabIndex: -1,
      'aria-checked': checked === undefined ? undefined : checked,
      'data-ds-text': textValue,
      'data-cut-part': 'item',
      ...rest,
      title: title ?? (clipped ? textValue ?? (typeof children === 'string' ? children : undefined) : undefined),
      onClick: handleClick,
      onPointerMove: handleMove,
      onFocus: handleFocus,
      onPointerEnter: composeHandlers(onPointerEnter, measure),
      // A refused click or key stresses the reason line (the hook explains; the line is already on screen).
      ...captureProps,
      'data-ds-explained': explained ? 'true' : undefined,
      ref,
    },
  )
  const showMark = checked !== undefined || menu.reserveMark
  const showIcon = Boolean(icon) || menu.reserveIcon
  return (
    <button
      {...av.props}
      className={cx(
        'ds-menu__item', 'ds-focusable', 'ds-focusable--inset', 'ds-greyable',
        danger && 'ds-menu__item--danger', Boolean(av.reason) && 'ds-menu__item--reason', className,
      )}
    >
      {showMark ? <span className="ds-menu__mark" aria-hidden="true">{checked ? (radio ? <Circle className="ds-icon ds-icon--sm ds-menu__dot" fill="currentColor" /> : <Check className="ds-icon ds-icon--sm" />) : null}</span> : null}
      {showIcon ? <span className="ds-menu__icon" aria-hidden="true">{icon}</span> : null}
      <span className="ds-menu__text">
        <span ref={labelRef} className="ds-menu__label">{children}</span>
        {av.reason}
      </span>
      {shortcut ? <Kbd keys={shortcut} className="ds-menu__key" /> : null}
      {trailing}
    </button>
  )
}

export function MenuSeparator({ className }: { className?: string }) {
  return <div role="separator" className={cx('ds-menu__sep', className)} />
}

/** A section overline ("Clipboard", "Source"). Decoration for the eyes and a plain text for assistive technology. */
export function MenuLabel({ children, className }: { children: ReactNode; className?: string }) {
  return <div role="presentation" className={cx('ds-menu__section', className)}>{children}</div>
}

/** A row that holds its own controls (a speed field with its Apply button, a rename field with its swatches).
 * Not a menu item: Tab moves between its controls, the arrow keys of a text field stay with the field. */
export function MenuRow({ label, children, className, ...rest }: { label: string; children: ReactNode; className?: string } & Omit<React.HTMLAttributes<HTMLDivElement>, 'children'>) {
  return <div {...rest} role="group" aria-label={label} className={cx('ds-menu__row', className)}>{children}</div>
}

export interface MenuSectionProps {
  /** An overline above the section (optional). */
  label?: ReactNode
  /** The ONE answer that greys every item of the section (from useControl or greyAnswer). Ready or absent: the items are drawn as they are. */
  availability?: ControlAnswer
  /** The section's id: the id of its line is groupReasonId(id) (data-cut-availability-group). Default: generated. */
  id?: string
  /** Offer the rule's next step as a button on the line (it closes the menu after it ran). */
  onNext?: ReasonNext
  children: ReactNode
}

/** Items that are greyed for the SAME reason while the rest of the menu works (the Export menu without the video
 * tools: seven items, one sentence). The reason is drawn ONCE, at the top of the section, with the rule's next step
 * as a real button where the place asks for it; the items stay in place, focusable, described by that line (the base
 * layer's group answer) and show no second line of their own. A section whose answer is ready draws only its items. */
export function MenuSection({ label, availability, id, onNext, children }: MenuSectionProps) {
  const menu = useMenuContext()
  const own = useStableId('ds-menu-section')
  const sectionId = id ?? own
  const grey = availability ? greyedPart(availability) : null
  const step = grey ? reasonStep(grey, onNext) : null
  const textLabel = typeof label === 'string' ? label : undefined
  return (
    <MenuSectionContext.Provider value={grey && availability ? { id: sectionId, answer: availability } : null}>
      <div role="group" aria-label={textLabel} className="ds-menu__section-group" data-cut-part="section">
        {label ? <MenuLabel>{label}</MenuLabel> : null}
        {grey ? <ReasonLine answer={grey} id={groupReasonId(sectionId)} group={sectionId} className="ds-reason--menu-section" onNext={step ? () => { step.run(); menu.closeAll() } : undefined} /> : null}
        {children}
      </div>
    </MenuSectionContext.Provider>
  )
}

export interface MenuGroupProps extends Omit<MenuItemProps, 'children' | 'trailing' | 'keepOpen' | 'onSelect' | 'checked' | 'radio' | 'shortcut'> {
  label: ReactNode
  open?: boolean
  defaultOpen?: boolean
  onOpenChange?: (open: boolean) => void
  children: ReactNode
}

/** An inline disclosure: the row opens its items under itself, inside the same menu (the menu grows, then scrolls
 * inside the window). A greyed group does not open and shows its reason like any greyed item. */
export function MenuGroup({ label, open, defaultOpen = false, onOpenChange, availability, children, ...rest }: MenuGroupProps) {
  const menu = useMenuContext()
  const [isOpen, setOpen] = useControllable(open, defaultOpen, onOpenChange)
  const grey = availability ? greyedPart(availability) : null
  const shown = isOpen && !grey
  const groupId = useStableId('ds-menu-group')
  const groupRef = useRef<HTMLDivElement>(null)
  const textLabel = typeof label === 'string' ? label : rest.textValue
  // The menu grew: place it again (it may now reach below the window) and show the new rows.
  const latestMenu = useRef(menu)
  latestMenu.current = menu
  useLayoutEffect(() => {
    if (!shown) return
    latestMenu.current.relayout()
    groupRef.current?.scrollIntoView({ block: 'nearest' })
  }, [shown])
  return (
    <>
      <MenuItem
        data-cut-part="group"
        {...rest}
        availability={availability}
        aria-expanded={shown}
        aria-controls={shown ? groupId : undefined}
        keepOpen
        onSelect={() => setOpen(!isOpen)}
        trailing={shown ? <ChevronUp className="ds-icon ds-icon--sm ds-menu__chevron" aria-hidden="true" /> : <ChevronDown className="ds-icon ds-icon--sm ds-menu__chevron" aria-hidden="true" />}
      >{label}</MenuItem>
      {shown ? <div ref={groupRef} id={groupId} role="group" aria-label={textLabel} className="ds-menu__group">{children}</div> : null}
    </>
  )
}

export interface MenuSubmenuProps extends Omit<MenuGroupProps, 'open' | 'defaultOpen' | 'onOpenChange'> {}

/** A flyout: opens beside its row on Right, Enter, Space and click, and on hover after a short delay; Left or Escape
 * closes it and returns to the row. Its panel is a menu of its own. */
export function MenuSubmenu({ label, availability, children, ...rest }: MenuSubmenuProps) {
  const menu = useMenuContext()
  const id = useStableId('ds-submenu')
  const [trigger, setTrigger] = useState<HTMLButtonElement | null>(null)
  const grey = availability ? greyedPart(availability) : null
  const open = menu.sub.openId === id && !grey
  const { onKeyDown, onPointerMove, onPointerLeave, ref, ...itemRest } = rest
  const triggerRef = useMergedRefs<HTMLButtonElement>(ref, setTrigger)
  const textLabel = typeof label === 'string' ? label : rest.textValue
  return (
    <>
      <MenuItem
        data-cut-part="submenu"
        {...itemRest}
        ref={triggerRef}
        availability={availability}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        keepOpen
        onSelect={(event) => { if (open) menu.sub.close(); else menu.sub.open(id, event.detail === 0) }}
        onKeyDown={(event) => {
          onKeyDown?.(event)
          if (event.defaultPrevented || event.key !== 'ArrowRight' || grey) return
          event.preventDefault()
          event.stopPropagation()
          menu.sub.open(id, true)
        }}
        onPointerMove={(event) => {
          onPointerMove?.(event)
          if (!grey && event.pointerType !== 'touch') menu.sub.intent.enterItem(id)
        }}
        onPointerLeave={(event) => {
          onPointerLeave?.(event)
          menu.sub.intent.leaveItem(id)
        }}
        trailing={<ChevronRight className="ds-icon ds-icon--sm ds-menu__chevron" aria-hidden="true" />}
      >{label}</MenuItem>
      {open && trigger ? <SubmenuSurface id={id} label={textLabel} anchor={trigger} parent={menu}>{children}</SubmenuSurface> : null}
    </>
  )
}

function SubmenuSurface({ id, label, anchor, parent, children }: { id: string; label?: string; anchor: HTMLButtonElement; parent: MenuContextValue; children: ReactNode }) {
  const [panel, setPanel] = useState<HTMLDivElement | null>(null)
  useFloatingPosition(anchor, panel, { open: true, side: 'right', align: 'start', limitHeight: true })
  const leave = useCallback(() => { parent.sub.close(); anchor.focus({ preventScroll: true }) }, [parent, anchor])
  useEscapeLayer(true, leave)
  const scope = scopeOf(anchor)
  return (
    <Layer>
      <MenuPanel
        ref={setPanel}
        id={id}
        size={parent.size}
        level={parent.level + 1}
        rootId={parent.rootId}
        initialFocus={parent.sub.focusOnOpen ? 'first' : 'none'}
        closeAll={parent.closeAll}
        onExit={leave}
        onTab={parent.closeAll}
        relayout={() => { /* the size observer of useFloatingPosition re-places a submenu */ }}
        label={label}
        data-theme={scope.theme}
        className={cx(layerClassName('menu'), scope.media && 'ds-on-media')}
        onPointerEnter={() => parent.sub.intent.enterPanel(id)}
        onPointerLeave={() => parent.sub.intent.leavePanel(id)}
      >{children}</MenuPanel>
    </Layer>
  )
}

export { MenuContext }
