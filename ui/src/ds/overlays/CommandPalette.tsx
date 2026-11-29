// CommandPalette: the frame and the rows of the Ctrl/Cmd+K palette. Its LOGIC stays where it is (palette/: the
// ranking, the commands, the global shortcut, the bus events): the caller passes the already ranked `rows`, owns
// the query, and says what a row does. This file draws the frame and does the keyboard of a combobox:
//
//   input   role=combobox, aria-controls the list, aria-activedescendant the active row; focus never leaves it
//   Down / Up  next / previous row (stops at the ends, as today's palette); Enter runs the active row; Escape closes
//   rows    role=option; a pointer MOVE (not a scroll under a still pointer) makes a row active; a click runs it
// A greyed row (`availability`, from readControlAnswer / useControl): aria-disabled, its reason as its second line in
// place of its description; Enter and a click explain and never run it and never close the palette.
// The palette is a blocking overlay (useBlockingOverlay), drawn in the layer root, top-aligned.
import { Search } from 'lucide-react'
import {
  useCallback, useEffect, useId, useLayoutEffect, useRef,
  type HTMLAttributes, type InputHTMLAttributes, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent,
  type ReactNode, type Ref,
} from 'react'
import { useBlockingOverlay } from '../../components/overlay/useBlockingOverlay'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, Layer, layerClassName, textTraits, useControlAvailability, useMergedRefs } from '../base'
import { Kbd } from '../controls/Kbd'
import { isolated } from './isolate'
import { useControllable } from './useControllable'
import { useExplainFlash } from './useExplainFlash'

/** The default names for assistive technology (props replace them). */
export const DEFAULT_PALETTE_LABEL = 'Command palette'
export const DEFAULT_PALETTE_LIST_LABEL = 'Commands'

type DataAttributes = { [attribute: `data-${string}`]: string | number | boolean | undefined }

export interface PaletteRow extends DataAttributes {
  id: string
  label: ReactNode
  description?: ReactNode
  icon?: ReactNode
  /** The row's key hint ("Ctrl+B"), right-aligned. */
  hint?: string
  /** The group tag ("Audio"), right-aligned. */
  group?: string
  availability?: ControlAnswer
  title?: string
}

export interface CommandPaletteProps extends Omit<HTMLAttributes<HTMLDivElement>, 'role' | 'onSelect'> {
  ref?: Ref<HTMLDivElement>
  open?: boolean
  /** The palette's name (assistive technology). */
  label?: string
  listLabel?: string
  query: string
  onQueryChange: (query: string) => void
  placeholder?: string
  rows: readonly PaletteRow[]
  /** A row was chosen (a click, or Enter on the active row). Not called for a greyed row. */
  onRun: (row: PaletteRow) => void
  activeIndex?: number
  onActiveIndexChange?: (index: number) => void
  onClose: () => void
  /** What the list says when no row matches ("No commands match..."): the caller's words, with what to try. */
  empty: ReactNode
  /** The hint line at the bottom (keys and brand). */
  footer?: ReactNode
  /** A key cap at the right of the input (the key that closes). */
  closeKey?: string
  inputProps?: InputHTMLAttributes<HTMLInputElement> & DataAttributes
  scrimProps?: HTMLAttributes<HTMLDivElement> & DataAttributes
}

export function CommandPalette({ open = true, ...props }: CommandPaletteProps) {
  return open ? <PaletteSurface {...props} /> : null
}

function PaletteSurface({
  label = DEFAULT_PALETTE_LABEL, listLabel = DEFAULT_PALETTE_LIST_LABEL, query, onQueryChange, placeholder, rows, onRun,
  activeIndex, onActiveIndexChange, onClose, empty, footer, closeKey, inputProps, scrimProps, className, ref, onKeyDown, ...rest
}: Omit<CommandPaletteProps, 'open'>) {
  const [active, setActive] = useControllable<number>(activeIndex, 0, onActiveIndexChange)
  const clamped = Math.min(Math.max(active, 0), Math.max(rows.length - 1, 0))
  const listId = useId().replace(/[^a-zA-Z0-9_-]/g, '')
  const rowId = (index: number) => `ds-cmdk-${listId}-${index}`
  const inputRef = useRef<HTMLInputElement>(null)
  const listRef = useRef<HTMLDivElement>(null)
  const closeRef = useRef(onClose)
  closeRef.current = onClose
  const overlay = useBlockingOverlay<HTMLDivElement>(() => closeRef.current(), true)
  const setRef = useMergedRefs<HTMLDivElement>(ref, overlay.dialogRef as Ref<HTMLDivElement>)

  useLayoutEffect(() => { inputRef.current?.focus({ preventScroll: true }) }, [])
  // The active row stays in sight while the keys move it.
  useEffect(() => {
    listRef.current?.querySelector('[data-active="true"]')?.scrollIntoView({ block: 'nearest' })
  }, [clamped, rows])

  const onInputKey = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    inputProps?.onKeyDown?.(event)
    if (event.defaultPrevented) return
    if (event.key === 'ArrowDown') { event.preventDefault(); setActive(Math.min(clamped + 1, rows.length - 1)) }
    else if (event.key === 'ArrowUp') { event.preventDefault(); setActive(Math.max(clamped - 1, 0)) }
    else if (event.key === 'Enter') {
      event.preventDefault()
      // The row's own click: it runs a ready row and explains a greyed one (the availability layer decides).
      listRef.current?.querySelector<HTMLElement>(`#${rowId(clamped)}`)?.click()
    }
  }
  const activate = useCallback((index: number) => setActive(index), [setActive])
  // The input is an interactive part like any other: the availability hook wires it (never greyed here).
  const inputAv = useControlAvailability({ kind: 'text' }, {
    ...textTraits(),
    'data-cut-part': 'input',
    ...inputProps,
    ref: inputRef,
    onChange: (event: React.ChangeEvent<HTMLInputElement>) => { inputProps?.onChange?.(event); onQueryChange(event.target.value); setActive(0) },
    onKeyDown: onInputKey,
  })

  return (
    <Layer>
      <div
        {...scrimProps}
        className={cx(layerClassName('dialog'), 'ds-scrim', 'ds-scrim--top', scrimProps?.className)}
        data-cut-overlay-part=""
        {...isolated<HTMLDivElement>({ ...scrimProps, onMouseDown: (event) => { scrimProps?.onMouseDown?.(event); overlay.onScrimMouseDown(event) } })}
      >
        <PaletteFrame
          {...rest}
          ref={setRef}
          label={label}
          listLabel={listLabel}
          listId={`ds-cmdk-list-${listId}`}
          listRef={listRef}
          className={className}
          onKeyDown={(event) => { onKeyDown?.(event); overlay.onDialogKeyDown(event) }}
          input={(
            <input
              {...inputAv.props}
              className={cx('ds-cmdk__input', 'ds-focusable', 'ds-focusable--inset', inputProps?.className)}
              role="combobox"
              aria-expanded="true"
              aria-controls={`ds-cmdk-list-${listId}`}
              aria-autocomplete="list"
              aria-activedescendant={rows.length ? rowId(clamped) : undefined}
              placeholder={placeholder}
              value={query}
            />
          )}
          closeKey={closeKey}
          empty={rows.length === 0 ? empty : null}
          footer={footer}
        >
          {rows.map((row, index) => (
            <PaletteRowView key={row.id} id={rowId(index)} row={row} active={index === clamped} onActivate={() => activate(index)} onRun={onRun} />
          ))}
        </PaletteFrame>
      </div>
    </Layer>
  )
}

interface PaletteFrameProps extends Omit<HTMLAttributes<HTMLDivElement>, 'role'> {
  ref?: Ref<HTMLDivElement>
  label: string
  listLabel: string
  listId: string
  listRef?: Ref<HTMLDivElement>
  input: ReactNode
  closeKey?: string
  empty?: ReactNode
  footer?: ReactNode
}

/** The palette's panel: input row, list, hint line. Drawn alone (in flow) by the component sheet. */
export function PaletteFrame({ label, listLabel, listId, listRef, input, closeKey, empty, footer, className, children, ref, ...rest }: PaletteFrameProps) {
  return (
    <div {...rest} ref={ref} role="dialog" aria-modal="true" aria-label={label} data-cut-blocking-overlay="" tabIndex={-1} className={cx('ds-cmdk', className)}>
      <div className="ds-cmdk__input-row">
        <Search className="ds-icon ds-cmdk__search" aria-hidden="true" />
        {input}
        {closeKey ? <Kbd keys={closeKey} className="ds-cmdk__key" /> : null}
      </div>
      <div ref={listRef} id={listId} role="listbox" aria-label={listLabel} className="ds-cmdk__list">
        {empty ? <div className="ds-cmdk__empty" role="status">{empty}</div> : null}
        {children}
      </div>
      {footer ? <div className="ds-cmdk__foot">{footer}</div> : null}
    </div>
  )
}

export function PaletteRowView({ id, row, active, onActivate, onRun }: { id: string; row: PaletteRow; active: boolean; onActivate: () => void; onRun: (row: PaletteRow) => void }) {
  const { id: rowKey, label, description, icon, hint, group, availability, ...attributes } = row
  const { explained, captureProps } = useExplainFlash(Boolean(availability && availability.state !== 'ready'))
  const av = useControlAvailability(
    { availability, reason: 'menu' },
    {
      ...captureProps,
      'data-ds-explained': explained ? 'true' : undefined,
      'data-cut-part': 'row',
      'data-cut-part-key': rowKey,
      ...attributes,
      id,
      role: 'option',
      'aria-selected': active,
      onClick: () => onRun(row),
      onPointerMove: (event: ReactPointerEvent<HTMLElement>) => {
        if (event.pointerType !== 'touch' && (event.movementX !== 0 || event.movementY !== 0) && !active) onActivate()
      },
    },
  )
  return (
    <div {...av.props} data-active={active ? 'true' : undefined} className={cx('ds-cmdk__row', 'ds-greyable')}>
      {icon ? <span className="ds-cmdk__icon" aria-hidden="true">{icon}</span> : null}
      <span className="ds-cmdk__main">
        <span className="ds-cmdk__label">{label}</span>
        {av.reason ?? (description ? <span className="ds-cmdk__description">{description}</span> : null)}
      </span>
      <span className="ds-cmdk__meta">
        {hint ? <Kbd keys={hint} className="ds-cmdk__key" /> : null}
        {group ? <span className="ds-cmdk__group">{group}</span> : null}
      </span>
    </div>
  )
}
