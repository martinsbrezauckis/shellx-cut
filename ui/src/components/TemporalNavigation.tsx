import type { MouseEventHandler, ReactNode } from 'react'
import type { ControlAnswer } from '../lib/availability/types'
import { formatTemporalTime } from '../lib/formatTemporalTime'
import { cx } from '../ds/base'
import { Button } from '../ds/controls'
import { Hint } from './Hint'

export { formatTemporalTime }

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

function pointValue(atMs: number): string {
  return String(Math.round(atMs))
}

function seekButtonProps({
  atMs, onActivate, onClick, availability, tooltip, className, role, data,
}: Omit<TemporalPointProps, 'format' | 'ariaLabel' | 'children'>) {
  const activate: MouseEventHandler<HTMLButtonElement> = (event) => {
    onClick?.(event)
    if (!event.defaultPrevented) onActivate(atMs)
  }
  return {
    ...data, role, tooltip, availability, onClick: activate,
    className: cx('ds-time', 'ds-time--seek', className),
    variant: 'quiet' as const, size: 'sm' as const,
  }
}

/** A point seek whose caller retains the authoritative time/occurrence route. */
export function TemporalPoint({ atMs, format = formatTemporalTime, ariaLabel, children, ...props }: TemporalPointProps) {
  return (
    <Button
      {...seekButtonProps({ ...props, atMs })} data-cut-temporal-point={pointValue(atMs)}
      aria-label={ariaLabel ?? `Seek ${format(atMs)}`}
    >
      {children ?? format(atMs)}
    </Button>
  )
}

/** An exact range display that becomes a seek control only when the owning
 * consumer supplies a navigation callback. */
export function TemporalRange({
  rangeMs, format = formatTemporalTime, ariaLabel, children, onActivate, separator = ' → ', ...props
}: TemporalRangeProps) {
  const [startMs, endMs] = rangeMs
  const text = children ?? `${format(startMs)}${startMs === endMs ? '' : `${separator}${format(endMs)}`}`
  const rangeValue = `${pointValue(startMs)}-${pointValue(endMs)}`
  if (!onActivate) {
    return (
      <Hint tip={props.tooltip} className={cx('ds-time', props.className)} aria-label={ariaLabel}
        role={props.role} {...props.data} data-cut-temporal-range={rangeValue}>
        {text}
      </Hint>
    )
  }
  return (
    <Button
      {...seekButtonProps({ ...props, atMs: startMs, onActivate })} data-cut-temporal-range={rangeValue}
      aria-label={ariaLabel ?? `Seek ${format(startMs)}${startMs === endMs ? '' : ` to ${format(endMs)}`}`}
    >
      {text}
    </Button>
  )
}
