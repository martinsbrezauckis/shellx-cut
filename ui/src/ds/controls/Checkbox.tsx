// Checkbox (design 8.2 Checkbox): an independent choice inside a form or a multi-select list.
// A native <input type="checkbox"> drawn as a 16 px box: `checked`, `onChange(e)`,
// `e.target.checked` and every `data-cut-*` of today's sites work unchanged. Checked fills the
// box with a tick, `indeterminate` shows a dash (the input's own indeterminate property, which
// assistive technology reads as "mixed"; a native checkbox takes no aria-checked).
//
//   <Checkbox label="Only unused" checked={on} onChange={(e) => setOn(e.target.checked)} />
//   <Checkbox aria-label="Select clip 3" checked={row} onChange={toggleRow} />        no visible label
//
// Greyed: aria-disabled, focusable, the reason in the Reason line beside it (default place
// `inline`) or as a tooltip. `invalid` + `errorText`: aria-invalid, the border turns red and
// the error sits below with an icon and its words (never colour alone). Busy: aria-busy,
// changes ignored, a spinner in the box. `className` goes on the label; the rest on the input.

import { useEffect, useRef, type InputHTMLAttributes, type ReactNode, type Ref } from 'react'
import { Check, CircleAlert, Minus } from 'lucide-react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, mergeIds, Spinner, useControlAvailability, useMergedRefs, useStableId, type ControlAvailabilityOptions, type ReasonPlace } from '../base'
import { isBusy, tipOf, type BusyProp } from './parts'

export interface CheckboxProps extends Omit<InputHTMLAttributes<HTMLInputElement>, 'type' | 'size' | 'disabled' | 'title' | 'children'> {
  ref?: Ref<HTMLInputElement>
  label?: ReactNode
  /** A help line under the label (in the description). */
  hint?: ReactNode
  indeterminate?: boolean
  invalid?: boolean
  errorText?: string
  busy?: BusyProp
  availability?: ControlAnswer
  /** Default `inline`. */
  reasonPlace?: Exclude<ReasonPlace, 'group'>
  onNext?: ControlAvailabilityOptions['onNext']
  tooltip?: string
  shortcut?: string
  tipOpen?: boolean
}

export function Checkbox({
  label, hint, indeterminate = false, invalid, errorText, busy, availability, reasonPlace = 'inline', onNext, tooltip, shortcut, tipOpen,
  className, ref, ...rest
}: CheckboxProps) {
  const own = useRef<HTMLInputElement | null>(null)
  const merged = useMergedRefs<HTMLInputElement>(ref, own)
  useEffect(() => { if (own.current) own.current.indeterminate = indeterminate }, [indeterminate])
  const hintId = useStableId('ds-hint')
  const errorId = useStableId('ds-error')
  const av = useControlAvailability(
    { availability, busy: isBusy(busy), reason: reasonPlace, onNext, tip: tipOf(tooltip, shortcut), tipOpen },
    {
      ...rest, ref: merged, type: 'checkbox' as const,
      ...(invalid ? { 'aria-invalid': true as const } : {}),
      'aria-describedby': mergeIds(rest['aria-describedby'], hint ? hintId : undefined, invalid && errorText ? errorId : undefined),
    },
  )
  return (
    <div className="ds-choice ds-choice--check">
      <label className={cx('ds-check', av.greyed && 'is-greyed', busy === true && 'is-busy', invalid && 'is-invalid', className)}>
        <input {...av.props} className="ds-choice__input ds-focusable ds-greyable" />
        <span className="ds-check__box" aria-hidden="true">
          {busy === true ? <Spinner size="sm" /> : (
            <>
              <Check className="ds-check__tick" strokeWidth={3} absoluteStrokeWidth focusable="false" />
              <Minus className="ds-check__dash" strokeWidth={3} absoluteStrokeWidth focusable="false" />
            </>
          )}
        </span>
        {label !== undefined && label !== null && <span className="ds-choice__text">{label}</span>}
      </label>
      {hint ? <span id={hintId} className="ds-choice__hint">{hint}</span> : null}
      {invalid && errorText ? (
        <span id={errorId} className="ds-choice__error"><CircleAlert className="ds-icon ds-icon--sm" aria-hidden="true" focusable="false" />{errorText}</span>
      ) : null}
      {av.reason}
      {av.tooltip}
    </div>
  )
}
