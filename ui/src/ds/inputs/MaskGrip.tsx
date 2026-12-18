// Editors resize a mask or reshape a polygon on the preview itself. PositionPad
// owns a separate well with one dot, and Resizer moves a divider along one axis.
// The inputs family therefore owns a free-standing, two-axis grip. Preview keeps
// the stage, shape, pointer math and commits. The grip shares PositionPad's keys.
import { useState, type KeyboardEvent, type PointerEvent } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, useControlAvailability } from '../base'
import { positionAfterKey } from './padModel'

type GripProps = {
  label: string
  x: number
  y: number
  cursor?: 'nwse-resize' | 'nesw-resize'
  availability?: ControlAnswer
  dragging?: boolean
  onStart: (event: PointerEvent) => void
  onNudge: (dx: number, dy: number) => void
  selected?: boolean
  'data-cut-mask-handle': string
}

export function MaskGrip({ label, x, y, cursor, availability, dragging, onStart, onNudge, selected, ...rest }: GripProps) {
  const [current, setCurrent] = useState(false)
  const av = useControlAvailability({ availability, kind: 'value' }, {
    onFocus: () => setCurrent(true),
    onBlur: () => setCurrent(false),
    onKeyDown(event: KeyboardEvent) {
      // Take the delta around center to keep the original subpixel precision.
      const next = positionAfterKey(event.key, 0.5, 0.5, event.shiftKey)
      if (!next) return
      event.preventDefault()
      event.stopPropagation()
      if (!dragging) onNudge(next.x - 0.5, next.y - 0.5)
    },
  })
  const start = av.guard(onStart)
  const pct = (n: number) => +(100 * n).toFixed(2)
  return <>
    <span {...rest} {...av.props} role="slider" tabIndex={0} aria-label={label}
      aria-valuemin={0} aria-valuemax={100} aria-valuenow={pct(x)} aria-valuetext={`x ${pct(x)} %, y ${pct(y)} %`}
      aria-current={(!av.blocked && (current || selected)) || undefined} data-ds-editable="" data-ds-dragging={dragging || undefined}
      className={cx('ds-mask-grip', !cursor && 'ds-mask-grip--vertex', 'ds-focusable', 'ds-greyable')}
      style={{ left: `${100 * x}%`, top: `${100 * y}%`, cursor: av.blocked ? undefined : cursor }}
      onPointerDown={event => {
        if (event.button !== 0) return
        event.preventDefault()
        event.stopPropagation()
        event.currentTarget.focus({ preventScroll: true })
        start(event)
      }} />
    {av.tooltip}
  </>
}
