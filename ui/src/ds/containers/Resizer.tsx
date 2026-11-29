// Divider and Resizer (design "Divider and resizer").
//
// Divider: a hairline between regions. Decorative by default (aria-hidden); `decorative={false}` makes it
// a real separator for assistive technology (a toolbar group boundary the person should hear).
//
// Resizer: the draggable splitter between two regions. Layout-neutral like today's divider (layout/Divider.tsx):
// the visible line is 1 px, the grab zone is wider and does not add layout width. It keeps TODAY'S CONTRACT
// WITH ITS CALLERS and adds the keyboard:
//   onDrag(clientX, clientY)   raw pointer position during a drag, the owner converts it to a size and clamps
//                              (app/useAppLayoutController.ts does, with its stored sizes and minimums)
//   data-cut-divider={id}      the addressable DOM hook (agents, tests)
// New:
//   value / min / max          the SIZE of the region the splitter resizes (any unit; px in the app). Given,
//                              the splitter takes focus (tabindex 0), exposes aria-valuenow/min/max and
//                              obeys the keys: arrows move the line by 8, Shift by 32, Home/End to min/max
//   onResize(next)             the size a key asks for, already clamped to min..max; the owner stores it
//   invert                     the region is AFTER the line (right rail, timeline): see resizerMath.ts
//   onReset()                  a double click (the design's reset to the default size)
//   onDragStart/onDragEnd      optional hooks for an owner that persists at the end
// Without `value` it is exactly today's splitter: pointer only, not a tab stop.
// A focusable separator needs a name (`label`); the owner says what it resizes ("Resize the timeline").
// While dragging, the body gets `ds-dragging-x` / `ds-dragging-y` (the cursor and no text selection over the
// whole window); the class and the listeners are removed on release, on cancel and on unmount.

import { useEffect, useRef, type HTMLAttributes, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent, type Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability'
import { cx, useControlAvailability } from '../base'
import { resizeByKey, RESIZE_STEP, RESIZE_STEP_LARGE, type Axis } from './resizerMath'

export interface ResizerProps extends Omit<HTMLAttributes<HTMLDivElement>, 'onDrag' | 'onDragStart' | 'onDragEnd'> {
  ref?: Ref<HTMLDivElement>
  /** x: a vertical line between columns (col-resize). y: a horizontal line between rows (row-resize). */
  axis: Axis
  /** The stable id: written to data-cut-divider. */
  id: string
  onDrag?: (clientX: number, clientY: number) => void
  onDragStart?: () => void
  onDragEnd?: () => void
  value?: number
  min?: number
  max?: number
  onResize?: (next: number) => void
  invert?: boolean
  onReset?: () => void
  step?: number
  largeStep?: number
  /** The name of the splitter, and what it controls (aria-controls). */
  label?: string
  controls?: string
  /** A rule can lock a splitter (greyed: it does not move, the reason shows). */
  availability?: ControlAnswer
}

export function Resizer({
  axis, id, onDrag, onDragStart, onDragEnd, value, min, max, onResize, invert, onReset, step = RESIZE_STEP, largeStep = RESIZE_STEP_LARGE,
  label, controls, availability, className, ref, onKeyDown, onDoubleClick, onPointerDown, ...rest
}: ResizerProps) {
  const stopDrag = useRef<(() => void) | null>(null)
  // Whatever happens (an unmount in the middle of a drag: the rail closes), the body is left clean.
  useEffect(() => () => stopDrag.current?.(), [])

  const av = useControlAvailability({ availability, kind: 'value', tip: null }, { ref, ...rest })
  const keyboard = value !== undefined && min !== undefined && max !== undefined
  const handlePointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    onPointerDown?.(event)
    if (event.defaultPrevented || event.button !== 0) return
    event.preventDefault()
    if (av.blocked) { av.explain(); return }
    const element = event.currentTarget
    const bodyClass = `ds-dragging-${axis}`
    stopDrag.current?.()
    try { element.setPointerCapture(event.pointerId) } catch { /* an element no longer in the page cannot capture: the drag below still works on the element */ }
    element.setAttribute('data-ds-dragging', '')
    document.body.classList.add(bodyClass)
    onDragStart?.()
    const move = (moved: PointerEvent) => onDrag?.(moved.clientX, moved.clientY)
    const end = () => {
      element.removeEventListener('pointermove', move)
      element.removeEventListener('pointerup', end)
      element.removeEventListener('pointercancel', end)
      element.removeEventListener('lostpointercapture', end)
      element.removeAttribute('data-ds-dragging')
      document.body.classList.remove(bodyClass)
      stopDrag.current = null
      onDragEnd?.()
    }
    stopDrag.current = end
    element.addEventListener('pointermove', move)
    element.addEventListener('pointerup', end)
    element.addEventListener('pointercancel', end)
    element.addEventListener('lostpointercapture', end)
  }

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    onKeyDown?.(event)
    if (event.defaultPrevented || !keyboard || event.target !== event.currentTarget) return
    if (event.altKey || event.ctrlKey || event.metaKey) return
    if (av.blocked) {
      if (['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) { event.preventDefault(); av.explain() }
      return
    }
    const next = resizeByKey({ key: event.key, shiftKey: event.shiftKey, axis, value, min, max, invert, step, largeStep })
    if (next === null) {
      // A splitter key that changes nothing (already at the end) is still taken: the arrow does not scroll the page.
      if (['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) event.preventDefault()
      return
    }
    event.preventDefault()
    onResize?.(next)
  }

  return (
    <>
    <div
      {...av.props}
      data-cut-part="handle"
      className={cx('ds-resizer', `ds-resizer--${axis}`, keyboard && 'ds-focusable', 'ds-greyable', className)}
      data-cut-divider={id}
      role="separator"
      aria-orientation={axis === 'x' ? 'vertical' : 'horizontal'}
      aria-label={label}
      aria-controls={controls}
      aria-valuenow={keyboard ? Math.round(value) : undefined}
      aria-valuemin={keyboard ? Math.round(min) : undefined}
      aria-valuemax={keyboard ? Math.round(max) : undefined}
      tabIndex={keyboard ? 0 : undefined}
      onPointerDown={handlePointerDown}
      onKeyDown={handleKeyDown}
      onDoubleClick={(event) => { onDoubleClick?.(event); if (!event.defaultPrevented && !av.blocked) onReset?.() }}
    />
    {av.tooltip}
    </>
  )
}

export interface DividerProps extends HTMLAttributes<HTMLDivElement> {
  ref?: Ref<HTMLDivElement>
  /** vertical: a line between items in a row (a toolbar group boundary). horizontal: a line between items in a column. */
  orientation?: 'vertical' | 'horizontal'
  /** true (default): only a look. false: a separator for assistive technology. */
  decorative?: boolean
}

export function Divider({ orientation = 'vertical', decorative = true, className, ref, ...rest }: DividerProps) {
  return (
    <div
      {...rest}
      ref={ref}
      className={cx('ds-divider', `ds-divider--${orientation}`, className)}
      {...(decorative ? { 'aria-hidden': true } : { role: 'separator', 'aria-orientation': orientation })}
    />
  )
}
