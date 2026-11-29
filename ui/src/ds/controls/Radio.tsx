// Radio and radio group (design 8.2 Radio): ONE choice from 2 to 6 options that need words or a
// help line (for short labels use the Segmented control). Native <input type="radio"> drawn as a
// 16 px ring with an 8 px dot, so `checked`, `e.target.checked` and the `data-cut-*` of today's
// sites keep working.
//
//   <RadioGroup label="Mode" value={policy} onChange={setPolicy} options={[
//     { value: 'preview', label: 'Preview', hint: 'plan only, approve first', props: { 'data-cut-policy': 'preview' } },
//     { value: 'auto', label: 'Auto-fix', hint: 'apply low-risk fixes', availability: locked } ]} />
//
// Keyboard (WAI-ARIA radio group): Tab enters the group once, on the chosen option (the first when
// none is chosen); the arrow keys move AND choose (wrapping); a greyed option is focused but never
// chosen, so its reason is reachable. `onChange` of the group gets the value. A Radio outside a
// group is a plain native radio (`name`, `checked`, `onChange`). A standalone Radio needs its own `name` whenever the same radio is drawn twice in one document:
// radios with the same name are ONE group, so the second drawing unchecks the first (the sticker sheet had to use `useId` for it). Greyed: aria-disabled, the reason
// in the Reason line beside the option (default place `inline`) or as a tooltip. `className` goes
// on the label; the rest on the input.

import { createContext, useContext, type ChangeEvent, type HTMLAttributes, type InputHTMLAttributes, type KeyboardEvent, type ReactNode, type Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, mergeIds, Spinner, useControlAvailability, useStableId, type ControlAvailabilityOptions, type ReasonPlace } from '../base'
import { isBusy, tipOf, type BusyProp } from './parts'
import { isTypingTarget, radioStep } from './roving'

interface GroupContext {
  name: string
  value: string | null | undefined
  onChange: ((value: string) => void) | undefined
}
const Group = createContext<GroupContext | null>(null)

export interface RadioProps extends Omit<InputHTMLAttributes<HTMLInputElement>, 'type' | 'size' | 'disabled' | 'title' | 'children' | 'value'> {
  ref?: Ref<HTMLInputElement>
  /** The option's value (a string: it is the input's value). Required inside a group. */
  value: string
  label?: ReactNode
  /** A help line under the label (in the description). */
  hint?: ReactNode
  busy?: BusyProp
  availability?: ControlAnswer
  /** Default `inline`. */
  reasonPlace?: Exclude<ReasonPlace, 'group'>
  onNext?: ControlAvailabilityOptions['onNext']
  tooltip?: string
  shortcut?: string
  tipOpen?: boolean
}

export function Radio({
  value, label, hint, busy, availability, reasonPlace = 'inline', onNext, tooltip, shortcut, tipOpen, className, ...rest
}: RadioProps) {
  const group = useContext(Group)
  const hintId = useStableId('ds-hint')
  const grouped = group
    ? { name: group.name, checked: group.value === value, onChange: (event: ChangeEvent<HTMLInputElement>) => { rest.onChange?.(event); group.onChange?.(value) } }
    : {}
  const av = useControlAvailability(
    { availability, busy: isBusy(busy), reason: reasonPlace, onNext, tip: tipOf(tooltip, shortcut), tipOpen },
    { ...rest, ...grouped, value, type: 'radio' as const, 'data-ds-radio': '', 'aria-describedby': mergeIds(rest['aria-describedby'], hint ? hintId : undefined) },
  )
  return (
    <div className="ds-choice ds-choice--radio">
      <label className={cx('ds-radio', av.greyed && 'is-greyed', busy === true && 'is-busy', className)}>
        <input {...av.props} className="ds-choice__input ds-focusable ds-greyable" />
        <span className="ds-radio__dot" aria-hidden="true">{busy === true && <Spinner size="sm" />}</span>
        {label !== undefined && label !== null && <span className="ds-choice__text">{label}</span>}
      </label>
      {hint ? <span id={hintId} className="ds-choice__hint">{hint}</span> : null}
      {av.reason}
      {av.tooltip}
    </div>
  )
}

/** `data-cut-*` hooks: an object type that allows them (JSX allows them on elements, a plain object type does not). */
export type DataAttributes = { [name: `data-${string}`]: string | number | boolean | undefined }

export interface RadioOptionSpec {
  value: string
  label: ReactNode
  hint?: ReactNode
  availability?: ControlAnswer
  tooltip?: string
  /** `data-cut-*` hooks and other native attributes of this option's input. */
  props?: Omit<RadioProps, 'value' | 'label' | 'hint' | 'availability' | 'tooltip' | 'ref'> & DataAttributes
}

export interface RadioGroupProps extends Omit<HTMLAttributes<HTMLDivElement>, 'onChange' | 'role' | 'children'> {
  ref?: Ref<HTMLDivElement>
  /** The group's accessible name ("Mode"). Or aria-labelledby. */
  label?: string
  value?: string | null
  onChange?: (value: string) => void
  name?: string
  orientation?: 'vertical' | 'horizontal'
  /** The options as data, or children (<Radio> elements). */
  options?: readonly RadioOptionSpec[]
  children?: ReactNode
}

export function RadioGroup({ label, value, onChange, name, orientation = 'vertical', options, children, className, onKeyDown, ...rest }: RadioGroupProps) {
  const ownName = useStableId('ds-radios')
  const context: GroupContext = { name: name ?? ownName, value, onChange }
  const keys = (event: KeyboardEvent<HTMLDivElement>) => {
    onKeyDown?.(event)
    if (event.defaultPrevented || isTypingTarget(event.target)) return
    const step = radioStep(event.key)
    if (step === 0) return
    const radios = [...event.currentTarget.querySelectorAll<HTMLInputElement>('input[data-ds-radio]')].filter((input) => input.getClientRects().length > 0)
    const here = radios.indexOf(event.target as HTMLInputElement)
    if (here < 0 || radios.length < 2) return
    event.preventDefault()
    const target = radios[(here + step + radios.length) % radios.length]
    target.focus()
    // A greyed option is reachable (its reason shows on focus) but never chosen by the arrow.
    if (target.getAttribute('aria-disabled') !== 'true' && target.getAttribute('aria-busy') !== 'true') onChange?.(target.value)
  }
  return (
    <Group value={context}>
      <div {...rest} role="radiogroup" aria-label={label} data-ds-orientation={orientation} className={cx('ds-radiogroup', `ds-radiogroup--${orientation}`, className)} onKeyDown={keys}>
        {options?.map((option) => (
          <Radio key={option.value} data-cut-part="option" data-cut-part-key={option.value} value={option.value} label={option.label} hint={option.hint} availability={option.availability} tooltip={option.tooltip} {...option.props} />
        ))}
        {children}
      </div>
    </Group>
  )
}
