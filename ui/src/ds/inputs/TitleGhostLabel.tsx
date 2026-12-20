import type { KeyboardEvent, PointerEvent, Ref } from 'react'
import { useControlAvailability } from '../base'
import { positionAfterKey, positionDeltaForKey } from './padModel'

/** Text over footage. Placement and keyboard steps match the PositionPad. */
export function TitleGhostLabel({ ref, text, align, background, x, y, fontSize, color, onDrag, onPosition, onNudge, ...rest }: {
  ref?: Ref<HTMLDivElement>
  text: string
  align: 'left' | 'center' | 'right'
  background: boolean
  x: number
  y: number
  fontSize: number
  color: string
  onDrag?: (event: PointerEvent<HTMLDivElement>) => void
  onPosition?: (position: { x: number; y: number }) => void
  onNudge?: (delta: { x: number; y: number }) => void
  'data-cut-title-ghost': string
}) {
  const av = useControlAvailability({ kind: 'value' }, {
    ref,
    onKeyDown(event: KeyboardEvent) {
      const delta = positionDeltaForKey(event.key, event.shiftKey)
      if (!delta) return
      event.preventDefault()
      event.stopPropagation()
      if (onNudge) onNudge(delta)
      else {
        const next = positionAfterKey(event.key, x, y, event.shiftKey)
        if (next) onPosition?.(next)
      }
    },
  })
  const pct = (n: number) => +(100 * n).toFixed(2)
  return <>
    <div {...rest} {...av.props} className="ds-title-ghost ds-focusable ds-greyable"
      data-align={align} data-background={background ? 'on' : 'off'} data-ds-editable=""
      role="slider" aria-label="Title placement" tabIndex={0}
      aria-valuemin={0} aria-valuemax={100} aria-valuenow={pct(x)} aria-valuetext={`x ${pct(x)} %, y ${pct(y)} %`}
      style={{ left: `${x * 100}%`, top: `${y * 100}%`, fontSize, color }}
      onPointerDown={(event) => {
        if (event.button !== 0 || av.blocked) return
        event.stopPropagation()
        event.currentTarget.focus({ preventScroll: true })
        event.currentTarget.setPointerCapture(event.pointerId)
        onDrag?.(event)
      }}
      onPointerMove={(event) => {
        if (!av.blocked && event.buttons === 1 && event.currentTarget.hasPointerCapture(event.pointerId)) onDrag?.(event)
      }}>
      {text}
    </div>
    {av.tooltip}
  </>
}
