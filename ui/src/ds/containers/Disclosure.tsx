// Disclosure (design "Disclosure"): a section that opens and closes. Two looks, one behaviour:
//   section   an Inspector section: header with a chevron, the title, a summary badge that stays visible when
//             the section is closed, header actions (a bypass switch, a reset) and the body
//   details   plain "Advanced" / "Technical details": the same, quieter
//
//   <Disclosure title="Transform" summary={<Badge>Applied</Badge>} actions={<>{bypass}{reset}</>} defaultOpen
//               data-cut-section-toggle="transform" containerProps={{ 'data-cut-section': 'transform' }}>...</Disclosure>
//
// The header is ONE button (aria-expanded, aria-controls) and it is a tab stop; the `actions` are SIBLINGS of that
// button, never inside it (a button holds no button), each its own tab stop. The body is a region named by the header.
// A closed body is not drawn (an Inspector with twenty sections must not mount twenty hidden bodies); `keepMounted`
// keeps it in the page, hidden, for a body whose content must not lose its state or that find-in-page should reach.
// Open state: `open` + `onOpenChange` (controlled) or `defaultOpen` (own state; default closed, as a native
// <details>). Every unknown prop goes on the header button (that is where `data-cut-section-toggle`, `title` hooks
// and event handlers of today's sites live); `containerProps` go on the section element (`data-cut-section`,
// `data-cut-section-collapsed`, which the caller can compute from `open`).
//
// The bypass SWITCH and RESET button of the design's `section` variant are not drawn here: they belong to the
// controls family (Switch, IconButton) and the caller puts them in `actions`. `bypassed` only paints the section
// as bypassed (header and body in the secondary ink, by colour, never by opacity: the text stays readable) and
// marks it data-ds-bypassed; the words "Bypassed" are the caller's `summary`.
//
// GREYING: the header takes `availability` through the base layer like every control (greyed = aria-disabled,
// focusable, the section does not toggle, the reason shows). A section the person simply closed is NOT unavailable.
// P5: `replacement` is drawn in the body instead of the children, at the height the children had (SwapBox), so
// a section that gives way to its sentence does not move its neighbours. A closed section shows no replacement.
// Imports: React, lucide-react and ds/base only.

import { ChevronRight } from 'lucide-react'
import { useState, type ButtonHTMLAttributes, type HTMLAttributes, type ReactNode, type Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability'
import { cx, mergeIds, Spinner, useControlAvailability, useStableId, type ReasonPlace } from '../base'
import { SwapBox } from './SwapBox'

export interface DisclosureProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'title' | 'children' | 'onToggle'> {
  ref?: Ref<HTMLButtonElement>
  title: ReactNode
  /** The title wraps (the header grows; the chevron, the summary and the actions stay on the first line) instead of ending in an ellipsis. */
  wrapTitle?: boolean
  variant?: 'section' | 'details'
  summary?: ReactNode
  summaryTone?: 'neutral' | 'active' | 'warning'
  open?: boolean
  defaultOpen?: boolean
  onOpenChange?: (open: boolean) => void
  bypassed?: boolean
  actions?: ReactNode
  keepMounted?: boolean
  replacement?: ReactNode
  availability?: ControlAnswer
  busy?: boolean
  reasonPlace?: Exclude<ReasonPlace, 'group'>
  /** The name shown in the tooltip (today's titleHint). */
  tooltip?: string
  containerProps?: HTMLAttributes<HTMLElement> & Record<`data-${string}`, string | number | boolean | undefined>
  bodyProps?: HTMLAttributes<HTMLDivElement> & Record<`data-${string}`, string | number | boolean | undefined>
  children?: ReactNode
}

/** The header button's props and the open state (see useRow in List.tsx for why this is a hook of its own). */
export function useDisclosure(props: Pick<DisclosureProps, 'open' | 'defaultOpen' | 'onOpenChange' | 'keepMounted' | 'availability' | 'busy' | 'reasonPlace' | 'tooltip' | 'onClick' | 'id' | 'summary'> & Record<string, unknown>) {
  const { open, defaultOpen = false, onOpenChange, keepMounted, availability, busy, reasonPlace, tooltip, onClick, id, summary, ...rest } = props
  const [own, setOwn] = useState(defaultOpen)
  const isOpen = open ?? own
  const headId = useStableId('ds-disclosure-head')
  const bodyId = useStableId('ds-disclosure-body')
  const hasSummary = summary !== undefined && summary !== null && summary !== false
  const toggle = () => {
    if (open === undefined) setOwn(!isOpen)
    onOpenChange?.(!isOpen)
  }
  const av = useControlAvailability(
    { availability, busy, reason: reasonPlace, tip: tooltip ? { label: tooltip } : null },
    {
      type: 'button' as const,
      ...rest,
      id: id ?? headId,
      'aria-expanded': isOpen,
      'aria-controls': isOpen || keepMounted ? bodyId : undefined,
      onClick: (event: Parameters<NonNullable<typeof onClick>>[0]) => { onClick?.(event); if (!event.defaultPrevented) toggle() },
    },
  )
  const headProps = { ...av.props, 'aria-describedby': mergeIds(av.props['aria-describedby'] as string | undefined, hasSummary ? `${headId}-summary` : undefined) }
  return { isOpen, headId: id ?? headId, summaryId: `${headId}-summary`, bodyId, hasSummary, av, headProps }
}

export function Disclosure({
  title, wrapTitle, variant = 'section', summary, summaryTone = 'neutral', open, defaultOpen = false, onOpenChange, bypassed, actions, keepMounted,
  replacement, availability, busy, reasonPlace, tooltip, containerProps, bodyProps, className, children, onClick, id, ...rest
}: DisclosureProps) {
  const d = useDisclosure({ open, defaultOpen, onOpenChange, keepMounted, availability, busy, reasonPlace, tooltip, onClick, id, summary, ...rest })
  const { isOpen, av } = d
  const { className: containerClass, ...containerRest } = containerProps ?? {}
  const { className: bodyClass, ...bodyRest } = bodyProps ?? {}
  const drawBody = isOpen || keepMounted
  return (
    <>
      <section
        {...containerRest}
        className={cx('ds-disclosure', `ds-disclosure--${variant}`, wrapTitle && 'ds-disclosure--wrap', isOpen && 'ds-disclosure--open', bypassed && 'ds-disclosure--bypassed', containerClass, className)}
        data-ds-open={isOpen ? 'true' : 'false'}
        data-ds-bypassed={bypassed ? 'true' : undefined}
      >
        <div className="ds-disclosure__bar">
          <button {...(d.headProps as ButtonHTMLAttributes<HTMLButtonElement>)} data-cut-part="header" className="ds-disclosure__head ds-focusable ds-focusable--inset ds-greyable">
            {busy ? <Spinner size="sm" /> : <ChevronRight className="ds-icon ds-icon--sm ds-disclosure__chev" aria-hidden="true" focusable="false" />}
            <span className="ds-disclosure__title">{title}</span>
            {d.hasSummary ? <span id={d.summaryId} className={cx('ds-disclosure__summary', `ds-disclosure__summary--${summaryTone}`)}>{summary}</span> : null}
          </button>
          {actions ? <span className="ds-disclosure__actions">{actions}</span> : null}
        </div>
        {av.reason}
        {drawBody ? (
          <SwapBox
            {...bodyRest}
            id={d.bodyId}
            className={cx('ds-disclosure__body', bodyClass)}
            role={variant === 'section' ? 'region' : 'group'}
            aria-labelledby={d.headId}
            hidden={!isOpen ? true : undefined}
            replacement={isOpen ? replacement : undefined}
          >
            {children}
          </SwapBox>
        ) : null}
      </section>
      {av.tooltip}
    </>
  )
}
