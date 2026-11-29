// Tooltip (design contract "Tooltip"): supplements a control's own name with its
// name + shortcut (variant label) or the reason it cannot run now (variant
// reason). Never the only label: the control keeps its accessible name.
//
//   const tip = useTooltip({ label: 'Split', shortcut: 'S' })
//   <button {...tip.anchorProps} aria-label="Split">...</button>{tip.node}
//
// One tooltip per control. useControlAvailability owns it for every shared
// control (label when ready, reason when greyed), so a component does not call
// useTooltip next to it. Timing: ./tipTiming.ts. Placement: ./useFloatingPosition.ts.
// role="tooltip", referenced by aria-describedby while it shows. A reason
// tooltip stays mounted (hidden) while the control is greyed, so the reason is
// in the description from the first focus on. Escape always hides a tooltip and
// is never taken from the editor (its propagation is not stopped).

import { Info } from 'lucide-react'
import { useCallback, useEffect, useRef, useState, type FocusEvent, type KeyboardEvent, type PointerEvent, type ReactNode } from 'react'
import { cx, useStableId } from './cx'
import { Layer, layerClassName, scopeOf } from './layer'
import type { Align, Side } from './position'
import { lastInputWasKeyboard, watchInputModality } from './inputModality'
import { createTipTiming, type TipTiming } from './tipTiming'
import { useFloatingPosition } from './useFloatingPosition'

export interface TipContent {
  /** The control's name as the tooltip shows it. */
  label?: ReactNode
  /** Its key, shown as a key cap after the name ("Ctrl+Z"). */
  shortcut?: string
  /** Set: variant reason (why it cannot run now); the name, when given, stays above it. */
  reason?: string
  side?: Side
  align?: Align
}

export interface TooltipOptions extends TipContent {
  /** No tooltip at all (the hook still returns inert props). */
  disabled?: boolean
  /** Keep the (hidden) tooltip mounted while closed, so aria-describedby always
   * resolves. useControlAvailability sets it for a greyed control. */
  keepMounted?: boolean
  /** Controlled: the sheet and tests force it open or closed. */
  open?: boolean
  /** Part of the control's description while it shows (default true). A tooltip that only repeats the control's own
   * accessible name (and its shortcut) is `false`: a screen reader would read "Close, Close". */
  describe?: boolean
}

/** The `aria-keyshortcuts` value of a shortcut written for people ("Ctrl+Shift+Z" becomes "Control+Shift+Z", Cmd and
 * Command become Meta, Option becomes Alt), or undefined when it is not made of plain key names (a glyph such as ⌘). */
export function ariaKeyShortcuts(shortcut: string | undefined): string | undefined {
  if (!shortcut || !/^[A-Za-z0-9+\- ]+$/.test(shortcut)) return undefined
  const names: Record<string, string> = { ctrl: 'Control', control: 'Control', cmd: 'Meta', command: 'Meta', meta: 'Meta', option: 'Alt', alt: 'Alt', shift: 'Shift', esc: 'Escape' }
  return shortcut.split(/\+(?=.)/).map((part) => names[part.trim().toLowerCase()] ?? part.trim()).join('+')
}

export interface TooltipAnchorProps {
  ref: (element: HTMLElement | null) => void
  onPointerEnter: (event: PointerEvent<HTMLElement>) => void
  onPointerLeave: (event: PointerEvent<HTMLElement>) => void
  onPointerDown: (event: PointerEvent<HTMLElement>) => void
  onFocus: (event: FocusEvent<HTMLElement>) => void
  onBlur: (event: FocusEvent<HTMLElement>) => void
  onKeyDown: (event: KeyboardEvent<HTMLElement>) => void
}

export interface TooltipHandle {
  id: string
  open: boolean
  /** Spread on the control (or pass through useControlAvailability). */
  anchorProps: TooltipAnchorProps
  /** The tooltip's id while it is part of the control's description, else undefined. */
  describedBy: string | undefined
  /** Open at once, from code. */
  show(): void
  hide(): void
  /** Render it anywhere in the control's tree (it is portalled). */
  node: ReactNode
}

/** Keyboard focus: the last input was a key press (a clicked text field also
 * matches :focus-visible, so that alone is not enough) and the browser shows
 * the focus ring. */
function isKeyboardFocus(element: Element): boolean {
  if (!lastInputWasKeyboard()) return false
  try {
    return element.matches(':focus-visible')
  } catch {
    return true
  }
}

export function useTooltip(options: TooltipOptions): TooltipHandle {
  const { label, shortcut, reason, side = 'top', align = 'center', disabled = false, keepMounted = false, open: forced, describe = true } = options
  const id = useStableId('ds-tip')
  const [openState, setOpenState] = useState(false)
  const [anchor, setAnchor] = useState<HTMLElement | null>(null)
  const timing = useRef<TipTiming | null>(null)
  if (timing.current === null) timing.current = createTipTiming(setOpenState)
  const t = timing.current
  const hasContent = !disabled && (label !== undefined || shortcut !== undefined || reason !== undefined)
  const open = hasContent && (forced ?? openState)

  // Close when the control goes away or loses its content; while open, hide on Escape anywhere and on a press
  // anywhere outside the control and the tooltip (one opened by focus or from code would otherwise stay).
  useEffect(() => { watchInputModality() }, [])
  useEffect(() => () => t.dismiss(), [t])
  useEffect(() => { if (!hasContent) t.dismiss() }, [hasContent, t])
  useEffect(() => {
    if (!open || forced !== undefined) return
    const onKey = (event: globalThis.KeyboardEvent) => { if (event.key === 'Escape') t.dismiss() }
    const onPress = (event: globalThis.PointerEvent) => {
      const target = event.target instanceof Node ? event.target : null
      if (target && (anchor?.contains(target) || document.getElementById(id)?.contains(target))) return
      t.dismiss()
    }
    document.addEventListener('keydown', onKey, true)
    document.addEventListener('pointerdown', onPress, true)
    return () => {
      document.removeEventListener('keydown', onKey, true)
      document.removeEventListener('pointerdown', onPress, true)
    }
  }, [open, forced, t, anchor, id])

  // Without content the handlers do nothing (they must not make the group "warm").
  const anchorProps: TooltipAnchorProps = {
    ref: setAnchor,
    onPointerEnter: (event) => { if (hasContent && event.pointerType !== 'touch') t.pointerEnter() },
    onPointerLeave: () => { if (hasContent) t.pointerLeave() },
    // A press hides the name; a refused activation re-opens the reason right after.
    onPointerDown: () => { if (reason === undefined) t.dismiss() },
    onFocus: (event) => { if (hasContent && isKeyboardFocus(event.currentTarget)) t.focusVisible() },
    onBlur: () => t.blur(),
    onKeyDown: (event) => { if (event.key === 'Escape') t.dismiss() },
  }
  const contentRef = useRef(hasContent)
  contentRef.current = hasContent
  const show = useCallback(() => { if (contentRef.current) t.show() }, [t])
  const hide = useCallback(() => t.dismiss(), [t])
  const mounted = hasContent && (open || keepMounted)
  return {
    id,
    open,
    anchorProps,
    describedBy: mounted && describe ? id : undefined,
    show,
    hide,
    node: mounted
      ? <Tooltip id={id} open={open} anchor={anchor} label={label} shortcut={shortcut} reason={reason} side={side} align={align}
          onPointerEnter={() => t.tipEnter()}
          // Back onto the control: its own pointer-enter keeps it open (React may not send one when the
          // tooltip is drawn inside the control, so a move into the anchor never starts the close).
          onPointerLeave={(event) => { if (!(event.relatedTarget instanceof Node && anchor?.contains(event.relatedTarget))) t.tipLeave() }} />
      : null,
  }
}

export interface TooltipProps extends TipContent {
  id: string
  open: boolean
  anchor: Element | null
  onPointerEnter?: () => void
  onPointerLeave?: (event: PointerEvent<HTMLDivElement>) => void
}

/** Presses and clicks on the tooltip stay on it: through the portal, React would
 * hand them to the control's own parents (a row's onClick, the control's press). */
const keepToTooltip = (event: { stopPropagation(): void }) => event.stopPropagation()

/** The bubble itself, portalled into the layer and placed against `anchor`.
 * Use useTooltip unless you drive the state yourself. */
export function Tooltip({ id, open, anchor, label, shortcut, reason, side = 'top', align = 'center', onPointerEnter, onPointerLeave }: TooltipProps) {
  const [element, setElement] = useState<HTMLDivElement | null>(null)
  useFloatingPosition(anchor, element, { open, side, align })
  const scope = scopeOf(anchor)
  const name = (label !== undefined || shortcut !== undefined) && (
    <span className="ds-tip__name">
      {label !== undefined && <span className="ds-tip__label">{label}</span>}
      {shortcut !== undefined && <kbd className="ds-tip__key">{shortcut}</kbd>}
    </span>
  )
  return (
    <Layer>
      <div
        ref={setElement}
        id={id}
        role="tooltip"
        hidden={!open}
        className={cx(layerClassName('tooltip'), 'ds-tip', reason !== undefined && 'ds-tip--reason', scope.media && 'ds-on-media')}
        data-theme={scope.theme}
        data-ds-tip={reason !== undefined ? 'reason' : 'label'}
        onPointerEnter={onPointerEnter}
        onPointerLeave={onPointerLeave}
        onClick={keepToTooltip}
        onDoubleClick={keepToTooltip}
        onAuxClick={keepToTooltip}
        onContextMenu={keepToTooltip}
        onPointerDown={keepToTooltip}
        onPointerUp={keepToTooltip}
        onMouseDown={keepToTooltip}
        onMouseUp={keepToTooltip}
      >
        {reason !== undefined ? (
          <>
            <Info className="ds-icon ds-tip__icon" aria-hidden="true" focusable="false" />
            <span className="ds-tip__body">
              {name}
              <span className="ds-tip__reason">{reason}</span>
            </span>
          </>
        ) : name}
      </div>
    </Layer>
  )
}
