// Number field (design 8.3 "Number field"): a number with an optional unit, the
// Inspector's workhorse. Right-aligned mono tabular text in a native <input> (role
// spinbutton), an optional unit suffix and an optional 20 px stepper.
//
// Editing model (decided from today's sites; numberModel.ts holds the rules):
//   typing       updates the text; every FINISHED number inside the range is reported
//                to `onPreview` (live feedback), the raw text to `onDraftChange`
//   Enter, Tab, blur, outside press commit: `onCommit(value)`. Unmount discards
//                an unfinished draft. Escape restores the last committed value
//                (and calls `onPreview` with it again). Text that is not a number is
//                not an edit: it is restored and nothing is committed.
//   Up, Down     one step (Shift x10, Alt x0.1); PageUp, PageDown x10 steps: the text
//                and `onPreview` follow, the commit comes with Enter or blur (so one
//                run of arrow presses is one edit, not one undo step per press)
//   stepper      the 20 px buttons step on each press and repeat while held; one
//                commit when released
//   scrub        with `scrub` the visible label is a drag handle (After Effects,
//                Premiere, Resolve): one pixel = one step, Shift x10, Alt x0.1, one
//                commit on release; a double-click on the label resets to `defaultValue`
// Out of range: `outOfRange="clamp"` (default) commits the nearest allowed value;
// `"reject"` commits nothing, keeps the text and marks the field invalid (`onReject`).
//
// The box (`ds-num`) takes `className`; every other native prop goes to the <input>
// (data-cut-*, id, aria-*, title, handlers). The unit is read with the value
// (aria-valuetext). Greyed: the input is read-only and focusable; the arrows, the
// stepper and the scrub explain (kind text + editKeys).

import { ChevronDown, ChevronUp } from 'lucide-react'
import {
  useCallback, useEffect, useRef, useState,
  type ButtonHTMLAttributes, type ChangeEvent, type FocusEvent, type InputHTMLAttributes, type KeyboardEvent, type MouseEvent, type PointerEvent, type ReactNode, type Ref,
} from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, mergeIds, useControlAvailability, useMergedRefs, useStableId, type ReasonNext, textTraits } from '../base'
import { Field, fieldDescribedBy } from './Field'
import { useProjectSessionFence } from './ProjectSessionFence'
import {
  clampTo, decideCommit, decimalsOf, formatNumber, isFraction, parseNumber, previewValue, scrubbedValue, steppedValue, type OutOfRange,
} from './numberModel'

/** `scrub` makes the visible label a drag handle: with no `label` there is nothing to drag, so `scrub` without `label` is a type error. */
export type NumberScrub = { scrub?: false; label?: string } | { scrub: true; label: string }

export type NumberFieldProps = NumberFieldBaseProps & NumberScrub

export interface NumberFieldBaseProps extends Omit<InputHTMLAttributes<HTMLInputElement>, 'value' | 'size' | 'min' | 'max' | 'step' | 'type' | 'defaultValue' | 'role'> {
  ref?: Ref<HTMLInputElement>
  /** The committed value; null shows the placeholder (nothing, or a mixed selection). */
  value: number | null
  min?: number
  max?: number
  step?: number
  /** Decimals shown; default: what `step` needs. */
  precision?: number
  /** Whole numbers only: a typed fraction never reaches the owner, its whole part does (2.5 -> 2; the field shows `errorText` while the draft is a fraction); Arrow keys step whole. Implies precision 0. */
  integer?: boolean
  /** A unit suffix ("ms", "%", "x"); read with the value. */
  unit?: string
  /** xs (20 px, 52 px wide, micro mono type) is for a dense rail such as the audio track header; do not combine it with `stepper`. */
  size?: 'xs' | 'sm' | 'md'
  /** Show the 20 px up/down stepper. */
  stepper?: boolean
  /** Double-click on the label resets to this value (and commits it). */
  defaultValue?: number
  outOfRange?: OutOfRange
  /** Enter commits and then leaves the field (the Inspector row's behaviour). */
  blurOnEnter?: boolean
  /** Every finished number inside the range while typing, stepping or scrubbing. */
  onPreview?: (value: number) => void
  /** Enter, blur, a released scrub or stepper, a reset. */
  onCommit: (value: number) => void
  /** The raw text after every change (a site that validates a string itself). */
  onDraftChange?: (text: string) => void
  /** `outOfRange="reject"` refused this number. */
  onReject?: (value: number) => void
  /** Name for assistive technology and, with `scrub` or a Field, the visible label. */
  label?: string
  help?: ReactNode
  invalid?: boolean
  errorText?: string
  inline?: boolean
  availability?: ControlAnswer
  reasonPlace?: 'tooltip' | 'inline'
  onNext?: ReasonNext
  /** Props for the stepper buttons (keep a data-cut-* id). */
  stepUpProps?: ButtonHTMLAttributes<HTMLButtonElement>
  stepDownProps?: ButtonHTMLAttributes<HTMLButtonElement>
}

const HOLD_DELAY_MS = 400
const HOLD_REPEAT_MS = 70

export function NumberField({
  ref, value, min, max, step = 1, precision, integer, unit, size = 'sm', stepper, scrub, defaultValue, outOfRange = 'clamp', blurOnEnter,
  onPreview, onCommit, onDraftChange, onReject, label, help, invalid, errorText, inline, availability, reasonPlace, onNext, stepUpProps, stepDownProps,
  className, id, readOnly, onChange, onKeyDown, onFocus, onBlur, onPointerDown, ...rest
}: NumberFieldProps) {
  const generated = useStableId('ds-num')
  const inputId = id ?? generated
  const places = integer ? 0 : precision ?? decimalsOf(step)
  const framed = Boolean(label || help || errorText)
  const [draft, setDraft] = useState<string | null>(null)
  const fence = useProjectSessionFence()
  const draftSession = useRef<number | null>(null)
  const [rejected, setRejected] = useState(false)
  const inputEl = useRef<HTMLInputElement | null>(null)
  const mergedRef = useMergedRefs<HTMLInputElement>(ref, inputEl)
  const focused = useRef(false)
  const commitBlocked = useRef(false)
  const pointerFocus = useRef(false)
  const text = draft ?? formatNumber(value, places)
  const typed = parseNumber(text)
  const shown = (integer && typed !== null ? Math.trunc(typed) : typed) ?? value ?? Number.NaN

  const latest = useRef({ value, text, draft, places, min, max, step, outOfRange, integer, onPreview, onCommit, onDraftChange, onReject })
  latest.current = { value, text, draft, places, min, max, step, outOfRange, integer, onPreview, onCommit, onDraftChange, onReject }

  // A new value from outside replaces the text unless the person is typing in it.
  useEffect(() => { if (!focused.current) setDraft(null) }, [value])

  const discardStale = useCallback(() => {
    if (!fence || fence.current() === (draftSession.current ?? fence.rendered)) return false
    const state = latest.current
    latest.current = { ...state, draft: null }
    setDraft(null)
    draftSession.current = null
    setRejected(false)
    return true
  }, [fence])

  const edit = useCallback((next: string, preview: boolean) => {
    const state = latest.current
    if (state.draft === null) draftSession.current = fence?.rendered ?? null
    if (discardStale()) return
    latest.current = { ...state, text: next, draft: next }
    setDraft(next)
    setRejected(Boolean(state.integer) && isFraction(next))
    state.onDraftChange?.(next)
    if (preview) {
      const previewed = previewValue(next, state.places, state.outOfRange, state.min, state.max, state.integer)
      if (previewed !== null) state.onPreview?.(previewed)
    }
  }, [discardStale, fence])

  const restore = useCallback(() => {
    const state = latest.current
    const dirty = state.draft !== null
    latest.current = { ...state, draft: null, text: formatNumber(state.value, state.places) }
    setDraft(null)
    draftSession.current = null
    setRejected(false)
    if (dirty) {
      state.onDraftChange?.(formatNumber(state.value, state.places))
      if (typeof state.value === 'number') state.onPreview?.(state.value)
    }
  }, [])

  /** Finishing a draft. `force`: Enter commits even an unchanged number. */
  const commitText = useCallback((force: boolean) => {
    const state = latest.current
    if (state.draft === null && !force) return
    if (discardStale()) return
    if (commitBlocked.current) { restore(); return }
    const decision = decideCommit(state.text, state.places, state.outOfRange, state.min, state.max, state.integer)
    if (decision.kind === 'revert') { restore(); return }
    if (decision.kind === 'reject') { setRejected(true); state.onReject?.(decision.value); return }
    latest.current = { ...state, draft: null, text: formatNumber(decision.value, state.places) }
    setDraft(null)
    draftSession.current = null
    setRejected(false)
    if (decision.value !== state.value || force) {
      state.onDraftChange?.(formatNumber(decision.value, state.places))
      state.onCommit(decision.value)
    }
  }, [discardStale, restore])

  // Window capture precedes document-level drawer/popover dismissal regardless
  // of listener registration order. Only the person's focused field may finish;
  // synthetic presses and cleanup must never commit an abandoned draft.
  // Do not move focus or consume the press: WKWebView may keep focus on blank space.
  useEffect(() => {
    const outside = (event: globalThis.PointerEvent) => {
      if (event.isTrusted && inputEl.current === document.activeElement
        && !inputEl.current?.closest('.ds-num')?.contains(event.target as Node)) commitText(false)
    }
    window.addEventListener('pointerdown', outside, true)
    return () => { window.removeEventListener('pointerdown', outside, true) }
  }, [commitText])

  const av = useControlAvailability(
    {
      availability,
      reason: reasonPlace ?? (framed ? 'inline' : 'tooltip'),
      kind: 'text',
      editKeys: ['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown'],
      onNext,
    },
    {
      ...textTraits(),
      ...rest,
      id: inputId,
      ref: mergedRef,
      readOnly,
      type: 'text' as const,
      inputMode: 'decimal' as const,
      role: 'spinbutton' as const,
      value: text,
      placeholder: rest.placeholder,
      'aria-valuemin': min,
      'aria-valuemax': max,
      'aria-valuenow': Number.isFinite(shown) ? shown : undefined,
      'aria-valuetext': text === '' ? undefined : unit ? `${text} ${unit}` : text,
      'aria-describedby': mergeIds(rest['aria-describedby'], fieldDescribedBy(inputId, { help, error: (invalid || rejected) && errorText })),
      onChange: (event: ChangeEvent<HTMLInputElement>) => {
        if (discardStale()) return
        onChange?.(event)
        edit(event.currentTarget.value, true)
      },
      onFocus: (event: FocusEvent<HTMLInputElement>) => {
        onFocus?.(event)
        focused.current = true
        if (!pointerFocus.current) event.currentTarget.select()
        pointerFocus.current = false
      },
      onBlur: (event: FocusEvent<HTMLInputElement>) => {
        if (!discardStale()) onBlur?.(event)
        focused.current = false
        commitText(false)
      },
      onPointerDown: (event: PointerEvent<HTMLInputElement>) => {
        onPointerDown?.(event)
        pointerFocus.current = true
      },
      onKeyDown: (event: KeyboardEvent<HTMLInputElement>) => {
        if (discardStale()) { event.preventDefault(); return }
        onKeyDown?.(event)
        if (event.defaultPrevented) return
        const state = latest.current
        if (event.key === 'Enter') {
          event.preventDefault()
          commitText(true)
          if (blurOnEnter) event.currentTarget.blur()
          else event.currentTarget.select()
          return
        }
        if (event.key === 'Tab') { commitText(false); return }
        if (event.key === 'Escape') {
          if (state.draft !== null) { event.preventDefault(); event.stopPropagation(); restore() }
          return
        }
        const direction = event.key === 'ArrowUp' || event.key === 'PageUp' ? 1 : event.key === 'ArrowDown' || event.key === 'PageDown' ? -1 : 0
        if (direction === 0) return
        event.preventDefault()
        const base = parseNumber(state.text) ?? state.value ?? (typeof state.min === 'number' ? state.min : 0)
        const next = steppedValue(base, direction, state.step, state.places, { shift: event.shiftKey, alt: event.altKey && !state.integer, page: event.key.startsWith('Page') }, state.min, state.max)
        edit(formatNumber(next, state.places), false)
        if (discardStale()) return
        state.onPreview?.(next)
      },
    },
  )
  const { guard } = av
  // A track can become locked while a draft is focused. Every completion path,
  // including the native outside listener, must honor the current availability.
  commitBlocked.current = av.blocked || Boolean(readOnly) || Boolean(rest.disabled)

  // ---- stepper: one step per press, repeating while held, one commit on release ----
  const hold = useRef<{ timer: ReturnType<typeof setTimeout> | null; moved: boolean }>({ timer: null, moved: false })
  const stopHold = useCallback(() => {
    if (hold.current.timer) clearTimeout(hold.current.timer)
    hold.current.timer = null
    if (hold.current.moved) {
      hold.current.moved = false
      commitText(true)
    }
  }, [commitText])
  useEffect(() => () => { if (hold.current.timer) clearTimeout(hold.current.timer) }, [])
  const stepOnce = useCallback((direction: 1 | -1, shift: boolean) => {
    if (discardStale()) return
    const state = latest.current
    const base = parseNumber(state.text) ?? state.value ?? (typeof state.min === 'number' ? state.min : 0)
    const next = steppedValue(base, direction, state.step, state.places, { shift }, state.min, state.max)
    // `edit` keeps `latest` current for the next repeat and captures this session.
    edit(formatNumber(next, state.places), false)
    if (discardStale()) return
    state.onPreview?.(next)
    hold.current.moved = true
  }, [discardStale, edit])
  const startHold = guard((direction: 1 | -1, shift: boolean) => {
    inputEl.current?.focus({ preventScroll: true })
    stepOnce(direction, shift)
    const repeat = () => { stepOnce(direction, shift); hold.current.timer = setTimeout(repeat, HOLD_REPEAT_MS) }
    hold.current.timer = setTimeout(repeat, HOLD_DELAY_MS)
  })

  // ---- scrub on the label ----
  const scrubState = useRef<{ x: number; start: number; moved: boolean; id: number } | null>(null)
  const startScrub = guard((event: PointerEvent<HTMLLabelElement>) => {
    const state = latest.current
    const start = parseNumber(state.text) ?? state.value ?? 0
    scrubState.current = { x: event.clientX, start, moved: false, id: event.pointerId }
    event.currentTarget.setPointerCapture?.(event.pointerId)
  })
  const labelProps = scrub ? {
    className: 'ds-field__label--scrub',
    onPointerDown: (event: PointerEvent<HTMLLabelElement>) => {
      if (event.button !== 0 || event.pointerType === 'touch') return
      startScrub(event)
    },
    onPointerMove: (event: PointerEvent<HTMLLabelElement>) => {
      if (discardStale()) return
      const drag = scrubState.current
      if (!drag || drag.id !== event.pointerId) return
      const delta = event.clientX - drag.x
      if (!drag.moved && Math.abs(delta) < 3) return
      drag.moved = true
      const state = latest.current
      const next = scrubbedValue(drag.start, delta, state.step, state.places, { shift: event.shiftKey, alt: event.altKey && !state.integer }, state.min, state.max)
      edit(formatNumber(next, state.places), false)
      if (discardStale()) return
      state.onPreview?.(next)
    },
    onPointerUp: (event: PointerEvent<HTMLLabelElement>) => {
      const drag = scrubState.current
      if (!drag || drag.id !== event.pointerId) return
      scrubState.current = null
      event.currentTarget.releasePointerCapture?.(event.pointerId)
      if (drag.moved) commitText(true)
    },
    onPointerCancel: () => { scrubState.current = null; if (!discardStale()) restore() },
    // A drag is not a click: the label would otherwise focus the field after a scrub.
    onClick: (event: MouseEvent<HTMLLabelElement>) => { if (scrubState.current?.moved) event.preventDefault() },
    onDoubleClick: guard(() => {
      if (typeof defaultValue !== 'number') return
      if (discardStale()) return
      const state = latest.current
      const reset = clampTo(defaultValue, state.min, state.max)
      setDraft(null)
      state.onPreview?.(reset)
      state.onCommit(reset)
    }),
  } : undefined

  const invalidNow = invalid || rejected
  const box = (
    <span
      className={cx('ds-num', `ds-num--${size}`, 'ds-greyable', 'ds-greyable--filled', readOnly && 'ds-num--readonly', className)}
      aria-disabled={av.props['aria-disabled']}
      data-invalid={invalidNow || undefined}
    >
      <input
        {...av.props}
        aria-invalid={invalidNow || undefined}
        className="ds-num__input ds-greyable"
      />
      {unit ? <span className="ds-num__unit" aria-hidden="true">{unit}</span> : null}
      {stepper ? (
        <span className="ds-num__step" aria-hidden="true">
          {([1, -1] as const).map((direction) => (
            <button
              key={direction}
              type="button"
              tabIndex={-1}
              {...(direction === 1 ? stepUpProps : stepDownProps)}
              className="ds-num__stepbtn"
              data-cut-part="stepper"
              data-cut-part-key={direction === 1 ? 'up' : 'down'}
              onPointerDown={(event) => { if (event.button === 0) { event.preventDefault(); startHold(direction, event.shiftKey) } }}
              onPointerUp={stopHold}
              onPointerLeave={stopHold}
              onPointerCancel={stopHold}
            >
              {direction === 1 ? <ChevronUp className="ds-icon ds-icon--sm" focusable="false" /> : <ChevronDown className="ds-icon ds-icon--sm" focusable="false" />}
            </button>
          ))}
        </span>
      ) : null}
    </span>
  )
  if (!framed) return <>{box}{av.reason}{av.tooltip}</>
  return (
    <Field label={label} htmlFor={inputId} help={help} errorText={errorText} invalid={invalidNow} inline={inline} reason={av.reason} labelProps={labelProps}>
      {box}
      {av.tooltip}
    </Field>
  )
}
