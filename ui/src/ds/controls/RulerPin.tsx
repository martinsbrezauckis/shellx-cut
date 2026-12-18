import type { ButtonHTMLAttributes, CSSProperties } from 'react'
import { cx, useControlAvailability, useTooltip } from '../base'

type PinProps = Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'title' | 'disabled'> & {
  'aria-label': string
  tooltip?: string
} & ({ kind: 'marker'; dragging?: boolean } | { kind: 'comment'; addressed?: boolean; stale?: boolean })

export function RulerPin({ tooltip, className, onKeyDown, ...pin }: PinProps) {
  const { kind, dragging, addressed, stale, ...props } = {
    dragging: false, addressed: false, stale: false, ...pin,
  }
  const av = useControlAvailability({ tip: { label: tooltip } }, {
    ...props,
    onKeyDown(event: React.KeyboardEvent<HTMLButtonElement>) {
      // Let the button activate without sending Space to the editor transport.
      if (event.key === ' ' || event.key === 'Enter') event.stopPropagation()
      onKeyDown?.(event)
    },
  })
  return <>
    <button {...av.props} type="button" data-cut-hint={tooltip}
      className={cx('ds-focusable', 'ds-ruler-pin', 'ds-ruler-pin--' + kind,
        dragging && 'ds-ruler-pin--dragging', addressed && 'ds-ruler-pin--addressed',
        stale && 'ds-ruler-pin--stale', className)} />
    {av.tooltip}
  </>
}

// Fixed annotations and the proposed drop time have no actions or tab stops.
type GuideProps = { style: CSSProperties } & ({ kind: 'beat' | 'capture'; tooltip: string } | { kind: 'ghost'; tooltip?: never })

export function RulerGuide({ kind, tooltip, ...props }: GuideProps) {
  const tip = useTooltip({ label: tooltip })
  const className = 'ds-ruler-pin ds-ruler-pin--' + kind
  if (kind === 'ghost') return <span {...props} className={className} aria-hidden="true" />
  return <>
    <span {...props} {...tip.anchorProps} className={className} role="img" aria-label={tooltip} data-cut-hint={tooltip}
      onMouseDown={event => event.stopPropagation()}
      onContextMenu={event => { event.preventDefault(); event.stopPropagation() }} />
    {tip.node}
  </>
}
