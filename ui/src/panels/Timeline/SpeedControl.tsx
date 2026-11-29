import { useRef, useState } from 'react'
import { Icon } from '../../icons'
import { Button } from '../../ds/controls'
import { NumberField } from '../../ds/inputs'
import { Popover } from '../../ds/overlays'
import type { ControlAnswer } from '../../lib/availability'
import { SPEED_FACTOR_MAX, SPEED_FACTOR_MIN, SPEED_FACTOR_STEP, speedFactorReason } from './speedFactor'

interface SpeedControlProps {
  /** The answer of the toolbar's `timeline-speed` control: greyed when nothing is selected or a speed ramp is set. */
  availability: ControlAnswer
  /** The stable id, written where the answer is computed (TimelineToolbar) and kept on the button here. */
  'data-cut-action'?: 'timeline-speed'
  current: number | undefined
  expectedClipIds: readonly string[]
  onSet: (factor: number, expectedClipIds?: readonly string[]) => void
}

export const SPEED_PRESETS = [0.5, 1, 2] as const

/** The custom factor field (popover and More menu share it): a number outside the engine's window is
 * refused by the field itself, with the sentence under it. Enter applies. */
export function SpeedCustomField({ current, onSet, availability }: { current: number | undefined; onSet: (factor: number) => void; availability?: ControlAnswer }) {
  const [rangeError, setRangeError] = useState<string | null>(null)
  return (
    <NumberField
      size="sm"
      label="Custom speed"
      data-cut-speed-input=""
      value={null}
      placeholder={current === undefined ? '—' : `${current}×`}
      min={SPEED_FACTOR_MIN} max={SPEED_FACTOR_MAX} step={SPEED_FACTOR_STEP}
      outOfRange="reject"
      stepper
      invalid={rangeError !== null}
      errorText={rangeError ?? undefined}
      help="Custom factor 0.25–4 (Enter to apply)"
      availability={availability}
      onDraftChange={() => setRangeError(null)}
      onReject={(value) => setRangeError(speedFactorReason(value))}
      onCommit={onSet}
    />
  )
}

/** Toolbar speed control (edit.speed): ONE button that shows the speed of the selected
 * media clip(s) and opens a small popover with the presets and a custom factor. 1x clears
 * the retime. The ids of the three presets and of the field are unchanged; they live in
 * the popover. */
export default function SpeedControl({ availability, current, expectedClipIds, onSet, 'data-cut-action': _id }: SpeedControlProps) {
  const [open, setOpen] = useState(false)
  const trigger = useRef<HTMLButtonElement | null>(null)
  const close = () => setOpen(false)
  const set = (factor: number) => { onSet(factor, expectedClipIds); close() }
  const label = current === undefined ? 'Speed' : `Speed ${current}×`
  return (
    <>
      <Button
        ref={trigger}
        variant="quiet" size="sm"
        icon={<Icon name="speed" size={14} />}
        data-cut-action="timeline-speed"
        data-cut-speed-control=""
        aria-haspopup="dialog"
        aria-expanded={open}
        tooltip="Change the selected clip speed while preserving pitch"
        availability={availability}
        pressed={current !== undefined && current !== 1 ? true : undefined}
        onClick={() => setOpen((value) => !value)}
      >
        {label}
      </Button>
      {open && (
        <Popover anchor={trigger.current} side="bottom" align="start" size="sm" aria-label="Clip speed" onClose={close} data-cut-speed-popover="">
          <div className="tl-speed">
            <div className="tl-speed__presets">
              {SPEED_PRESETS.map((p) => (
                <Button
                  key={p}
                  variant="quiet" size="sm"
                  pressed={current === p}
                  data-cut-action="speed-preset"
                  data-cut-speed-preset={p}
                  tooltip={p === 1 ? 'Normal speed (clear retime)' : p > 1 ? `${p}× — faster` : `${p}× — slow motion`}
                  onClick={() => set(p)}
                >
                  {p}×
                </Button>
              ))}
            </div>
            <SpeedCustomField current={current} onSet={set} availability={availability} />
          </div>
        </Popover>
      )}
    </>
  )
}
