// Select: Cut's OWN list control (coordinator decision B, owner 2026-11-25). It is
// drawn by Cut on Windows, macOS and Linux and never a native <select>, because the
// systems' lists look and behave differently on each. It replaces every native
// list of today's screens, so it must be at least as good as the native one in what
// a person notices.
//
// Anatomy: a button (role combobox, the field skin, the chosen value, a caret) and a
// list (role listbox) in the base layer's floating layer. The list opens below or
// above by the room there is, is at least as wide as the button and never wider than
// the window, scrolls inside when long, and opens with the chosen option visible
// and marked. Focus never leaves the button: the highlighted option is
// aria-activedescendant (the WAI-ARIA select-only combobox pattern).
//
// Keyboard (a native list's habits AND the ARIA pattern):
//   closed   Enter, Space, ArrowDown, ArrowUp, Alt+ArrowDown, PageUp/Down open it
//            (Home and End open it on the first or the last option); LETTERS change
//            the value at once, like a native select (type-ahead, see selectModel.ts)
//   open     ArrowUp/Down, Home, End, PageUp/Down move the highlight (no wrap);
//            Enter or Space chooses it; letters move to the next match; Alt+ArrowUp
//            chooses and closes; Escape closes without a change; Tab chooses the
//            highlight and moves on (as the Windows list and the ARIA example do); a
//            press outside closes it; focus is on the button before and after.
// Mouse: a press on the button opens (like a native list), a press-drag-release over
// an option chooses it, a click on an option chooses it. Touch opens on tap.
//
// Greyed (GREYING.md): `availability` on the whole control (aria-disabled, focusable,
// explains itself: it opens nothing) and on single options (stay in the list, the
// reason is their second line, a click or Enter shows it and the list stays open).
// An option that never applies is not passed in.
//
// The keys it uses are stopped before the app's shortcuts see them: the button is not
// an <input>, so lib/dom.ts isEditableTarget does not know it.

import { Check, ChevronDown } from 'lucide-react'
import {
  memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState,
  type ButtonHTMLAttributes, type FocusEvent, type KeyboardEvent, type MouseEvent, type PointerEvent, type ReactNode, type Ref,
} from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import {
  cx, Layer, layerClassName, mergeIds, useEscapeLayer, useTooltip, scopeOf, Spinner, useControlAvailability, useDismiss, useFloatingPosition, useMergedRefs, useStableId,
  type ReasonNext,
} from '../base'
import { Field, fieldDescribedBy } from './Field'
import { useProjectSessionFence } from './ProjectSessionFence'
import {
  closedKeyAction, emptyBuffer, findByTypeAhead, flattenEntries, indexOfValue, isChoosable, isTypeAheadKey, moveIndex, MOVE_KEYS, pushChar,
  type SelectEntry, type SelectOption, type SelectRow, type SelectValue, type TypeBuffer,
} from './selectModel'

export type { SelectDivider, SelectEntry, SelectGroup, SelectOption, SelectValue } from './selectModel'

/** More than this many options and `fit="widest"` falls back to `fill` (the hidden sizer holds every label). */
export const WIDEST_FIT_LIMIT = 60

export interface SelectProps<V extends SelectValue = string>
  extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'value' | 'onChange' | 'children' | 'role'> {
  ref?: Ref<HTMLButtonElement>
  /** Options, groups with a heading, dividers. An option that never applies is not passed in. */
  options: readonly SelectEntry<V>[]
  /** The chosen value (controlled). A value that is not among the options shows `valueLabel`, else `placeholder`. */
  value: V | null | undefined
  /** Called with the chosen value (and its option) when the person chooses a DIFFERENT option. A site that read `event.target.value` reads the first argument. */
  onChange: (value: V, option: SelectOption<V>) => void
  /** The list opened or closed (a site that refreshes its devices when the list opens does it here). */
  onOpenChange?: (open: boolean) => void
  /** xs (20 px) is for a dense rail such as the audio track header: the font is the micro type and no caret is drawn (a loading spinner still is). */
  size?: 'xs' | 'sm' | 'md' | 'lg'
  /** fill (default): as wide as the parent gives. widest: as wide as the longest option (up to 60 options). */
  fit?: 'fill' | 'widest'
  /** Shown while the value is not among the options and there is no `valueLabel`. */
  placeholder?: string
  /** What the button shows for a value that is not among the options (a custom size "1234×567"). */
  valueLabel?: ReactNode
  /** What an empty list shows when opened. An empty list that explains itself is better done with `availability`. */
  emptyText?: string
  /** A leading icon of the button; default: the chosen option's own icon. */
  icon?: ReactNode
  /** The options are still loading: a spinner takes the caret's place and aria-busy is set; the list still opens. */
  loading?: boolean
  invalid?: boolean
  /** The whole control cannot be used now (GREYING.md): greyed, focusable, opens nothing, explains itself. */
  availability?: ControlAnswer
  /** Where the reason shows. Default: inline when the Select has a label, else the tooltip. */
  reasonPlace?: 'tooltip' | 'inline'
  onNext?: ReasonNext
  /** The list starts open AND stays open (no outside press, scroll or blur closes it): the sheet's pictures and tests only; a screen never needs it. */
  defaultOpen?: boolean
  /** A visible label (draws the Field shell around the Select; the label names the combobox). */
  label?: string
  help?: ReactNode
  errorText?: string
  /** Field shell: label on the left. */
  inline?: boolean
}

type ListEntries<V extends SelectValue> = ReturnType<typeof flattenEntries<V>>

interface OptionRowProps<V extends SelectValue> {
  id: string
  option: SelectOption<V>
  index: number
  selected: boolean
  active: boolean
  onChoose: (index: number) => void
  onHover: (index: number, event: PointerEvent) => void
  onPointerUp: (index: number, event: PointerEvent) => void
  register: (index: number, explain: (() => void) | null) => void
}

function OptionBody({ option, selected, reason, id }: { option: SelectOption<SelectValue>; selected: boolean; reason: ReactNode; id: string }) {
  return (
    <>
      {option.icon ? <span className="ds-select__option-icon">{option.icon}</span> : null}
      <span className="ds-select__option-text">
        <span className="ds-select__option-label">{option.label}</span>
        {option.description ? <span className="ds-select__option-desc" id={`${id}-desc`}>{option.description}</span> : null}
        {reason}
      </span>
      <Check className={cx('ds-icon', 'ds-icon--sm', 'ds-select__check', selected && 'ds-select__check--on')} aria-hidden="true" focusable="false" />
    </>
  )
}

/** Moving the highlight changes two rows. Reuse the others, including their labels and icons.
 * Most rows have no `title`, and a list may have thousands of rows: a row without a title carries no tooltip hook at all
 * (nothing measured, no state, no handlers per row); only a row with its own `title` becomes TitledOption. Long labels WRAP in the list (they are
 * never cut), so a title is the only text a row's tooltip can carry. */
const OptionRow = memo(function OptionRow(props: OptionRowProps<SelectValue>) {
  if (props.option.availability && props.option.availability.state !== 'ready') return <GreyOption {...props} />
  return props.option.title ? <TitledOption {...props} /> : <BareOption {...props} />
})

function optionProps<V extends SelectValue>({ id, option, index, selected, active, onChoose, onHover, onPointerUp }: OptionRowProps<V>) {
  return {
    id,
    role: 'option' as const,
    'aria-selected': selected,
    'aria-describedby': option.description ? `${id}-desc` : undefined,
    ...option.props,
    'data-cut-part': 'option',
    'data-cut-part-key': String(option.value),
    'data-cut-select-option': String(option.value),
    'data-ds-active': active || undefined,
    className: cx('ds-select__option', option.props?.className),
    onClick: () => onChoose(index),
    onPointerMove: (event: PointerEvent) => onHover(index, event),
    onPointerUp: (event: PointerEvent) => onPointerUp(index, event),
  }
}

function BareOption<V extends SelectValue>(props: OptionRowProps<V>) {
  return <div {...optionProps(props)}><OptionBody option={props.option as SelectOption<SelectValue>} selected={props.selected} reason={null} id={props.id} /></div>
}

/** A row with its own `title`: the shared tooltip, drawn beside the list (never a native title). */
function TitledOption<V extends SelectValue>(props: OptionRowProps<V>) {
  const tip = useTooltip({ label: props.option.title, side: 'right', align: 'start', describe: false })
  const own = optionProps(props)
  return (
    <>
      <div {...tip.anchorProps} {...own}><OptionBody option={props.option as SelectOption<SelectValue>} selected={props.selected} reason={null} id={props.id} /></div>
      {tip.node}
    </>
  )
}

/** An option that applies but cannot be chosen now: wired like a greyed menu item, so the
 * reason is its second line, activation shows it and the list stays open. */
function GreyOption<V extends SelectValue>({ id, option, index, selected, active, onHover, onPointerUp, register }: OptionRowProps<V>) {
  const av = useControlAvailability(
    { availability: option.availability, reason: 'menu' },
    { ...option.props, id, role: 'option', 'aria-selected': selected, 'data-cut-part': 'option', 'data-cut-part-key': String(option.value), 'data-cut-select-option': String(option.value), onClick: () => {} },
  )
  const { explain } = av
  useEffect(() => {
    register(index, explain)
    return () => register(index, null)
  }, [index, explain, register])
  return (
    <div
      {...av.props}
      aria-describedby={mergeIds(av.props['aria-describedby'], option.description ? `${id}-desc` : undefined)}
      data-ds-active={active || undefined}
      className="ds-select__option ds-greyable"
      onPointerMove={(event) => onHover(index, event)}
      onPointerUp={(event) => onPointerUp(index, event)}
    >
      <OptionBody option={option as SelectOption<SelectValue>} selected={selected} reason={av.reason} id={id} />
    </div>
  )
}

/** The rows of the list: options directly, headed groups as role="group" blocks. */
function renderRows<V extends SelectValue>(rows: SelectRow<V>[], listId: string, build: (row: Extract<SelectRow<V>, { kind: 'option' }>) => ReactNode): ReactNode[] {
  const out: ReactNode[] = []
  for (let i = 0; i < rows.length; i += 1) {
    const row = rows[i]
    if (row.kind === 'option') out.push(build(row))
    else if (row.kind === 'divider') out.push(<div key={row.key} role="separator" className="ds-select__sep" />)
    else {
      const members: ReactNode[] = []
      while (i + 1 < rows.length && rows[i + 1].kind === 'option') {
        i += 1
        members.push(build(rows[i] as Extract<SelectRow<V>, { kind: 'option' }>))
      }
      const headingId = `${listId}-${row.key}`
      out.push(
        <div key={row.key} role="group" aria-labelledby={headingId} className="ds-select__group">
          <div id={headingId} className="ds-select__heading" role="presentation">{row.label}</div>
          {members}
        </div>,
      )
    }
  }
  return out
}

export function Select<V extends SelectValue = string>(props: SelectProps<V>) {
  const fence = useProjectSessionFence()
  const openSession = useRef<number | null>(null)
  const {
    ref, options: entries, value, onChange, onOpenChange, size = 'md', fit = 'fill', placeholder, valueLabel, emptyText, icon, loading, invalid,
    availability, reasonPlace, onNext, label, help, errorText, inline, className, id, title, defaultOpen,
    onKeyDown: callerKeyDown, onPointerDown: callerPointerDown, onMouseDown: callerMouseDown, onClick: callerClick, onBlur: callerBlur, ...rest
  } = props
  const generated = useStableId('ds-select')
  const buttonId = id ?? generated
  const listId = `${buttonId}-list`
  const optionId = (index: number) => `${listId}-${index}`

  const list: ListEntries<V> = useMemo(() => flattenEntries(entries), [entries])
  const selectedIndex = indexOfValue(list.options, value)
  const selected = selectedIndex >= 0 ? list.options[selectedIndex] : undefined

  const [button, setButton] = useState<HTMLButtonElement | null>(null)
  const [panel, setPanel] = useState<HTMLDivElement | null>(null)
  const mergedRef = useMergedRefs<HTMLButtonElement>(ref, setButton)
  const [open, setOpen] = useState(Boolean(defaultOpen))
  const [active, setActive] = useState(() => (defaultOpen ? Math.max(0, indexOfValue(flattenEntries(entries).options, value)) : -1))
  const [truncated, setTruncated] = useState(false)
  const textRef = useRef<HTMLSpanElement | null>(null)

  // Latest values for listeners that live across renders.
  const latest = useRef({ open, active, list, selectedIndex, value })
  latest.current = { open, active, list, selectedIndex, value }
  const buffer = useRef<TypeBuffer>(emptyBuffer)
  const keyboardMove = useRef(false)
  const press = useRef<{ x: number; y: number } | null>(null)
  const pointerOpened = useRef(false)
  const pressHandled = useRef(false)
  const suppressClick = useRef(false)
  const explainers = useRef(new Map<number, () => void>())
  const registerExplain = useCallback((index: number, explain: (() => void) | null) => {
    if (explain) explainers.current.set(index, explain)
    else explainers.current.delete(index)
  }, [])

  const framed = Boolean(label || help || errorText)
  const place = reasonPlace ?? (framed ? 'inline' : 'tooltip')
  const greyed = Boolean(availability && availability.state !== 'ready')
  const explainRef = useRef<() => void>(() => {})
  const stale = () => Boolean(fence && fence.current() !== (openSession.current ?? fence.rendered))
  const emitChoice = (choice: V, option: SelectOption<V>) => { if (!stale()) onChange(choice, option) }

  const openList = useCallback((mode: 'selected' | 'first' | 'last' = 'selected') => {
    const state = latest.current
    if (state.open) return
    if (stale()) return
    openSession.current = fence?.rendered ?? null
    const count = state.list.options.length
    const start = mode === 'first' ? 0 : mode === 'last' ? count - 1 : state.selectedIndex >= 0 ? state.selectedIndex : count > 0 ? 0 : -1
    keyboardMove.current = true
    setActive(start)
    setOpen(true)
    onOpenChange?.(true)
  }, [fence, onOpenChange])

  const closeList = useCallback((refocus: boolean) => {
    if (!latest.current.open) return
    setOpen(false)
    setActive(-1)
    buffer.current = emptyBuffer
    openSession.current = null
    press.current = null
    onOpenChange?.(false)
    if (refocus) button?.focus({ preventScroll: true })
  }, [onOpenChange, button])

  /** Choose an option by index. A greyed one only explains; the list stays open. Returns true when the value was chosen. */
  const choose = useCallback((index: number): boolean => {
    const state = latest.current
    const option = state.list.options[index]
    if (!option) return false
    if (!isChoosable(option)) {
      explainers.current.get(index)?.()
      return false
    }
    if (option.value !== state.value) emitChoice(option.value, option)
    closeList(true)
    return true
  }, [closeList, fence, onChange])

  const pageSize = () => {
    const row = panel?.querySelector<HTMLElement>('[role="option"]')
    if (!panel || !row || row.offsetHeight === 0) return 10
    return Math.max(1, Math.floor(panel.clientHeight / row.offsetHeight) - 1)
  }

  const handleKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (stale()) { event.preventDefault(); return }
    callerKeyDown?.(event)
    if (event.defaultPrevented || event.nativeEvent.isComposing) return
    const state = latest.current
    const now = Date.now()
    const { key } = event
    const typed = isTypeAheadKey(event, buffer.current, now)
    const consume = () => { event.preventDefault(); event.stopPropagation() }
    if (greyed) {
      // Enter, Space, the arrows, Home, End and the page keys were explained (and stopped) by the availability layer.
      if (typed && key !== ' ') { consume(); explainRef.current() }
      return
    }
    if (!state.open) {
      // Space inside a word being typed continues the type-ahead; with an empty buffer it opens the list.
      const action = key === ' ' && typed ? null : closedKeyAction(key)
      if (action) {
        consume()
        openList(action === 'open-first' ? 'first' : action === 'open-last' ? 'last' : 'selected')
        return
      }
      if (typed) {
        consume()
        buffer.current = pushChar(buffer.current, key, now)
        const found = findByTypeAhead(state.list.options, buffer.current.text, state.selectedIndex, (option) => !isChoosable(option))
        if (found >= 0 && found !== state.selectedIndex) emitChoice(state.list.options[found].value, state.list.options[found])
      }
      return
    }
    // open
    if (key === 'Escape') { consume(); closeList(true); return }
    if (key === 'Tab') {
      // Tab keeps the highlighted choice and moves on (Windows lists; the ARIA example). Not consumed: focus moves as usual.
      const option = state.list.options[state.active]
      if (option && isChoosable(option) && option.value !== state.value) emitChoice(option.value, option)
      closeList(false)
      return
    }
    if (key === 'ArrowUp' && event.altKey) {
      consume()
      if (state.active >= 0) choose(state.active)
      else closeList(true)
      return
    }
    if ((MOVE_KEYS as readonly string[]).includes(key)) {
      consume()
      keyboardMove.current = true
      setActive(moveIndex(state.list.options.length, state.active, key, pageSize()))
      return
    }
    if (key === 'Enter' || (key === ' ' && !typed)) {
      consume()
      if (state.active >= 0) choose(state.active)
      else closeList(true)
      return
    }
    if (typed) {
      consume()
      buffer.current = pushChar(buffer.current, key, now)
      const found = findByTypeAhead(state.list.options, buffer.current.text, state.active)
      if (found >= 0) { keyboardMove.current = true; setActive(found) }
    }
  }

  const handlePointerDown = (event: PointerEvent<HTMLButtonElement>) => {
    callerPointerDown?.(event)
    if (event.defaultPrevented || event.button !== 0) return
    // Touch opens on the tap (the click below), so a swipe that starts on the button scrolls instead.
    if (event.pointerType === 'touch') return
    if (greyed) return // the click explains
    pointerOpened.current = true
    pressHandled.current = true
    // Safari and WKWebView do not focus a button on a press: the list needs the focus on the button.
    button?.focus({ preventScroll: true })
    press.current = { x: event.clientX, y: event.clientY }
    if (latest.current.open) closeList(false)
    else openList('selected')
  }

  // On macOS WebKit (Safari, the Tauri window) a button is not focusable by a mouse press, so the `mousedown` that follows the
  // `pointerdown` runs its default action: it moves the focus off the button to the page. That blur arrived right after the press
  // had opened the list, and `handleBlur` closed it again, so the list flashed open and shut and a click seemed to do nothing
  // (the keyboard was fine). The press has already put the focus on the button, so its `mousedown` must not move it away.
  const handleMouseDown = (event: MouseEvent<HTMLButtonElement>) => {
    callerMouseDown?.(event)
    if (!pressHandled.current) return
    pressHandled.current = false
    if (!event.defaultPrevented && event.button === 0) event.preventDefault()
  }

  const handleClick = (event: MouseEvent<HTMLButtonElement>) => {
    callerClick?.(event)
    if (event.defaultPrevented) return
    // A press already opened or closed the list; a click without a press (touch, assistive technology) toggles it here.
    if (pointerOpened.current) { pointerOpened.current = false; return }
    if (latest.current.open) closeList(true)
    else openList('selected')
  }

  const handleBlur = (event: FocusEvent<HTMLButtonElement>) => {
    callerBlur?.(event)
    const next = event.relatedTarget
    if (next instanceof Node && panel?.contains(next)) return
    if (latest.current.open && !defaultOpen) closeList(false)
  }

  // The full text of a cut-off value, or the caller's `title` (the full window name of a source picker): the SHARED tooltip, never a native `title`.
  const shownText = selected ? selected.label : valueLabel ?? placeholder
  const hintText = greyed ? undefined : title ?? (truncated && typeof shownText === 'string' ? shownText : undefined)
  const av = useControlAvailability(
    { availability, kind: 'value', reason: place, onNext, tip: hintText ? { label: hintText, nameOnly: title === undefined } : null },
    {
      ...rest,
      id: buttonId,
      ref: mergedRef,
      type: 'button' as const,
      role: 'combobox' as const,
      'aria-haspopup': 'listbox' as const,
      'aria-expanded': open,
      'aria-controls': open ? listId : undefined,
      'aria-activedescendant': open && active >= 0 ? optionId(active) : undefined,
      'aria-invalid': invalid || undefined,
      'aria-busy': loading || undefined,
      'aria-describedby': mergeIds(rest['aria-describedby'], fieldDescribedBy(buttonId, { help, error: invalid && errorText })),
      onKeyDown: handleKeyDown,
      onPointerDown: handlePointerDown,
      onMouseDown: handleMouseDown,
      onClick: handleClick,
      onBlur: handleBlur,
    },
  )
  const { explain } = av
  useEffect(() => { explainRef.current = explain }, [explain])

  // An empty-and-greyed or otherwise blocked control closes any list that was open.
  useEffect(() => { if (greyed && latest.current.open) closeList(false) }, [greyed, closeList])

  useFloatingPosition(button, panel, { open, side: 'bottom', align: 'start', limitHeight: true, matchWidth: true })

  // The chosen (or highlighted) option is in view when the list opens: centred in the list.
  useLayoutEffect(() => {
    if (!open || !panel) return
    const row = panel.querySelector<HTMLElement>('[data-ds-active]') ?? panel.querySelector<HTMLElement>('[aria-selected="true"]')
    if (!row) return
    panel.scrollTop = Math.max(0, row.offsetTop - (panel.clientHeight - row.offsetHeight) / 2)
    // Only when the list opens, not on every highlight move.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, panel])

  // A keyboard move keeps the highlight in view (a hover never scrolls the list under the pointer).
  useEffect(() => {
    if (!open || active < 0 || !keyboardMove.current) return
    keyboardMove.current = false
    const row = panel?.querySelector<HTMLElement>(`[id="${optionId(active)}"]`)
    row?.scrollIntoView?.({ block: 'nearest' })
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, open, panel])

  // Escape closes only the innermost open layer: an open list (also inside a popover or a menu) takes it before them.
  useEscapeLayer(open && !defaultOpen, () => closeList(true))

  // Close on a press outside, when the button scrolls out of sight, and when the window loses focus.
  useDismiss(open && !defaultOpen, { anchor: button, floating: panel, anchorGone: true, windowBlur: true, onDismiss: () => closeList(false) })

  const onHover = useCallback((index: number, event: PointerEvent) => {
    // A list that scrolls under a still pointer must not move the highlight.
    if (event.movementX === 0 && event.movementY === 0) return
    setActive((current) => (current === index ? current : index))
  }, [])
  const onOptionPointerUp = useCallback((index: number, event: PointerEvent) => {
    // Press on the button, drag, release over an option: choose it (the press that opened the list).
    const origin = press.current
    if (!origin || event.pointerType === 'touch') return
    if (Math.hypot(event.clientX - origin.x, event.clientY - origin.y) < 4) return
    press.current = null
    suppressClick.current = true
    choose(index)
  }, [choose])
  const onOptionClick = useCallback((index: number) => {
    if (suppressClick.current) { suppressClick.current = false; return }
    choose(index)
  }, [choose])

  const shownLabel: ReactNode = selected ? selected.label : valueLabel ?? placeholder ?? ''
  const showingPlaceholder = !selected && valueLabel === undefined && Boolean(placeholder)
  const leadingIcon = icon ?? selected?.icon
  // The value is cut with an ellipsis when it does not fit: its full text is then the button's tooltip. Measured when
  // the text or the box changes (not only on hover), so the full text is reachable from the first frame.
  useLayoutEffect(() => {
    const node = textRef.current
    if (!node) return
    const measure = () => setTruncated(node.scrollWidth > node.clientWidth)
    measure()
    if (typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver(measure)
    observer.observe(node)
    return () => observer.disconnect()
  }, [shownLabel, size, fit])
  const scope = scopeOf(button)
  const sizer = fit === 'widest' && list.options.length <= WIDEST_FIT_LIMIT

  const buttonProps = {
    ...av.props,
    // The full text is also in the page for anything that reads it without hovering (the layout checker, an agent): `data-ds-hint`; the value text
    // itself is the control's accessible content, so a screen reader reads it whole.
    'data-ds-hint': hintText,
    'data-cut-select-value': value === null || value === undefined ? '' : String(value),
    'data-cut-select-open': open || undefined,
  }

  const control = (
    <>
      <button
        {...(buttonProps as ButtonHTMLAttributes<HTMLButtonElement>)}
        className={cx('ds-select', `ds-select--${size}`, fit === 'widest' && 'ds-select--widest', 'ds-focusable', 'ds-greyable', 'ds-greyable--filled', className)}
      >
        {leadingIcon ? <span className="ds-select__icon">{leadingIcon}</span> : null}
        <span className={cx('ds-select__text', showingPlaceholder && 'ds-select__text--placeholder')}>
          <span ref={textRef} className="ds-select__value">{shownLabel}</span>
          {sizer ? list.options.map((option, index) => <span key={index} className="ds-select__size" aria-hidden="true">{option.label}</span>) : null}
        </span>
        {loading
          ? <Spinner size="sm" className="ds-select__caret" />
          : size === 'xs' ? null : <ChevronDown className="ds-icon ds-icon--sm ds-select__caret" aria-hidden="true" focusable="false" />}
      </button>
      {open ? (
        <Layer>
          <div
            ref={setPanel}
            id={listId}
            role="listbox"
            tabIndex={-1}
            aria-label={rest['aria-label']}
            aria-labelledby={rest['aria-labelledby'] ?? (label ? `${buttonId}-label` : undefined)}
            data-theme={scope.theme}
            data-cut-select-list=""
            className={cx(layerClassName('popover'), 'ds-select__list', `ds-select__list--${size}`, scope.media && 'ds-on-media')}
            // A press inside the list must not take the focus from the button (the list is driven by aria-activedescendant).
            onMouseDown={(event) => event.preventDefault()}
          >
            {list.options.length === 0 && emptyText ? <div className="ds-select__empty" role="presentation">{emptyText}</div> : null}
            {renderRows(list.rows, listId, (row) => {
              const rowProps: OptionRowProps<V> = {
                id: optionId(row.index),
                option: row.option,
                index: row.index,
                selected: row.index === selectedIndex,
                active: row.index === active,
                onChoose: onOptionClick,
                onHover,
                onPointerUp: onOptionPointerUp,
                register: registerExplain,
              }
              return <OptionRow key={row.key} {...rowProps} />
            })}
          </div>
        </Layer>
      ) : null}
    </>
  )

  if (!framed) return <>{control}{av.reason}{av.tooltip}</>
  return (
    <Field label={label} htmlFor={buttonId} help={help} errorText={errorText} invalid={invalid} inline={inline} reason={av.reason}>
      {control}
      {av.tooltip}
    </Field>
  )
}
