// Position pad (design 8.3 "Position pad"): place something inside the frame (title
// placement). A 16:9 well with thirds lines, nine snap anchors (24 px targets, 10 px
// dots) and a free dot that follows the pointer. X and Y are also number fields beside
// it, drawn by the site: the keyboard path, and the exact values.
//
// The pad is a group; each anchor is a button named by its place ("Top left"); the dot is
// the one focusable slider (aria-valuetext "x 50 %, y 50 %") and moves 1 % per arrow, 10 %
// with Shift. `onChange(x, y)` runs on every move; `onCommit(x, y)` when a drag ends or a
// key run ends (key up). A snap anchor calls `onAnchor(anchor)` first (a title's alignment
// follows it) and then moves the dot. `dotContent` draws inside the dot (the title text).
// Rest props (data-cut-*, id) go to the pad. Greyed: aria-disabled, the dot and anchors
// stay focusable, a press, key or drag explains and moves nothing. Read-only: the dot is
// shown, dashed and still focusable, and nothing moves it.

import { useRef, useState, type HTMLAttributes, type KeyboardEvent, type PointerEvent, type ReactNode, type Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, useControlAvailability, useMergedRefs, useStableId, type ReasonNext } from '../base'
import { Field } from './Field'
import { DEFAULT_ANCHORS, positionAfterKey, positionAt, type PadAnchor } from './padModel'

export type { PadAnchor } from './padModel'

export interface PositionPadProps extends Omit<HTMLAttributes<HTMLDivElement>, 'onChange' | 'children' | 'role'> {
  ref?: Ref<HTMLDivElement>
  /** 0..1 from the left. */
  x: number
  /** 0..1 from the top. */
  y: number
  onChange: (x: number, y: number) => void
  onCommit?: (x: number, y: number) => void
  /** true: the nine default anchors; false: none; or your own list. */
  anchors?: boolean | readonly PadAnchor[]
  /** A snap anchor was chosen (before onChange). */
  onAnchor?: (anchor: PadAnchor) => void
  /** Drawn inside the dot (the title text preview). */
  dotContent?: ReactNode
  /** The dot's accessible name ("Position" by default, with the x and y values as its value text). */
  dotLabel?: string
  readOnly?: boolean
  label?: string
  help?: ReactNode
  inline?: boolean
  availability?: ControlAnswer
  reasonPlace?: 'tooltip' | 'inline'
  onNext?: ReasonNext
}

export function PositionPad({
  ref, x, y, onChange, onCommit, anchors = true, onAnchor, dotContent, dotLabel = 'Position', readOnly, label, help, inline, availability,
  reasonPlace, onNext, className, id, onKeyDown, onKeyUp, ...rest
}: PositionPadProps) {
  const generated = useStableId('ds-pad')
  const padId = id ?? generated
  const framed = Boolean(label || help)
  const well = useRef<HTMLDivElement | null>(null)
  const merged = useMergedRefs<HTMLDivElement>(ref, well)
  const dot = useRef<HTMLSpanElement | null>(null)
  const [dragging, setDragging] = useState(false)
  const drag = useRef(false)
  const keyRun = useRef(false)
  const latest = useRef({ x, y, onChange, onCommit })
  latest.current = { x, y, onChange, onCommit }
  const anchorList = anchors === true ? DEFAULT_ANCHORS : anchors === false ? [] : anchors

  const moveTo = (nx: number, ny: number) => {
    if (nx === latest.current.x && ny === latest.current.y) return
    latest.current = { ...latest.current, x: nx, y: ny }
    onChange(nx, ny)
  }
  const av = useControlAvailability(
    { availability, reason: reasonPlace ?? (framed ? 'inline' : 'tooltip'), kind: 'value', onNext },
    {
      ...rest,
      id: padId,
      ref: merged,
      role: 'group' as const,
      onKeyDown: (event: KeyboardEvent<HTMLDivElement>) => {
        onKeyDown?.(event)
        if (event.defaultPrevented || readOnly || event.target !== dot.current) return
        const next = positionAfterKey(event.key, latest.current.x, latest.current.y, event.shiftKey)
        if (!next) return
        event.preventDefault()
        event.stopPropagation()
        keyRun.current = true
        moveTo(next.x, next.y)
      },
      onKeyUp: (event: KeyboardEvent<HTMLDivElement>) => {
        onKeyUp?.(event)
        if (!keyRun.current) return
        keyRun.current = false
        latest.current.onCommit?.(latest.current.x, latest.current.y)
      },
    },
  )
  const startDrag = av.guard((event: PointerEvent<HTMLDivElement>) => {
    if (readOnly) return
    drag.current = true
    setDragging(true)
    event.currentTarget.setPointerCapture?.(event.pointerId)
    dot.current?.focus({ preventScroll: true })
    const rect = well.current?.getBoundingClientRect()
    if (rect) { const p = positionAt(event.clientX, event.clientY, rect); moveTo(p.x, p.y) }
  })
  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || (event.target as HTMLElement).closest('[data-ds-anchor]')) return
    event.preventDefault()
    startDrag(event)
  }
  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    if (!drag.current) return
    const rect = well.current?.getBoundingClientRect()
    if (rect) { const p = positionAt(event.clientX, event.clientY, rect); moveTo(p.x, p.y) }
  }
  const endDrag = (event: PointerEvent<HTMLDivElement>) => {
    if (!drag.current) return
    drag.current = false
    setDragging(false)
    event.currentTarget.releasePointerCapture?.(event.pointerId)
    latest.current.onCommit?.(latest.current.x, latest.current.y)
  }
  const snap = av.guard((anchor: PadAnchor) => {
    if (readOnly) return
    onAnchor?.(anchor)
    moveTo(anchor.x, anchor.y)
    onCommit?.(anchor.x, anchor.y)
  })

  const pct = (n: number) => `${Math.round(n * 100)} %`
  const pad = (
    <div
      {...av.props}
      aria-label={rest['aria-label'] ?? label ?? dotLabel}
      data-ds-dragging={dragging || undefined}
      className={cx('ds-pad', readOnly && 'ds-pad--readonly', 'ds-greyable', className)}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={endDrag}
      onPointerCancel={endDrag}
    >
      {anchorList.map((anchor) => (
        <button
          key={anchor.id}
          type="button"
          data-ds-anchor={anchor.id}
          data-cut-part="anchor"
          data-cut-part-key={anchor.id}
          aria-label={anchor.label}
          title={anchor.label}
          aria-disabled={av.greyed ? true : undefined}
          className="ds-pad__anchor ds-focusable ds-greyable"
          style={{ left: `${anchor.x * 100}%`, top: `${anchor.y * 100}%` }}
          onClick={() => snap(anchor)}
        />
      ))}
      <span
        ref={dot}
        role="slider"
        tabIndex={0}
        aria-label={dotLabel}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(x * 100)}
        aria-valuetext={`x ${pct(x)}, y ${pct(y)}`}
        aria-readonly={readOnly || undefined}
        aria-disabled={av.greyed ? true : undefined}
        data-cut-part="dot"
        data-ds-editable=""
        className={cx('ds-pad__dot', 'ds-focusable', dragging && 'ds-pad__dot--drag')}
        style={{ left: `${x * 100}%`, top: `${y * 100}%` }}
      >
        {dotContent ? <span className="ds-pad__dot-content">{dotContent}</span> : null}
      </span>
    </div>
  )
  if (!framed) return <>{pad}{av.reason}{av.tooltip}</>
  return (
    <Field label={label} htmlFor={padId} help={help} inline={inline} reason={av.reason}>
      {pad}
      {av.tooltip}
    </Field>
  )
}
