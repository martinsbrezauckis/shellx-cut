// Chip (design 8.2 Chip): a small interactive FILTER or toggle tag (Assets filters, scope
// kinds, suggestions, tags). A read-only tag is the `info` variant (a plain <span>, not
// focusable) or a Badge.
//
//   <Chip pressed={onlyUnused} onClick={toggle} count={12}>unused</Chip>      filter (toggle)
//   <Chip onClick={insert}>Add a title</Chip>                                  a plain action chip
//   <Chip variant="removable" pressed onClick={toggle} onRemove={drop}>drone</Chip>
//   <Chip variant="info" icon={<Icon name="clock" />}>00:12</Chip>
//
// A filter chip is a <button> with aria-pressed (the old colour-only "on" is now exposed to
// assistive technology). A removable chip holds the toggle button and a small remove button
// (not a tab stop: Backspace or Delete on the chip removes it, and the remove button has its
// own name `removeLabel` + the chip's text). Greyed: the whole chip, remove button included.
// A label that does not fit is cut with an ellipsis and the full text is its tooltip.

import type { ButtonHTMLAttributes, HTMLAttributes, KeyboardEvent, ReactNode, Ref } from 'react'
import { X } from 'lucide-react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, useControlAvailability, type ControlAvailabilityOptions, type ReasonPlace } from '../base'
import { IconSlot, isBusy, plainText, tipOf, useCutOffText, type BusyProp } from './parts'

export type ChipVariant = 'filter' | 'info' | 'removable'

export interface ChipProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'title' | 'disabled'> {
  ref?: Ref<HTMLButtonElement>
  /** Default `filter`. `info` draws a <span>: only className, data-*, aria-* and children apply. */
  variant?: ChipVariant
  /** Default `xs` (24); `sm` (28) for standalone filter rows. */
  size?: 'xs' | 'sm'
  /** Toggle state (aria-pressed). Leave it out for a chip that is a plain action. */
  pressed?: boolean
  /** A count after the label (mono). */
  count?: ReactNode
  icon?: ReactNode
  /** removable: called by the remove button and by Backspace / Delete on the chip. */
  onRemove?: () => void
  /** The accessible name of the remove button is "<removeLabel> <chip text>". Default "Remove". */
  removeLabel?: string
  /** Native attributes and `data-cut-*` hooks of the remove button (part "remove"). */
  removeProps?: Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'title' | 'disabled' | 'children' | 'type'> & { [name: `data-${string}`]: string | number | boolean | undefined }
  busy?: BusyProp
  availability?: ControlAnswer
  reasonPlace?: Exclude<ReasonPlace, 'group'>
  onNext?: ControlAvailabilityOptions['onNext']
  tooltip?: string
  shortcut?: string
  tipOpen?: boolean
}

export const DEFAULT_REMOVE_LABEL = 'Remove'

export function Chip(props: ChipProps) {
  if (props.variant === 'info') return <InfoChip {...props} />
  return <ActionChip {...props} />
}

function InfoChip({ size = 'xs', count, icon, className, children, variant: _variant, ...rest }: ChipProps) {
  // Only the attributes a plain span can use are passed on (a read-only tag has no handlers).
  const attributes: HTMLAttributes<HTMLSpanElement> = {}
  for (const [name, value] of Object.entries(rest)) {
    if (name.startsWith('data-') || name.startsWith('aria-') || name === 'id' || name === 'role' || name === 'style') (attributes as Record<string, unknown>)[name] = value
  }
  return (
    <span {...attributes} className={cx('ds-chip', 'ds-chip--info', size === 'sm' && 'ds-chip--sm', className)}>
      {icon ? <IconSlot box="sm">{icon}</IconSlot> : null}
      <span className="ds-chip__label">{children}</span>
      {count !== undefined && count !== null && <span className="ds-chip__count">{count}</span>}
    </span>
  )
}

function ActionChip({
  variant = 'filter', size = 'xs', pressed, count, icon, onRemove, removeLabel = DEFAULT_REMOVE_LABEL, removeProps, busy, availability, reasonPlace, onNext,
  tooltip, shortcut, tipOpen, className, children, onKeyDown, ...rest
}: ChipProps) {
  const removable = variant === 'removable'
  const [labelRef, cutOff] = useCutOffText<HTMLSpanElement>()
  const tipLabel = tooltip ?? cutOff ?? undefined
  const av = useControlAvailability(
    { availability, busy: isBusy(busy), reason: reasonPlace, onNext, tip: tipOf(tipLabel, shortcut, tooltip === undefined), tipOpen },
    {
      type: 'button' as const,
      ...rest,
      ...(pressed !== undefined ? { 'aria-pressed': pressed } : {}),
      onKeyDown: (event: KeyboardEvent<HTMLButtonElement>) => {
        onKeyDown?.(event)
        if (removable && onRemove && !event.defaultPrevented && (event.key === 'Backspace' || event.key === 'Delete')) {
          event.preventDefault()
          if (!av.blocked) onRemove()
          else av.explain()
        }
      },
    },
  )
  const text = plainText(children)
  const classes = cx(
    'ds-chip', size === 'sm' && 'ds-chip--sm', removable && 'ds-chip--removable', removable && pressed && 'is-pressed',
    removable && av.greyed && 'is-greyed', !removable && 'ds-focusable', !removable && 'ds-greyable', className,
  )
  const body = (
    <>
      {icon ? <IconSlot box="sm" busy={busy}>{icon}</IconSlot> : busy === true ? <IconSlot box="sm" busy={busy} /> : null}
      <span className="ds-chip__label" ref={labelRef}>{children}</span>
      {count !== undefined && count !== null && <span className="ds-chip__count">{count}</span>}
    </>
  )
  if (!removable) {
    return (
      <>
        <button {...av.props} className={classes}>{body}</button>
        {av.reason}{av.tooltip}
      </>
    )
  }
  return (
    <>
      <span className={classes}>
        <button {...av.props} className="ds-chip__main ds-focusable ds-focusable--inset">{body}</button>
        <button
          type="button"
          {...removeProps}
          data-cut-part="remove"
          tabIndex={-1}
          className="ds-chip__x ds-focusable ds-focusable--inset"
          aria-label={text ? `${removeLabel} ${text}` : removeLabel}
          aria-disabled={av.greyed ? true : undefined}
          aria-describedby={av.greyed ? av.reasonId : undefined}
          onClick={(event) => { removeProps?.onClick?.(event); event.stopPropagation(); av.guard(() => onRemove?.())() }}
        >
          <X className="ds-icon ds-icon--sm" aria-hidden="true" focusable="false" />
        </button>
      </span>
      {av.reason}{av.tooltip}
    </>
  )
}
