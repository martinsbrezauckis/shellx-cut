// Badge and status (design 8.2 Badge and status): a READ-ONLY label that states a status,
// a count or a kind. Never clickable (a clickable one is a Chip). The WORD is mandatory:
// a status never relies on colour, so `children` is the word and the dot or icon only
// supports it.
//
//   <Badge status="success">Ready</Badge>   <Badge status="count">12</Badge>
//   <Badge status="live"><span className="ds-badge__time">00:41</span> Recording</Badge>
//
// Statuses: neutral (default: a kind or a plain label), info, success, running, review, error,
// live (recording now: a NEUTRAL badge with the pulsing red dot, the word and the timer, never
// a red surface; owner decision 2026-11-26), paused (the dot as a ring), count (a number in a
// pill, mono). Sizes sm 20 (rows and cards) and md 24 (headers). `dot` shows or hides the 6 px
// status dot; `icon` replaces it. Live regions are the caller's choice (role="status" passes through).

import type { HTMLAttributes, ReactNode } from 'react'
import { cx } from '../base'
import { RecordDot } from './RecordDot'

export type BadgeStatus = 'neutral' | 'info' | 'success' | 'running' | 'review' | 'error' | 'live' | 'paused' | 'count'

export interface BadgeProps extends HTMLAttributes<HTMLSpanElement> {
  status?: BadgeStatus
  size?: 'sm' | 'md'
  /** The 6 px status dot. Default: shown for info, success, running, review and error. */
  dot?: boolean
  /** An icon before the word (replaces the dot). */
  icon?: ReactNode
}

const DOT_BY_DEFAULT: ReadonlySet<BadgeStatus> = new Set(['info', 'success', 'running', 'review', 'error'])

export function Badge({ status = 'neutral', size = 'sm', dot, icon, className, children, ...rest }: BadgeProps) {
  const mark = status === 'live' ? <RecordDot state="live" size="sm" />
    : status === 'paused' ? <RecordDot state="paused" size="sm" />
      : icon ? <span className="ds-badge__icon" aria-hidden="true">{icon}</span>
        : (dot ?? DOT_BY_DEFAULT.has(status)) ? <span className="ds-badge__dot" aria-hidden="true" /> : null
  return (
    <span {...rest} data-ds-badge={status} className={cx('ds-badge', `ds-badge--${status}`, size === 'md' && 'ds-badge--md', className)}>
      {mark}
      <span className="ds-badge__label">{children}</span>
    </span>
  )
}
