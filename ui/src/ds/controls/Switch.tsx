// Switch (design 8.2 Switch): an independent on/off setting that applies AT ONCE. In a form
// that has a Save button use a Checkbox instead. A native <input type="checkbox" role="switch">
// drawn as a track and a thumb: Space toggles (Enter does not), `e.target.checked` and the
// `checked` / `onChange` of today's sites work unchanged, and every `data-cut-*` goes on the input.
//
//   <Switch label="Show camera" checked={on} onChange={(e) => setOn(e.target.checked)} availability={answer} />
//
// The label is always visible (or pass aria-label). `hint` is a help line (in the description).
// `showState` adds the words On / Off after the label (`stateLabels` renames them). Greyed:
// aria-disabled, the reason in the Reason line beside it (default place `inline`: "the reason
// for disabled is shown beside it", design 8.2) or as a tooltip with `reasonPlace="tooltip"`.
// Busy: aria-busy, changes ignored, a spinner in the thumb. `className` goes on the label (the
// visible control); everything else on the input.

import type { InputHTMLAttributes, ReactNode, Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, mergeIds, Spinner, useControlAvailability, useStableId, type ControlAvailabilityOptions, type ReasonPlace } from '../base'
import { isBusy, tipOf, type BusyProp } from './parts'

export const DEFAULT_STATE_LABELS = ['Off', 'On'] as const

export interface SwitchProps extends Omit<InputHTMLAttributes<HTMLInputElement>, 'type' | 'role' | 'size' | 'disabled' | 'title' | 'children'> {
  ref?: Ref<HTMLInputElement>
  label?: ReactNode
  hint?: ReactNode
  showState?: boolean
  /** [off, on]. Default ["Off", "On"]. */
  stateLabels?: readonly [string, string]
  busy?: BusyProp
  availability?: ControlAnswer
  /** Default `inline`. */
  reasonPlace?: Exclude<ReasonPlace, 'group'>
  onNext?: ControlAvailabilityOptions['onNext']
  tooltip?: string
  shortcut?: string
  tipOpen?: boolean
}

export function Switch({
  label, hint, showState, stateLabels = DEFAULT_STATE_LABELS, busy, availability, reasonPlace = 'inline', onNext, tooltip, shortcut, tipOpen,
  className, ...rest
}: SwitchProps) {
  const hintId = useStableId('ds-hint')
  const av = useControlAvailability(
    { availability, busy: isBusy(busy), reason: reasonPlace, onNext, tip: tipOf(tooltip, shortcut), tipOpen },
    { ...rest, type: 'checkbox' as const, role: 'switch' as const, 'aria-describedby': mergeIds(rest['aria-describedby'], hint ? hintId : undefined) },
  )
  const checked = Boolean(rest.checked ?? rest.defaultChecked)
  return (
    <div className="ds-choice ds-choice--switch">
      <label className={cx('ds-switch', av.greyed && 'is-greyed', busy === true && 'is-busy', className)}>
        <input {...av.props} className="ds-choice__input ds-focusable ds-greyable" />
        <span className="ds-switch__track" aria-hidden="true">
          <span className="ds-switch__thumb">{busy === true && <Spinner size="sm" />}</span>
        </span>
        {label !== undefined && label !== null && <span className="ds-choice__text">{label}</span>}
        {showState && <span className="ds-switch__state" aria-hidden="true">{checked ? stateLabels[1] : stateLabels[0]}</span>}
      </label>
      {hint ? <span id={hintId} className="ds-choice__hint">{hint}</span> : null}
      {av.reason}
      {av.tooltip}
    </div>
  )
}
