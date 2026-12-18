// The selected overlay's control surface. Its owner supplies the stage-relative
// box and maps pointer positions and key steps to the clip's transform.
import type { CSSProperties, KeyboardEvent, PointerEvent } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, useControlAvailability } from '../base'

const corners = { tl: 'top left', tr: 'top right', bl: 'bottom left', br: 'bottom right' }
export type TransformMode = 'move' | keyof typeof corners

interface Props {
  'data-cut-xform'?: boolean
  clipId: string
  className?: string
  style: CSSProperties
  transform: { x: number; y: number; scale: number }
  availability?: ControlAnswer
  dragging?: TransformMode
  onStart: (mode: TransformMode, event: PointerEvent) => void
  onStep: (mode: TransformMode, key: string, shift: boolean) => void
  onEndStep: () => void
  /** A ring on a single grip in the design sheet. */
  focusExample?: TransformMode
}

function Grip({ mode, transform, dragging, availability, onStart, onStep, onEndStep, focusExample }: Props & { mode: TransformMode }) {
  const move = mode === 'move'
  const percent = (n: number) => Math.round(n * 100)
  const av = useControlAvailability({ availability, kind: 'value' }, {
    onKeyDown(event: KeyboardEvent) {
      if (event.altKey || event.metaKey || event.ctrlKey || !event.key.startsWith('Arrow')) return
      event.preventDefault()
      event.stopPropagation()
      onStep(mode, event.key, event.shiftKey)
    },
    onKeyUp(event: KeyboardEvent) {
      if (event.key.startsWith('Arrow')) onEndStep()
    },
    onBlur: onEndStep,
    onPointerDown(event: PointerEvent) {
      if (event.button !== 0) return
      event.preventDefault()
      event.stopPropagation()
      if (av.blocked) av.explain()
      else onStart(mode, event)
    },
  })
  return <>
    <div {...av.props} role="slider" tabIndex={0} data-ds-editable=""
      aria-label={move ? 'Move overlay' : 'Resize overlay from ' + corners[mode]}
      aria-valuemin={move ? 0 : 5} aria-valuemax={100}
      aria-valuenow={percent(move ? transform.x : transform.scale)}
      aria-valuetext={move ? `x ${percent(transform.x)}%, y ${percent(transform.y)}%` : `${percent(transform.scale)}%`}
      data-cut-part={move ? 'move' : 'resize'} data-cut-xform-handle={move ? undefined : mode}
      data-ds-dragging={dragging === mode || undefined}
      className={cx('ds-focusable ds-greyable', move ? 'ds-transform__body ds-focusable--inset' : 'ds-transform__corner pv-xform-handle',
        focusExample === mode && 'ds-sheet-force-focus')} />
    {av.tooltip}
  </>
}

export function TransformGrips(props: Props) {
  return (
    <div role="group" aria-label="Selected overlay" className={cx('ds-transform ds-on-media', props.className)}
      data-cut-xform={props['data-cut-xform']} data-cut-xform-clip={props.clipId} style={props.style}>
      <Grip {...props} mode="move" />
      {(['tl', 'tr', 'bl', 'br'] as const).map(mode => <Grip key={mode} {...props} mode={mode} />)}
    </div>
  )
}
