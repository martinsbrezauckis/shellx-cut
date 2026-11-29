// Loading and skeleton (design contract "Loading and skeleton", 8.5): a placeholder
// while a surface or a list loads.
//
//   <Loading label="Opening the project" slowLabel="Still opening the project" />
//   <SkeletonRows count={6} size="md" />          list rows keep their FINAL height
//   <Skeleton width="60%" />                      one block
//
// Loading is the spinner with words for a whole surface. A load that takes longer
// than `slowAfterMs` (5 s, the contract) says `slowLabel` instead: the person is told
// it is still going on. The container is aria-busy and the words are a polite
// status. Skeleton blocks are decorative (aria-hidden) and static under reduced
// motion; a list of them carries the busy state, so nothing is announced twice.

import { useEffect, useState, type CSSProperties, type HTMLAttributes, type Ref } from 'react'
import { cx, Spinner } from '../base'

export const LOADING_SLOW_MS = 5_000

export interface LoadingProps extends Omit<HTMLAttributes<HTMLDivElement>, 'children'> {
  ref?: Ref<HTMLDivElement>
  /** What is loading ("Opening the project"). Required: a spinner alone says nothing. */
  label: string
  /** Said instead of `label` once the load has taken `slowAfterMs`. */
  slowLabel?: string
  slowAfterMs?: number
  /** Controlled: forces the slow words (the sheet and the tests). */
  slow?: boolean
  size?: 'sm' | 'md' | 'lg'
}

export function Loading({ label, slowLabel, slowAfterMs = LOADING_SLOW_MS, slow, size = 'md', className, ...rest }: LoadingProps) {
  const [waited, setWaited] = useState(false)
  useEffect(() => {
    if (!slowLabel || slow !== undefined) return undefined
    const timer = setTimeout(() => setWaited(true), slowAfterMs)
    return () => clearTimeout(timer)
  }, [slowLabel, slowAfterMs, slow])
  const isSlow = slow ?? waited
  return (
    <div role="status" aria-busy="true" {...rest} className={cx('ds-loading', `ds-loading--${size}`, className)} data-ds-loading={isSlow ? 'slow' : ''}>
      <Spinner size={size === 'lg' ? 'lg' : size === 'sm' ? 'sm' : 'md'} />
      <span className="ds-loading__text">{isSlow && slowLabel ? slowLabel : label}</span>
    </div>
  )
}

export type SkeletonShape = 'line' | 'block' | 'circle'

export interface SkeletonProps extends HTMLAttributes<HTMLSpanElement> {
  ref?: Ref<HTMLSpanElement>
  shape?: SkeletonShape
  /** A CSS length or percentage; default: the parent's width. */
  width?: string | number
  /** A CSS length; default from the shape. */
  height?: string | number
}

/** One placeholder block (decorative). */
export function Skeleton({ shape = 'line', width, height, className, style, ...rest }: SkeletonProps) {
  const size: CSSProperties = { ...(width !== undefined ? { width } : null), ...(height !== undefined ? { height } : null) }
  return <span aria-hidden="true" {...rest} className={cx('ds-skeleton', `ds-skeleton--${shape}`, className)} style={{ ...size, ...style }} data-ds-skeleton="" />
}

export interface SkeletonRowsProps extends Omit<HTMLAttributes<HTMLDivElement>, 'children'> {
  ref?: Ref<HTMLDivElement>
  count?: number
  /** The final row height: xs 24, sm 28, md 32, lg 40 px (the control heights). */
  size?: 'xs' | 'sm' | 'md' | 'lg'
}

/** The rows of a list that is loading, at their final height, so nothing jumps when the real rows arrive. Carries aria-busy; the words come from a Loading beside it. */
export function SkeletonRows({ count = 4, size = 'md', className, ...rest }: SkeletonRowsProps) {
  return (
    <div aria-busy="true" {...rest} className={cx('ds-skeleton-rows', `ds-skeleton-rows--${size}`, className)}>
      {Array.from({ length: count }, (_, index) => <Skeleton key={index} shape="block" className="ds-skeleton-rows__row" />)}
    </div>
  )
}
