import type { MouseEventHandler, ReactNode } from 'react'
import type { ControlAnswer } from '../lib/availability/types'
import { useControlAvailability } from '../ds/base'
import { Hint } from './Hint'

type TemporalFormat = (atMs: number) => string
type DataAttributes = Record<`data-${string}`, string | undefined>

interface TemporalPresentationProps {
  /** The supplied time is owned by the caller's authoritative occurrence. */
  atMs: number
  format?: TemporalFormat
  className?: string
  /** Extra words on hover and keyboard focus (the shared tooltip); the seek keeps its own name. */
  tooltip?: string
  ariaLabel?: string
  role?: string
  children?: ReactNode
  data?: DataAttributes
  /** The answer of useControl (or a group) for this control. A greyed seek stays in place,
   * focusable, and says why (the shared availability layer). There is no native `disabled`. */
  availability?: ControlAnswer
}

interface TemporalPointProps extends TemporalPresentationProps {
  onActivate: (atMs: number) => void
  onClick?: MouseEventHandler<HTMLButtonElement>
}

interface TemporalRangeProps extends Omit<TemporalPresentationProps, 'atMs'> {
  /** This range is displayed exactly as supplied; it is never normalized here. */
  rangeMs: readonly [number, number]
  onActivate?: (atMs: number) => void
  onClick?: MouseEventHandler<HTMLButtonElement>
  separator?: string
}

/** Compact exact time for temporal editor controls. It deliberately has no
 * knowledge of source/media/EDL ownership; consumers provide those values. */
export function formatTemporalTime(atMs: number): string {
  const total = Math.max(0, Math.round(atMs))
  const minutes = Math.floor(total / 60_000)
  const seconds = Math.floor((total % 60_000) / 1_000)
  const milliseconds = total % 1_000
  return `${minutes}:${String(seconds).padStart(2, '0')}.${String(milliseconds).padStart(3, '0')}`
}

function pointValue(atMs: number): string {
  return String(Math.round(atMs))
}

/** A point seek whose caller retains the authoritative time/occurrence route. */
export function TemporalPoint({
  atMs,
  format = formatTemporalTime,
  className,
  tooltip,
  ariaLabel,
  role,
  children,
  data,
  onActivate,
  onClick,
  availability,
}: TemporalPointProps) {
  const text = children ?? format(atMs)
  const av = useControlAvailability({ availability, tip: tooltip ? { label: tooltip } : null }, {
    type: 'button' as const,
    className,
    'aria-label': ariaLabel ?? `Seek ${format(atMs)}`,
    role,
    ...data,
    'data-cut-temporal-point': pointValue(atMs),
    onClick: (event: React.MouseEvent<HTMLButtonElement>) => {
      onClick?.(event)
      if (!event.defaultPrevented) onActivate(atMs)
    },
  })
  return (
    <>
      <button {...av.props} data-cut-temporal-point={pointValue(atMs)}>{text}</button>
      {av.reason}{av.tooltip}
    </>
  )
}

/** An exact range display that becomes a seek control only when the owning
 * consumer supplies a navigation callback. */
export function TemporalRange({
  rangeMs,
  format = formatTemporalTime,
  className,
  tooltip,
  ariaLabel,
  role,
  children,
  data,
  onActivate,
  onClick,
  separator = ' → ',
  availability,
}: TemporalRangeProps) {
  const [startMs, endMs] = rangeMs
  const text = children ?? `${format(startMs)}${startMs === endMs ? '' : `${separator}${format(endMs)}`}`
  const rangeValue = `${pointValue(startMs)}-${pointValue(endMs)}`
  const av = useControlAvailability({ availability, tip: tooltip ? { label: tooltip } : null }, {
    type: 'button' as const,
    className,
    'aria-label': ariaLabel ?? `Seek ${format(startMs)}${startMs === endMs ? '' : ` to ${format(endMs)}`}`,
    role,
    ...data,
    'data-cut-temporal-range': rangeValue,
    onClick: (event: React.MouseEvent<HTMLButtonElement>) => {
      onClick?.(event)
      if (!event.defaultPrevented) onActivate?.(startMs)
    },
  })
  if (!onActivate) {
    return (
      <Hint tip={tooltip} className={className} aria-label={ariaLabel} role={role} {...data} data-cut-temporal-range={rangeValue}>
        {text}
      </Hint>
    )
  }
  return (
    <>
      <button {...av.props} data-cut-temporal-range={rangeValue}>{text}</button>
      {av.reason}{av.tooltip}
    </>
  )
}
