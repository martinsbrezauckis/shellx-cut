// Card (design "Card"): a bounded unit of related content with a header (title and badge), a body and footer
// actions. Outcome first; technical detail collapsed.
//
//   standard     a container. Not interactive itself; its own controls are inside.
//   status       standard with a 3 px stripe at the start in a status colour (`status`) AND the word (`statusLabel`):
//                the colour is never the only signal.
//   technical    standard whose `details` sit under a "Details" disclosure (paths, ids, command lines).
//   selectable   the whole card is ONE button with aria-pressed (a choice among cards: a template, an option).
//   action       the whole card is ONE button that does something (a card that opens a thing).
// A button card holds text and icons only (HTML does not allow a control inside a button): for a card with its own
// buttons use `standard` and put a title button in the header. The button card is one tab stop; Enter and Space act
// (a native button). `selected` paints a standard card as chosen (colour AND a thicker line) without a role: say it to
// assistive technology where it is a real choice (aria-current on the container, or use `selectable`).
//
// Every unknown prop goes on the root element (the button for action and selectable), so today's `data-cut-*`
// hooks, `title` and handlers keep working; `className` is appended. A button card takes `availability` / `busy`
// through the base layer like every control (greyed = aria-disabled, the press explains); a container card may be
// painted greyed by `availability` too and then has nothing to refuse (its own controls carry their own answers).
//
// Default text: `detailsLabel` ("Details").

import type { ButtonHTMLAttributes, HTMLAttributes, ReactNode, Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability'
import { cx, Spinner, useControlAvailability, type ReasonPlace } from '../base'
import { shieldChildControls } from './childControl'
import { Disclosure } from './Disclosure'

export type CardVariant = 'standard' | 'status' | 'technical' | 'selectable' | 'action'
export type CardStatus = 'ok' | 'running' | 'review' | 'error'

export interface CardProps extends Omit<HTMLAttributes<HTMLElement>, 'title' | 'onToggle'> {
  ref?: Ref<HTMLElement>
  variant?: CardVariant
  status?: CardStatus
  /** The word for the status stripe, read by assistive technology and drawn small in the header. */
  statusLabel?: string
  title?: ReactNode
  badge?: ReactNode
  /** The header's right side (buttons: only for a container card). */
  actions?: ReactNode
  footer?: ReactNode
  /** technical: what goes under the Details disclosure. */
  details?: ReactNode
  detailsLabel?: string
  selected?: boolean
  /** The press of an `action` or `selectable` card. */
  onPress?: (event: React.MouseEvent<HTMLButtonElement>) => void
  availability?: ControlAnswer
  busy?: boolean
  reasonPlace?: Exclude<ReasonPlace, 'group'>
  tooltip?: string
  shortcut?: string
  as?: 'div' | 'article' | 'li'
  children?: ReactNode
}

type PartsProps = Pick<CardProps, 'title' | 'badge' | 'actions' | 'statusLabel' | 'status' | 'children' | 'footer' | 'details' | 'detailsLabel' | 'busy'>

/** A button card holds phrasing content only (spans); a container card may hold blocks (divs). */
function Parts({ as: Wrap, title, badge, actions, statusLabel, status, children, footer, details, detailsLabel, busy }: PartsProps & { as: 'span' | 'div' }) {
  const hasHead = Boolean(title || badge || actions || statusLabel)
  return (
    <>
      {hasHead && (
        <Wrap className="ds-card__head">
          {busy ? <Spinner size="sm" /> : null}
          <span className="ds-card__title">{title}</span>
          {statusLabel ? <span className="ds-card__status" data-ds-card-status={status}>{statusLabel}</span> : null}
          {badge ? <span className="ds-card__badge">{badge}</span> : null}
          {actions ? <span className="ds-card__actions">{actions}</span> : null}
        </Wrap>
      )}
      {children ? <Wrap className="ds-card__body">{children}</Wrap> : null}
      {details ? <Disclosure variant="details" title={detailsLabel ?? 'Details'} containerProps={{ className: 'ds-card__details' }}>{details}</Disclosure> : null}
      {footer ? <Wrap className="ds-card__foot">{footer}</Wrap> : null}
    </>
  )
}

/** What a Card puts on its element (see useRow in List.tsx for why this is a hook of its own). */
export function useCard(props: Pick<CardProps, 'variant' | 'selected' | 'onPress' | 'availability' | 'busy' | 'reasonPlace' | 'tooltip' | 'shortcut' | 'ref'> & Record<string, unknown>) {
  const { variant = 'standard', selected, onPress, availability, busy, reasonPlace, tooltip, shortcut, ref, ...rest } = props
  const isButton = variant === 'action' || variant === 'selectable'
  const callerProps = isButton
    ? { type: 'button' as const, ref, ...rest, onClick: onPress, ...(variant === 'selectable' ? { 'aria-pressed': Boolean(selected) } : {}) }
    : { ref, ...rest }
  const av = useControlAvailability(
    { availability, busy: isButton ? busy : false, reason: reasonPlace, tip: tooltip || shortcut ? { label: tooltip, shortcut } : null },
    callerProps as Record<string, unknown> & { ref?: Ref<HTMLElement> },
  )
  // A container holds its own controls: their clicks and keys are theirs, not the card's.
  const elementProps = isButton ? av.props : shieldChildControls(av.props, callerProps)
  return { isButton, av, elementProps }
}

export function Card({
  variant = 'standard', status, statusLabel, title, badge, actions, footer, details, detailsLabel, selected, onPress, availability, busy, reasonPlace,
  tooltip, shortcut, as: Tag = 'div', className, children, ref, ...rest
}: CardProps) {
  const { isButton, av, elementProps } = useCard({ variant, selected, onPress, availability, busy, reasonPlace, tooltip, shortcut, ref, ...rest })
  const classes = cx(
    'ds-card', `ds-card--${variant}`, status && 'ds-card--status', status && `ds-card--${status}`, selected && 'ds-card--selected',
    isButton && 'ds-focusable', 'ds-greyable', 'ds-greyable--filled', className,
  )
  const parts: PartsProps = { title, badge, actions: isButton ? undefined : actions, statusLabel, status, footer, details: variant === 'technical' ? details : undefined, detailsLabel, busy: isButton ? busy : false }
  if (isButton) {
    return (
      <>
        <button {...(elementProps as ButtonHTMLAttributes<HTMLButtonElement>)} data-cut-part="card" className={classes}>
          <Parts as="span" {...parts}>{children}</Parts>
        </button>
        {av.reason}{av.tooltip}
      </>
    )
  }
  return (
    <>
      <Tag {...(elementProps as HTMLAttributes<HTMLElement>)} className={classes} data-ds-selected={selected ? '' : undefined}>
        <Parts as="div" {...parts}>{children}</Parts>
        {av.reason}
      </Tag>
      {av.tooltip}
    </>
  )
}
