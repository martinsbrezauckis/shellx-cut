// Timecode field (design 8.3 "Timecode field"): edit or show a time as HH:MM:SS:FF.
// Mono tabular text in a native <input> (role textbox, named with the unit through
// aria-label / the Field label). Value in, value out is MILLISECONDS; the field converts
// through whole frames at `fps` (non-drop; see timecodeModel.ts).
//
// Editing (Premiere and Resolve): typing digits fills from the right (1 2 3 shows
// 00:00:01:23), Backspace removes the last digit, Enter or blur commits, Escape restores.
// Up and Down move one frame, Shift one second, and commit at once (a seek is not an edit
// to batch). A pasted timecode ("1:02:03", "12:05") is read as HH:MM:SS:FF from the right.
// `max` limits the time (a clip's length). Read-only shows the time, dashed, copyable.

import { useCallback, useEffect, useRef, useState, type ClipboardEvent, type FocusEvent, type InputHTMLAttributes, type KeyboardEvent, type ReactNode, type Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, mergeIds, useControlAvailability, useStableId, type ReasonNext, textTraits } from '../base'
import { Field, fieldDescribedBy } from './Field'
import { digitsOfFrames, formatDigits, formatMs, framesFromDigits, framesFromMs, MAX_DIGITS, msFromFrames, parseTimecode } from './timecodeModel'

export interface TimecodeFieldProps extends Omit<InputHTMLAttributes<HTMLInputElement>, 'value' | 'onChange' | 'size' | 'type' | 'defaultValue'> {
  ref?: Ref<HTMLInputElement>
  /** The time in milliseconds. */
  value: number
  /** Frames per second (default 30). */
  fps?: number
  /** Latest allowed time in milliseconds. */
  max?: number
  size?: 'sm' | 'md'
  /** Enter, blur, and each frame or second step. */
  onCommit: (ms: number) => void
  /** Called with the time the digits typed so far mean (live preview), before the commit. */
  onPreview?: (ms: number) => void
  label?: string
  help?: ReactNode
  invalid?: boolean
  errorText?: string
  inline?: boolean
  availability?: ControlAnswer
  reasonPlace?: 'tooltip' | 'inline'
  onNext?: ReasonNext
}

export function TimecodeField({
  ref, value, fps = 30, max, size = 'sm', onCommit, onPreview, label, help, invalid, errorText, inline, availability, reasonPlace, onNext,
  className, id, readOnly, onKeyDown, onFocus, onBlur, onPaste, ...rest
}: TimecodeFieldProps) {
  const generated = useStableId('ds-timecode')
  const inputId = id ?? generated
  const framed = Boolean(label || help || errorText)
  const [digits, setDigits] = useState<string | null>(null)
  const focused = useRef(false)
  const latest = useRef({ value, fps, max, digits, onCommit, onPreview })
  latest.current = { value, fps, max, digits, onCommit, onPreview }
  useEffect(() => { if (!focused.current) setDigits(null) }, [value])

  const limit = (ms: number) => Math.max(0, typeof max === 'number' ? Math.min(max, ms) : ms)
  const commitFrames = useCallback((frames: number) => {
    const state = latest.current
    const ms = limit(msFromFrames(frames, state.fps))
    setDigits(null)
    if (ms !== state.value) state.onCommit(ms)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [max])
  const commitDigits = useCallback(() => {
    const state = latest.current
    if (state.digits === null) return
    commitFrames(framesFromDigits(state.digits, state.fps))
  }, [commitFrames])

  const shown = digits === null ? formatMs(value, fps) : formatDigits(digits)
  const av = useControlAvailability(
    { availability, reason: reasonPlace ?? (framed ? 'inline' : 'tooltip'), kind: 'text', editKeys: ['ArrowUp', 'ArrowDown'] },
    {
      ...textTraits(),
      ...rest,
      id: inputId,
      ref,
      readOnly,
      type: 'text' as const,
      inputMode: 'numeric' as const,
      value: shown,
      'aria-describedby': mergeIds(rest['aria-describedby'], fieldDescribedBy(inputId, { help, error: invalid && errorText })),
      // The text is built from the digits typed, never edited as free text.
      onChange: () => {},
      onFocus: (event: FocusEvent<HTMLInputElement>) => { onFocus?.(event); focused.current = true; event.currentTarget.select() },
      onBlur: (event: FocusEvent<HTMLInputElement>) => { onBlur?.(event); focused.current = false; commitDigits() },
      onPaste: (event: ClipboardEvent<HTMLInputElement>) => {
        onPaste?.(event)
        if (event.defaultPrevented) return
        event.preventDefault()
        const frames = parseTimecode(event.clipboardData.getData('text'), latest.current.fps)
        if (frames !== null) commitFrames(frames)
      },
      onKeyDown: (event: KeyboardEvent<HTMLInputElement>) => {
        onKeyDown?.(event)
        if (event.defaultPrevented) return
        const state = latest.current
        const { key } = event
        if (/^\d$/.test(key) && !event.ctrlKey && !event.metaKey && !event.altKey) {
          event.preventDefault()
          const next = ((state.digits ?? '') + key).replace(/^0+(?=\d)/, '').slice(-MAX_DIGITS)
          setDigits(next)
          state.onPreview?.(limit(msFromFrames(framesFromDigits(next, state.fps), state.fps)))
          return
        }
        if (key === 'Backspace' || key === 'Delete') {
          event.preventDefault()
          const base = state.digits ?? digitsOfFrames(framesFromMs(state.value, state.fps), state.fps).replace(/^0+/, '')
          setDigits(key === 'Delete' ? '' : base.slice(0, -1))
          return
        }
        if (key === 'Enter') { event.preventDefault(); if (state.digits !== null) commitDigits(); else event.currentTarget.select(); return }
        if (key === 'Escape') {
          if (state.digits !== null) { event.preventDefault(); event.stopPropagation(); setDigits(null); state.onPreview?.(state.value) }
          return
        }
        if (key === 'ArrowUp' || key === 'ArrowDown') {
          event.preventDefault()
          const current = state.digits !== null ? framesFromDigits(state.digits, state.fps) : framesFromMs(state.value, state.fps)
          const stepFrames = event.shiftKey ? Math.max(1, Math.round(state.fps)) : 1
          commitFrames(Math.max(0, current + (key === 'ArrowUp' ? stepFrames : -stepFrames)))
        }
      },
    },
  )
  const input = (
    <input
      {...av.props}
      aria-invalid={invalid || undefined}
      className={cx('ds-timecode', `ds-timecode--${size}`, readOnly && 'ds-timecode--readonly', 'ds-focusable', 'ds-greyable', 'ds-greyable--filled', className)}
    />
  )
  if (!framed) return <>{input}{av.reason}{av.tooltip}</>
  return (
    <Field label={label} htmlFor={inputId} help={help} errorText={errorText} invalid={invalid} inline={inline} reason={av.reason}>
      {input}
      {av.tooltip}
    </Field>
  )
}
