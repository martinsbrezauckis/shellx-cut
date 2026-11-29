// Slider (design 8.3 "Slider"): adjust a continuous or stepped value, always paired with
// a number field or a readout that shows the exact value (the slider's accessible value
// is aria-valuetext, which `formatValue` writes).
//
// Own implementation, not a native <input type="range">: the same look and the same
// keys on Windows, macOS and Linux, a 24 px thumb hit area, and a second thumb for
// ranges. The thumb is the interactive element: role slider, focusable, aria-valuenow /
// min / max / valuetext. Every unknown prop (data-cut-*, id, aria-label, title) goes to
// the thumb (the first thumb of a range; `endProps` is for the second).
//
// Model: `onChange(value)` runs on every move (a drag, a key press); `onCommit(value)`
// runs once when the drag ends and when a key run ends (key up), so a site that asks the
// engine only on release (PropertyRow, the mixer fader) wires onCommit. A double-click on
// the track or thumb resets to `defaultValue`. `origin` makes the fill start at a value
// other than the minimum (a pan slider fills from its centre). While dragging, a value
// bubble above the thumb shows `formatValue(value)`.
//
// Keyboard: Left/Down and Right/Up one step (Shift x10), PageUp/PageDown x10, Home, End.
// Greyed: aria-disabled and focusable; a press, a key or a drag explains and changes nothing.
// A range greys both thumbs; the reason shows on the first thumb (the second one has its own tooltip).

import { useCallback, useLayoutEffect, useRef, useState, type HTMLAttributes, type KeyboardEvent, type PointerEvent, type ReactNode, type Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, Layer, layerClassName, mergeIds, placeFloating, scopeOf, useControlAvailability, useMergedRefs, useStableId, type ReasonNext } from '../base'
import { Field, fieldDescribedBy, fieldIds } from './Field'
import { useProjectSessionFence } from './ProjectSessionFence'
import { fractionOf, nearestThumb, snapValue, valueAfterKey, valueAtFraction, withThumb } from './sliderModel'

export type SliderValue = number | readonly [number, number]

export interface SliderProps<V extends SliderValue = number> extends Omit<HTMLAttributes<HTMLSpanElement>, 'onChange' | 'defaultValue' | 'role'> {
  ref?: Ref<HTMLSpanElement>
  /** A number, or [low, high] for a range with two thumbs. */
  value: V
  min?: number
  max?: number
  step?: number
  onChange?: (value: V) => void
  /** The drag or the key run ended. */
  onCommit?: (value: V) => void
  /** Double-click resets to this value (onChange, then onCommit). */
  defaultValue?: V
  /** The fill starts here instead of at the minimum (a pan slider: 0). Single sliders only. */
  origin?: number
  /** The text of a value, for aria-valuetext and the drag bubble. Default: the number. */
  formatValue?: (value: number) => string
  /** The names of the two thumbs of a range (assistive technology), e.g. ["Start", "End"]. */
  thumbLabels?: readonly [string, string]
  /** More props for the second thumb of a range. */
  endProps?: HTMLAttributes<HTMLSpanElement>
  size?: 'sm' | 'md'
  /** Visible label (draws the Field shell). Otherwise name the thumb with aria-label. */
  label?: string
  help?: ReactNode
  inline?: boolean
  availability?: ControlAnswer
  reasonPlace?: 'tooltip' | 'inline'
  onNext?: ReasonNext
}

function ValueBubble({ anchor, text, open }: { anchor: HTMLElement | null; text: string; open: boolean }) {
  const [element, setElement] = useState<HTMLDivElement | null>(null)
  // The thumb moves without changing size, so the base layer's observers do not see it: place on every value.
  useLayoutEffect(() => {
    if (open && anchor && element) placeFloating(anchor, element, { side: 'top', align: 'center' })
  }, [open, anchor, element, text])
  if (!open || !anchor) return null
  const scope = scopeOf(anchor)
  return (
    <Layer>
      <div ref={setElement} aria-hidden="true" data-theme={scope.theme} className={cx(layerClassName('tooltip'), 'ds-tip', 'ds-slider__bubble', scope.media && 'ds-on-media')}>{text}</div>
    </Layer>
  )
}

/** The second thumb of a range: its own availability wiring (a hook belongs to one element). */
function EndThumb({ thumbProps, availability }: { thumbProps: { [name: string]: unknown }; availability?: ControlAnswer }) {
  const av = useControlAvailability({ availability, reason: 'tooltip', kind: 'value' }, thumbProps)
  return <><span {...(av.props as HTMLAttributes<HTMLSpanElement>)} />{av.tooltip}</>
}

export function Slider<V extends SliderValue = number>(props: SliderProps<V>) {
  const fence = useProjectSessionFence()
  const interactionSession = useRef<number | null>(null)
  const {
    ref, value, min = 0, max = 100, step = 1, onChange, onCommit, defaultValue, origin, formatValue, thumbLabels, endProps, size = 'md',
    label, help, inline, availability, reasonPlace, onNext, className, id, onKeyDown, onKeyUp, ...rest
  } = props
  const isRange = Array.isArray(value)
  const values: number[] = isRange ? [...(value as readonly [number, number])] : [value as number]
  const text = formatValue ?? ((n: number) => String(n))
  const framed = Boolean(label || help)
  const generated = useStableId('ds-slider')
  const thumbId = id ?? generated
  const track = useRef<HTMLDivElement | null>(null)
  const thumbs = useRef<Array<HTMLElement | null>>([null, null])
  const [dragging, setDragging] = useState<number | null>(null)
  const dragIndex = useRef<number | null>(null)
  const keyRun = useRef(false)
  const first = useMergedRefs<HTMLSpanElement>(ref, (el: HTMLSpanElement | null) => { thumbs.current[0] = el })
  const latest = useRef({ values, min, max, step, isRange, onChange, onCommit })
  latest.current = { values, min, max, step, isRange, onChange, onCommit }

  const emit = useCallback((next: number[], commit: boolean) => {
    const state = latest.current
    if (!commit && interactionSession.current === null) interactionSession.current = fence?.rendered ?? null
    if (fence && fence.current() !== (interactionSession.current ?? fence.rendered)) {
      if (commit) interactionSession.current = null
      return
    }
    const out = (state.isRange ? [next[0], next[1]] : next[0]) as V
    if (commit) { interactionSession.current = null; state.onCommit?.(out) }
    else state.onChange?.(out)
  }, [fence])

  const move = useCallback((index: number, nextValue: number) => {
    const state = latest.current
    const next = withThumb(state.values, index, nextValue)
    if (next.every((v, i) => v === state.values[i])) return state.values
    emit(next, false)
    // `latest` is read by the next move before React re-renders.
    latest.current = { ...state, values: next }
    return next
  }, [emit])

  const fractionAt = (clientX: number) => {
    const rect = track.current?.getBoundingClientRect()
    return rect && rect.width > 0 ? (clientX - rect.left) / rect.width : 0
  }

  const av = useControlAvailability(
    { availability, reason: reasonPlace ?? (framed ? 'inline' : 'tooltip'), kind: 'value', onNext },
    {
      ...rest,
      id: thumbId,
      ref: first,
      role: 'slider' as const,
      tabIndex: 0,
      'aria-valuemin': min,
      'aria-valuemax': max,
      'aria-valuenow': values[0],
      'aria-valuetext': text(values[0]),
      'aria-orientation': 'horizontal' as const,
      'aria-label': isRange && thumbLabels ? thumbLabels[0] : rest['aria-label'],
      'aria-labelledby': rest['aria-labelledby'] ?? (label && !(isRange && thumbLabels) ? fieldIds(thumbId).label : undefined),
      'aria-describedby': mergeIds(rest['aria-describedby'], fieldDescribedBy(thumbId, { help })),
      onKeyDown: (event: KeyboardEvent<HTMLSpanElement>) => handleKey(event, 0, onKeyDown),
      onKeyUp: (event: KeyboardEvent<HTMLSpanElement>) => handleKeyUp(event, onKeyUp),
    },
  )
  const { guard } = av

  function handleKey(event: KeyboardEvent<HTMLSpanElement>, index: number, theirs?: (event: KeyboardEvent<HTMLSpanElement>) => void) {
    theirs?.(event)
    if (event.defaultPrevented) return
    const state = latest.current
    const next = valueAfterKey(event.key, state.values[index], state.min, state.max, state.step, event.shiftKey)
    if (next === null) return
    event.preventDefault()
    event.stopPropagation()
    keyRun.current = true
    move(index, next)
  }
  function handleKeyUp(event: KeyboardEvent<HTMLSpanElement>, theirs?: (event: KeyboardEvent<HTMLSpanElement>) => void) {
    theirs?.(event)
    if (!keyRun.current) return
    keyRun.current = false
    emit(latest.current.values, true)
  }

  const startDrag = guard((event: PointerEvent<HTMLDivElement>) => {
    const state = latest.current
    const onThumb = (event.target as HTMLElement).closest<HTMLElement>('[data-ds-thumb]')
    const pressed = valueAtFraction(fractionAt(event.clientX), state.min, state.max, state.step)
    const index = onThumb ? Number(onThumb.dataset.dsThumb) : state.isRange ? nearestThumb(state.values, pressed) : 0
    dragIndex.current = index
    setDragging(index)
    event.currentTarget.setPointerCapture?.(event.pointerId)
    thumbs.current[index]?.focus({ preventScroll: true })
    // A press on the thumb itself keeps the value until it moves; a press on the track jumps there.
    if (!onThumb) move(index, pressed)
  })
  const onTrackPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return
    event.preventDefault() // no text selection while dragging
    startDrag(event)
  }
  const onTrackPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    const index = dragIndex.current
    if (index === null) return
    const state = latest.current
    move(index, valueAtFraction(fractionAt(event.clientX), state.min, state.max, state.step))
  }
  const endDrag = (event: PointerEvent<HTMLDivElement>) => {
    if (dragIndex.current === null) return
    dragIndex.current = null
    setDragging(null)
    event.currentTarget.releasePointerCapture?.(event.pointerId)
    emit(latest.current.values, true)
  }
  const reset = guard(() => {
    if (defaultValue === undefined) return
    const next = (Array.isArray(defaultValue) ? [...(defaultValue as readonly [number, number])] : [defaultValue as number]).map((v) => snapValue(v, min, max, step))
    emit(next, false)
    emit(next, true)
  })

  const base = origin ?? min
  const startFraction = isRange ? fractionOf(values[0], min, max) : fractionOf(Math.min(base, values[0]), min, max)
  const endFraction = isRange ? fractionOf(values[1], min, max) : fractionOf(Math.max(base, values[0]), min, max)
  const greyed = Boolean(availability && availability.state !== 'ready')
  const secondProps: HTMLAttributes<HTMLSpanElement> & { [name: string]: unknown } = {
    ...endProps,
    role: 'slider',
    tabIndex: 0,
    'aria-valuemin': min,
    'aria-valuemax': max,
    'aria-valuenow': values[1],
    // A single slider has no second value: a formatter that is not total (toFixed) must never see undefined.
    'aria-valuetext': isRange ? text(values[1]) : undefined,
    'aria-orientation': 'horizontal',
    'aria-label': thumbLabels ? thumbLabels[1] : endProps?.['aria-label'],
  }

  const control = (
    <div
      ref={track}
      className={cx('ds-slider', `ds-slider--${size}`, isRange && 'ds-slider--range', className)}
      data-ds-disabled={greyed || undefined}
      onPointerDown={onTrackPointerDown}
      onPointerMove={onTrackPointerMove}
      onPointerUp={endDrag}
      onPointerCancel={endDrag}
      onDoubleClick={() => reset()}
    >
      <div className="ds-slider__track">
        <div className="ds-slider__fill" style={{ left: `${startFraction * 100}%`, width: `${(endFraction - startFraction) * 100}%` }} />
        <span
          {...av.props}
          data-ds-thumb="0"
          data-ds-editable=""
          data-cut-part="thumb"
          data-cut-part-key="0"
          className={cx('ds-slider__thumb', 'ds-focusable', 'ds-greyable', dragging === 0 && 'ds-slider__thumb--drag')}
          style={{ left: `${fractionOf(values[0], min, max) * 100}%` }}
        />
        {isRange ? (
          <EndThumb
            availability={availability}
            thumbProps={{
              ...secondProps,
              'data-ds-thumb': '1',
              'data-ds-editable': '',
              'data-cut-part': 'thumb',
              'data-cut-part-key': '1',
              className: cx('ds-slider__thumb', 'ds-focusable', 'ds-greyable', dragging === 1 && 'ds-slider__thumb--drag'),
              style: { left: `${fractionOf(values[1], min, max) * 100}%` },
              ref: (element: HTMLSpanElement | null) => { thumbs.current[1] = element },
              onKeyDown: (event: KeyboardEvent<HTMLSpanElement>) => handleKey(event, 1, endProps?.onKeyDown),
              onKeyUp: (event: KeyboardEvent<HTMLSpanElement>) => handleKeyUp(event, endProps?.onKeyUp),
            }}
          />
        ) : null}
      </div>
      <ValueBubble anchor={dragging === null ? null : thumbs.current[dragging]} text={dragging === null ? '' : text(values[dragging])} open={dragging !== null} />
    </div>
  )
  if (!framed) return <>{control}{av.reason}{av.tooltip}</>
  return (
    <Field label={label} htmlFor={thumbId} help={help} inline={inline} reason={av.reason}>
      {control}
      {av.tooltip}
    </Field>
  )
}
