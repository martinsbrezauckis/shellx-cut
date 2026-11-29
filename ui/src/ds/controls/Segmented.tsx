// Segmented control (design 8.2 Segmented control): choose ONE of 2 to 5 SHORT options that change a
// value or the view of the same content. A segment is a VALUE, a tab is a PLACE (use Tabs to move
// between panels).
//
//   <Segmented label="Export format" value={format} onChange={setFormat} size="sm" options={[
//     { value: 'mp4', label: 'MP4', props: { 'data-cut-rec-export-fmt': 'mp4' } },
//     { value: 'gif', label: 'GIF', availability: gifAnswer } ]} />
//
// `mode="choice"` (default): role="radiogroup", options are role="radio" aria-checked; ONE tab stop
// (the chosen option), the arrow keys move and choose, wrapping. `mode="toggle"`: a view toggle,
// role="group" with aria-pressed buttons, every option a tab stop, no arrow keys. `variant="icons"`:
// options draw only their icon and use `label` as the name and the tooltip; `variant="wrap"` lets a
// narrow drawer wrap the options onto a second row. A greyed option can be focused (its reason shows)
// but the arrows never choose it. A label that does not fit is cut with an ellipsis; its full text is
// the tooltip. `className` goes on the group; per option the native attributes and `data-cut-*`
// hooks go in `props`.

import type { ButtonHTMLAttributes, HTMLAttributes, KeyboardEvent, MouseEvent, ReactNode, Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, useControlAvailability } from '../base'
import { IconSlot, isBusy, tipOf, useCutOffText, type BusyProp } from './parts'
import type { DataAttributes } from './Radio'
import { isTypingTarget, radioStep } from './roving'

export interface SegmentedOptionSpec {
  value: string
  /** The words of the option. With `variant="icons"` it is the accessible name and the tooltip. */
  label: string
  icon?: ReactNode
  availability?: ControlAnswer
  busy?: BusyProp
  /** Tooltip text when it says more than the label. */
  tooltip?: string
  shortcut?: string
  /** Native attributes and `data-cut-*` hooks of this option's button. */
  props?: Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'title' | 'disabled' | 'role' | 'children' | 'type'> & DataAttributes
}

export interface SegmentedProps extends Omit<HTMLAttributes<HTMLDivElement>, 'onChange' | 'role' | 'children'> {
  ref?: Ref<HTMLDivElement>
  /** The group's accessible name ("Export format"). Or aria-labelledby. */
  label?: string
  value: string | null
  onChange: (value: string) => void
  options: readonly SegmentedOptionSpec[]
  variant?: 'text' | 'icons' | 'wrap'
  /** Default `md` (32); `sm` is 28. */
  size?: 'sm' | 'md'
  mode?: 'choice' | 'toggle'
  /** Options share the width of the parent equally. */
  block?: boolean
}

export function Segmented({ label, value, onChange, options, variant = 'text', size = 'md', mode = 'choice', block, className, onKeyDown, ...rest }: SegmentedProps) {
  const selected = options.findIndex((option) => option.value === value)
  const stop = selected >= 0 ? selected : 0
  const keys = (event: KeyboardEvent<HTMLDivElement>) => {
    onKeyDown?.(event)
    if (mode !== 'choice' || event.defaultPrevented || isTypingTarget(event.target)) return
    const step = radioStep(event.key)
    if (step === 0) return
    const items = [...event.currentTarget.querySelectorAll<HTMLElement>('[data-ds-seg-option]')].filter((item) => item.getClientRects().length > 0)
    const here = items.indexOf(event.target as HTMLElement)
    if (here < 0 || items.length < 2) return
    event.preventDefault()
    const target = items[(here + step + items.length) % items.length]
    target.focus()
    if (target.getAttribute('aria-disabled') !== 'true' && target.getAttribute('aria-busy') !== 'true') onChange(target.dataset.dsValue ?? '')
  }
  return (
    <div
      {...rest}
      role={mode === 'choice' ? 'radiogroup' : 'group'}
      aria-label={label}
      className={cx('ds-seg', size === 'sm' && 'ds-seg--sm', variant === 'icons' && 'ds-seg--icons', variant === 'wrap' && 'ds-seg--wrap', block && 'ds-seg--block', className)}
      onKeyDown={keys}
    >
      {options.map((option, index) => (
        <SegmentedItem key={option.value} option={option} mode={mode} chosen={index === selected} tabStop={index === stop} iconsOnly={variant === 'icons'} onChoose={onChange} />
      ))}
    </div>
  )
}

function SegmentedItem({ option, mode, chosen, tabStop, iconsOnly, onChoose }: {
  option: SegmentedOptionSpec
  mode: 'choice' | 'toggle'
  chosen: boolean
  tabStop: boolean
  iconsOnly: boolean
  onChoose: (value: string) => void
}) {
  const { props, label, icon, availability, busy, tooltip, shortcut, value } = option
  const [labelRef, cutOff] = useCutOffText<HTMLSpanElement>(!iconsOnly)
  const av = useControlAvailability(
    { availability, busy: isBusy(busy), tip: tipOf(tooltip ?? (iconsOnly ? label : cutOff ?? undefined), shortcut, tooltip === undefined) },
    {
      type: 'button' as const,
      ...props,
      ...(mode === 'choice' ? { role: 'radio' as const, 'aria-checked': chosen, tabIndex: tabStop ? 0 : -1 } : { 'aria-pressed': chosen }),
      ...(iconsOnly ? { 'aria-label': label } : {}),
      'data-ds-seg-option': '',
      'data-cut-part': 'option',
      'data-cut-part-key': value,
      'data-ds-value': value,
      onClick: (event: MouseEvent<HTMLButtonElement>) => {
        props?.onClick?.(event)
        if (!event.defaultPrevented) onChoose(value)
      },
    },
  )
  return (
    <>
      <button {...av.props} className={cx('ds-seg__opt', 'ds-focusable', 'ds-focusable--inset', 'ds-greyable', props?.className)}>
        {(icon || busy === true) && <IconSlot box="md" busy={busy}>{icon}</IconSlot>}
        {!iconsOnly && <span className="ds-seg__label" ref={labelRef}>{label}</span>}
      </button>
      {av.reason}
      {av.tooltip}
    </>
  )
}
