// List and Row (design "List and row"): a vertical list of items: assets, projects, comments, queue entries.
//
//   <List label="Projects" selection="multiple">
//     <Row rowKey={p.id} selected={chosen.has(p.id)} onChoose={(mods) => choose(p.id, mods)} onActivate={() => open(p)}
//          leading={<Thumb .../>} primary={p.name} secondary={ago} meta={clips} actions={<>...buttons...</>} />
//   </List>
//
// WHAT A ROW IS. A row is a frame with slots: leading (icon, thumbnail, checkbox), primary and secondary text, meta (mono),
// actions (drawn always; `actionsShown="hover"` shows them on hover, focus inside and the chosen row), and `children` as a full-width extra line (tags).
// Three uses, decided by the props, not by a variant name:
//   - a frame (no onActivate, no onChoose): not a control; it holds its own controls (the Library row, a project card whose
//     open button is `primary`). It is not a tab stop.
//   - an activating row (onActivate): the whole row is the target: a click or Enter runs it.
//   - a choosing row (onChoose): the row is chosen by a click, by Space, with Shift or Ctrl/Cmd for a range or one more.
// A row with both: a plain click and Enter ACTIVATE, Space and a click with Shift or Ctrl/Cmd CHOOSE (the file-manager
// convention); a row with only one of them uses it for all.
//
// ROLES. selection="none" (default): `ul` role list, rows `li`. selection="single"|"multiple": a `div` role listbox
// (aria-multiselectable for multiple) and rows role option with aria-selected (true AND false: an unchosen option says so).
// A row that holds its own buttons must not be an option (HTML and ARIA allow no control inside one): keep selection="none"
// and give the row `role="group"`; `selected` then shows as aria-current plus the visible mark, and the caller's own
// toggle button (Library's select button, aria-pressed) carries the choice for assistive technology. A selected row is always
// announced and always drawn with an inset bar, not only a colour.
//
// KEYBOARD (activating and choosing rows only). One tab stop for the whole list (roving tabindex): Tab enters on the chosen
// row (else the first), ArrowUp / ArrowDown / Home / End / PageUp / PageDown move focus, Shift+Arrow also extends the
// choice in a multiple list, Ctrl+Arrow moves without choosing, Enter activates, Space chooses (Ctrl+Space toggles). A
// row that has its own `tabIndex` prop (the Library keeps its own roving) is left alone by the List.
//
// LONG LISTS. Nothing here renders or measures rows that are not in the DOM: the List never holds the item array. A long
// list stays cheap by being paged (the Library) or by `lazy`, which lets the browser skip the layout and paint of rows
// that are off screen (content-visibility: auto, as the Library and Projects lists do today). A windowing list that
// mounts only the visible rows works with this Row unchanged: the Row keeps no state of its own that a remount loses.
//
// ROW ACTIONS. `actions` are drawn ALWAYS by default: a first-time user must see what a row offers, and hover does not exist on touch
// or before a keyboard user has focus. `actionsShown="hover"` (on a Row, or once on the List) is for a dense list that repeats the same
// icon actions on every row AND whose same actions are reachable from the row's "..." menu or context menu: the actions are then
// transparent until the pointer is over the row, focus is anywhere inside it, or the row is chosen (and always on a touch screen);
// they stay in the layout, in the tab order and in the accessibility tree, so a keyboard user reaches them and a screen reader reads them.
//
// GREYING. A row takes `availability` and `busy` like any control (the base layer): greyed = aria-disabled, still
// focusable, activation and choice do not run, the reason shows (tooltip by default, or `reasonPlace="inline"` as a line
// inside the row; the inline place draws no next step, the row being the element that would hold its button). Clicks and
// keys that come from a control INSIDE the row are never refused by the row (the control has its own answer).
// `invalid` + `errorText` draw an error mark and the sentence below the secondary line.

import { TriangleAlert } from 'lucide-react'
import {
  createContext, useContext, useEffect, useLayoutEffect, useMemo, useRef,
  type FocusEvent as ReactFocusEvent, type HTMLAttributes, type KeyboardEvent as ReactKeyboardEvent, type MouseEvent as ReactMouseEvent, type ReactNode, type Ref,
} from 'react'
import type { ControlAnswer } from '../../lib/availability'
import { cx, Spinner, useControlAvailability, useMergedRefs, type ReasonPlace } from '../base'
import { fromChildControl, shieldChildControls } from './childControl'
import type { ChoiceMods } from './selection'

export type ListSelection = 'none' | 'single' | 'multiple'
export interface ChoiceEvent extends ChoiceMods { source: 'pointer' | 'keyboard' }
type Choose = (event: ChoiceEvent) => void

interface ListContext {
  kind: 'list' | 'listbox'
  selection: ListSelection
  density: 'default' | 'dense'
  actionsShown: 'always' | 'hover'
  roving: boolean
  register: (element: HTMLElement, choose: Choose | undefined) => () => void
}
const Context = createContext<ListContext | null>(null)

/** Rows that take part in keyboard movement and carry the roving tab stop. */
const NAV = '[data-ds-row-nav]'

function navRows(root: HTMLElement): HTMLElement[] {
  // Rows of a list nested inside a row belong to that list, not this one.
  return Array.from(root.querySelectorAll<HTMLElement>(NAV)).filter((row) => row.closest('[data-ds-list]') === root)
}

/** Exactly one nav row is the tab stop: the chosen one (or the current one), else the first. */
function ensureRoving(root: HTMLElement): void {
  const rows = navRows(root).filter((row) => row.hasAttribute('data-ds-roving'))
  if (rows.length === 0) return
  const stops = rows.filter((row) => row.getAttribute('tabindex') === '0')
  if (stops.length === 1) return
  const keep = stops[0] ?? rows.find((row) => row.getAttribute('aria-selected') === 'true' || row.matches('[aria-current]:not([aria-current="false"])')) ?? rows[0]
  for (const row of rows) row.setAttribute('tabindex', row === keep ? '0' : '-1')
}

/** The row to move to for a key. Pure on the index. */
export function nextRowIndex(count: number, current: number, key: string): number {
  if (count <= 0) return -1
  switch (key) {
    case 'Home': return 0
    case 'End': return count - 1
    case 'ArrowUp': return Math.max(0, current - 1)
    case 'ArrowDown': return Math.min(count - 1, current < 0 ? 0 : current + 1)
    case 'PageUp': return Math.max(0, current - 10)
    case 'PageDown': return Math.min(count - 1, current < 0 ? 0 : current + 10)
    default: return -1
  }
}

export interface ListProps extends HTMLAttributes<HTMLElement> {
  ref?: Ref<HTMLElement>
  /** The list's name; required for a choosable list (a listbox). */
  label?: string
  labelledBy?: string
  selection?: ListSelection
  density?: 'default' | 'dense'
  /** Row actions of every row of this list: always drawn (default) or only on hover / focus inside / chosen row (see the header). */
  actionsShown?: 'always' | 'hover'
  /** Rows off screen are not laid out or painted until they come near (content-visibility). */
  lazy?: boolean
  /** false: the list keeps no roving tab stop (every nav row is then reachable by Tab). */
  roving?: boolean
  children?: ReactNode
}

export function List({ label, labelledBy, selection = 'none', density = 'default', actionsShown = 'always', lazy, roving = true, className, children, ref, onKeyDown, onFocus, ...rest }: ListProps) {
  const own = useRef<HTMLElement | null>(null)
  const merged = useMergedRefs<HTMLElement>(ref, own)
  const choosers = useRef(new Map<HTMLElement, Choose | undefined>())
  const kind = selection === 'none' ? 'list' : 'listbox'
  const context = useMemo<ListContext>(() => ({
    kind, selection, density, actionsShown, roving,
    register: (element, choose) => {
      choosers.current.set(element, choose)
      return () => { choosers.current.delete(element) }
    },
  }), [kind, selection, density, actionsShown, roving])

  // The roving stop is kept after every render and whenever rows come or go (a page change, a filter).
  useLayoutEffect(() => { if (roving && own.current) ensureRoving(own.current) })
  useEffect(() => {
    const element = own.current
    if (!roving || !element || typeof MutationObserver === 'undefined') return
    const watch = new MutationObserver(() => ensureRoving(element))
    watch.observe(element, { childList: true, subtree: true })
    return () => watch.disconnect()
  }, [roving])

  const handleFocus = (event: ReactFocusEvent<HTMLElement>) => {
    onFocus?.(event)
    const target = event.target as HTMLElement
    if (!roving || !own.current || !target.hasAttribute('data-ds-roving')) return
    for (const row of navRows(own.current)) if (row.hasAttribute('data-ds-roving')) row.setAttribute('tabindex', row === target ? '0' : '-1')
  }

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLElement>) => {
    onKeyDown?.(event)
    const root = own.current
    const target = event.target as HTMLElement
    if (event.defaultPrevented || !root || !target.hasAttribute('data-ds-row-nav') || event.altKey) return
    if (!['ArrowUp', 'ArrowDown', 'Home', 'End', 'PageUp', 'PageDown'].includes(event.key)) return
    const rows = navRows(root)
    const at = rows.indexOf(target)
    if (at < 0) return
    const to = nextRowIndex(rows.length, at, event.key)
    if (to < 0) return
    event.preventDefault()
    if (to === at) return
    const next = rows[to]
    next.focus()
    // Shift+Arrow extends the choice of a multiple list, Ctrl+Arrow only moves.
    if (event.shiftKey && !event.ctrlKey && !event.metaKey && selection === 'multiple') choosers.current.get(next)?.({ shift: true, toggle: false, source: 'keyboard' })
  }

  const props = {
    ...rest,
    ref: merged,
    className: cx('ds-list', `ds-list--${density}`, lazy && 'ds-list--lazy', className),
    'data-ds-list': '',
    'aria-label': label ?? rest['aria-label'],
    'aria-labelledby': labelledBy ?? rest['aria-labelledby'],
    onKeyDown: handleKeyDown,
    onFocus: handleFocus,
  }
  return (
    <Context.Provider value={context}>
      {kind === 'listbox'
        ? <div {...props} role="listbox" aria-multiselectable={selection === 'multiple' || undefined} aria-orientation="vertical">{children}</div>
        : <ul {...(props as HTMLAttributes<HTMLUListElement>)} role="list">{children}</ul>}
    </Context.Provider>
  )
}

export interface RowProps extends Omit<HTMLAttributes<HTMLElement>, 'title'> {
  ref?: Ref<HTMLElement>
  /** The row's identity (a stable id): written to data-ds-row-key; the caller's selection works by it. */
  rowKey?: string
  leading?: ReactNode
  primary?: ReactNode
  secondary?: ReactNode
  meta?: ReactNode
  actions?: ReactNode
  /** 'always' (default; a List's own `actionsShown` when set) or 'hover': see the header. Never removes the actions from the tab order or the accessibility tree. */
  actionsShown?: 'always' | 'hover'
  /** A full-width line under the row's main line (tags, a progress bar). */
  children?: ReactNode
  /** Chosen (aria-selected in a choosable list; aria-current otherwise). */
  selected?: boolean
  /** The row's primary action: a click, Enter (and double-click is left to the caller). */
  onActivate?: (event: ReactMouseEvent<HTMLElement> | ReactKeyboardEvent<HTMLElement>) => void
  /** Choosing: Space, a click with Shift or Ctrl/Cmd (a plain click too when there is no onActivate), Shift+Arrow. */
  onChoose?: Choose
  /** Greys the WHOLE row: `aria-disabled` on the row, so everything in it (also `actions`) reads as unavailable. */
  availability?: ControlAnswer
  /** Greys only the row's OWN action (opening it): the activation is refused and explains (tooltip, or `reasonPlace="inline"`), the text is drawn greyed, the
   * row carries `data-cut-availability` and `aria-describedby` but NOT `aria-disabled`, so `actions` stay ordinary enabled controls. Ignored when `availability` is set. */
  primaryAvailability?: ControlAnswer
  busy?: boolean
  reasonPlace?: Extract<ReasonPlace, 'tooltip' | 'inline'>
  /** The hover text and shortcut (today's title). */
  tooltip?: string
  shortcut?: string
  invalid?: boolean
  errorText?: string
  /** li (in a plain list; default), div (standalone, or in a listbox: the role option is added). */
  as?: 'li' | 'div'
  size?: 'default' | 'dense'
}

/** Everything a Row decides, as a hook: the element it draws, the props that go on it (the caller's, the gated handlers of the
 * availability layer, the roles and the selected marks) and the availability. Row draws from it; a test reads the same
 * props by rendering this hook, which is how the greyed contract is proved without a browser. */
export function useRow(props: Pick<RowProps,
  'ref' | 'rowKey' | 'selected' | 'onActivate' | 'onChoose' | 'availability' | 'primaryAvailability' | 'busy' | 'reasonPlace' | 'tooltip' | 'shortcut' | 'as' | 'size' | 'role' | 'tabIndex' | 'onClick' | 'onKeyDown' | 'invalid'
> & Record<string, unknown>) {
  const { rowKey, selected, onActivate, onChoose, availability: wholeAvailability, primaryAvailability, busy, reasonPlace, tooltip, shortcut, as, size, role, tabIndex, onClick, onKeyDown, invalid, ref, ...rest } = props
  const list = useContext(Context)
  const primaryOnly = wholeAvailability === undefined && primaryAvailability !== undefined
  const availability = wholeAvailability ?? primaryAvailability
  const own = useRef<HTMLElement | null>(null)
  const merged = useMergedRefs<HTMLElement>(ref as Ref<HTMLElement> | undefined, own)
  const interactive = Boolean(onActivate || onChoose)
  const tag: 'li' | 'div' = as ?? (list?.kind === 'list' ? 'li' : 'div')
  const effectiveRole = role ?? (list?.kind === 'listbox' ? 'option' : undefined)
  const optionLike = effectiveRole === 'option' || effectiveRole === 'row' || effectiveRole === 'treeitem' || effectiveRole === 'gridcell'
  const roving = interactive && tabIndex === undefined && list?.roving === true

  useEffect(() => {
    const element = own.current
    return element && list ? list.register(element, onChoose) : undefined
  }, [list, onChoose])

  const run = (mods: ChoiceMods, source: ChoiceEvent['source'], event: ReactMouseEvent<HTMLElement> | ReactKeyboardEvent<HTMLElement>, activate: boolean) => {
    if (activate && onActivate) onActivate(event)
    else onChoose?.({ ...mods, source })
  }
  const handleClick = (event: ReactMouseEvent<HTMLElement>) => {
    onClick?.(event)
    if (event.defaultPrevented || fromChildControl(event) || !interactive) return
    const mods = { shift: event.shiftKey, toggle: event.ctrlKey || event.metaKey }
    run(mods, 'pointer', event, !(mods.shift || mods.toggle) || !onChoose)
  }
  const handleKeyDown = (event: ReactKeyboardEvent<HTMLElement>) => {
    onKeyDown?.(event)
    if (event.defaultPrevented || fromChildControl(event) || !interactive || event.target !== event.currentTarget) return
    if (event.altKey || event.metaKey) return
    if (event.key === 'Enter') { event.preventDefault(); run({ shift: false, toggle: false }, 'keyboard', event, true) }
    else if (event.key === ' ') { event.preventDefault(); run({ shift: event.shiftKey, toggle: event.ctrlKey }, 'keyboard', event, !onChoose) }
  }

  const callerProps = { ...rest, ref: merged, role: effectiveRole, onClick: handleClick, onKeyDown: handleKeyDown }
  const av = useControlAvailability(
    { availability, busy, reason: reasonPlace, tip: tooltip || shortcut ? { label: tooltip, shortcut } : null },
    callerProps as Record<string, unknown> & { ref?: Ref<HTMLElement> },
  )
  const elementProps = {
    ...shieldChildControls(av.props, callerProps),
    ...(selected === undefined && !optionLike ? {} : optionLike ? { 'aria-selected': Boolean(selected) } : selected ? { 'aria-current': rest['aria-current'] === 'page' ? 'page' : true } : {}),
    tabIndex: tabIndex ?? (interactive ? (roving ? -1 : 0) : undefined),
    'data-cut-part': interactive ? 'row' : undefined,
    'data-cut-part-key': interactive ? rowKey : undefined,
    'data-ds-row': '',
    'data-ds-row-key': rowKey,
    'data-ds-row-nav': interactive && tabIndex === undefined ? '' : undefined,
    'data-ds-roving': roving ? '' : undefined,
    'data-ds-selected': selected ? '' : undefined,
  }
  if (primaryOnly) {
    // Only the row's own action is greyed: the row element is not `aria-disabled` (its `actions` are ordinary controls).
    delete (elementProps as Record<string, unknown>)['aria-disabled']
    ;(elementProps as Record<string, unknown>)['data-ds-primary-greyed'] = av.greyed ? '' : undefined
  }
  return { tag, elementProps, av, interactive, dense: (size ?? list?.density) === 'dense', invalid: Boolean(invalid) }
}

export function Row({
  rowKey, leading, primary, secondary, meta, actions, actionsShown, children, selected, onActivate, onChoose, availability, primaryAvailability, busy, reasonPlace, tooltip, shortcut,
  invalid, errorText, as, size, className, ref, role, tabIndex, onClick, onKeyDown, ...rest
}: RowProps) {
  const row = useRow({ rowKey, selected, onActivate, onChoose, availability, primaryAvailability, busy, reasonPlace, tooltip, shortcut, as, size, role, tabIndex, onClick, onKeyDown, invalid, ref, ...rest })
  const { av, interactive } = row
  const listActions = useContext(Context)?.actionsShown
  const hoverActions = (actionsShown ?? listActions ?? 'always') === 'hover'
  const Tag = row.tag
  const inline = reasonPlace === 'inline' && av.reason
  return (
    <>
      <Tag
        {...(row.elementProps as HTMLAttributes<HTMLElement>)}
        className={cx(
          'ds-row', row.dense && 'ds-row--dense', interactive && 'ds-row--action', hoverActions && 'ds-row--actions-hover',
          interactive && 'ds-focusable', interactive && 'ds-focusable--inset', 'ds-greyable', row.invalid && 'ds-row--error', className,
        )}
      >
        {busy ? <span className="ds-row__lead"><Spinner size="sm" /></span> : leading ? <span className="ds-row__lead">{leading}</span> : null}
        <span className="ds-row__main">
          {primary !== undefined && primary !== null ? <span className="ds-row__primary">{primary}</span> : null}
          {secondary !== undefined && secondary !== null ? <span className="ds-row__secondary">{secondary}</span> : null}
          {invalid && errorText ? (
            <span className="ds-row__error"><TriangleAlert className="ds-icon ds-icon--sm" aria-hidden="true" focusable="false" />{errorText}</span>
          ) : null}
          {inline || null}
        </span>
        {meta !== undefined && meta !== null ? <span className="ds-row__meta">{meta}</span> : null}
        {actions ? <span className="ds-row__actions">{actions}</span> : null}
        {children ? <div className="ds-row__extra">{children}</div> : null}
      </Tag>
      {av.tooltip}
    </>
  )
}
