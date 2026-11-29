import { useState } from 'react'
import { runUserVerb } from '../../lib/userActionFeedback'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import InspectorSection from '../../components/inspector/InspectorSection'
import PropertyRow from '../../components/inspector/PropertyRow'
import { SPEED_FACTOR_MAX, SPEED_FACTOR_MIN, SPEED_FACTOR_STEP } from '../Timeline/speedFactor'
import SpeedRampCurveEditor from './SpeedRampCurveEditor'
import type { InspectorSpeedRamp } from './model'
import { Select } from '../../ds/inputs'
import { useHint } from '../../components/Hint'

/** edit.speed_ramp PRESET curves (variable-speed "speed ramp"). Each builds a
 *  piecewise-linear speed curve over the clip's SOURCE window [0, D] (D = source
 *  duration ms). Factors stay in the verb's 0.25-4.0 range; points are strictly
 *  ascending by at_ms. */
type RampPreset = 'slow_fast_slow' | 'fast_slow_fast' | 'ramp_up' | 'ramp_down'
const RAMP_PRESETS: { key: RampPreset; label: string; points: (d: number) => { at_ms: number; factor: number }[] }[] = [
  { key: 'slow_fast_slow', label: 'Slow → fast → slow', points: (d) => [{ at_ms: 0, factor: 0.5 }, { at_ms: Math.round(d / 2), factor: 2 }, { at_ms: d, factor: 0.5 }] },
  { key: 'fast_slow_fast', label: 'Fast → slow → fast', points: (d) => [{ at_ms: 0, factor: 2 }, { at_ms: Math.round(d / 2), factor: 0.5 }, { at_ms: d, factor: 2 }] },
  { key: 'ramp_up', label: 'Ramp up (slow → fast)', points: (d) => [{ at_ms: 0, factor: 0.5 }, { at_ms: d, factor: 2 }] },
  { key: 'ramp_down', label: 'Ramp down (fast → slow)', points: (d) => [{ at_ms: 0, factor: 2 }, { at_ms: d, factor: 0.5 }] },
]

function rampPresetFromInput(value: string, fallback: RampPreset): RampPreset {
  for (const option of RAMP_PRESETS) {
    if (option.key === value) return option.key
  }
  return fallback
}

/** A 3-point ramp needs the midpoint distinct from both ends; below this the
 *  curve presets are hidden because the clip is too short to ramp meaningfully. */
const RAMP_MIN_DUR_MS = 400

/** Run one retime verb from the Inspector: a refusal says so (nothing silent), a success shows the composed frame. */
async function runTiming(
  run: () => ReturnType<typeof runUserVerb>,
): Promise<boolean> {
  const result = await run()
  if (result?.ok) document.dispatchEvent(new CustomEvent('cut:show-composed'))
  return result?.ok === true
}

export interface SpeedSectionProps {
  clipId: string
  speed: number
  reverse: boolean
  frozen: boolean
  speedRamp: InspectorSpeedRamp | null | undefined
  srcDurMs: number
  /** What the clip carries that the engine refuses to combine with a speed ramp (known from the clip). */
  rampBlockers: RampBlockers
}

/** The other features of a clip that cannot be combined with a speed ramp. */
export interface RampBlockers {
  animation: boolean
  keyframes: boolean
  matte: boolean
  redaction: boolean
  stabilization: boolean
}

const setSpeed = (clip: string, factor: number, rationale: string) =>
  runTiming(() => runUserVerb('edit.speed', { clip, factor, rationale }, 'The speed could not be changed. Try again.'))
const setReverse = (clip: string, enabled: boolean, rationale: string) =>
  runTiming(() => runUserVerb('edit.reverse', { clip, enabled, rationale }, 'Reverse could not be changed. Try again.'))
const setFreeze = (clip: string, enabled: boolean, rationale: string) =>
  runTiming(() => runUserVerb('edit.freeze', { clip, enabled, rationale }, 'Freeze could not be changed. Try again.'))
const setRamp = (clip: string, args: { points: { at_ms: number; factor: number }[]; segments?: number }, rationale: string, fallback: string) =>
  runTiming(() => runUserVerb('edit.speed_ramp', { clip, ...args, rationale }, fallback))

/** SPEED / RETIME section (video clips). A continuous Speed PropertyRow plus a
 *  Reverse toggle, Freeze toggle, and mutually exclusive speed-ramp controls.
 *  This is the single selected-clip Inspector home for edit.speed,
 *  edit.reverse, edit.freeze, and edit.speed_ramp. A ramp and a constant timing
 *  exclude each other: each side greys under ONE line that says what to do. */
export default function SpeedSection({
  clipId,
  speed,
  reverse,
  frozen,
  speedRamp,
  srcDurMs,
  rampBlockers,
}: SpeedSectionProps) {
  const speedRampApplied = Boolean(speedRamp)
  const plainTiming = speed === 1 && !reverse && !frozen
  const clearRamp = () => setRamp(clipId, { points: [] }, 'inspector: clear speed ramp', 'The speed ramp could not be cleared. Try again.')
  // A ramp has to go first: with a ramp set the engine refuses speed, reverse and freeze, even to switch them off.
  const resetTiming = async () => {
    if (speedRampApplied && !(await clearRamp())) return
    if (speed !== 1 && !(await setSpeed(clipId, 1, 'inspector: reset speed'))) return
    if (reverse && !(await setReverse(clipId, false, 'inspector: reset reverse'))) return
    if (frozen) await setFreeze(clipId, false, 'inspector: reset freeze')
  }
  const activeTiming = [
    speedRampApplied ? 'Speed ramp' : '',
    speed !== 1 ? `${speed}×` : '',
    reverse ? 'Reverse' : '',
    frozen ? 'Frozen' : '',
  ].filter(Boolean)

  return (
    <InspectorSection
      title="Speed & timing"
      sectionKey="speed"
      defaultCollapsed
      summary={activeTiming.length > 0 ? activeTiming.join(' · ') : '1× · forward'}
      summaryTone={activeTiming.length > 0 ? 'active' : 'neutral'}
      atDefault={plainTiming && !speedRampApplied}
      onReset={() => void resetTiming()}
    >
      <AvailabilityGroup id="inspector-speed-constant" conditions={{ 'clip.speed-ramp': speedRampApplied }} blocked="grey" onNext={() => void clearRamp()}>
        <ConstantTiming clipId={clipId} speed={speed} reverse={reverse} frozen={frozen} />
      </AvailabilityGroup>
      <div className="insp__group-title insp__group-title--sub">Speed ramp</div>
      <AvailabilityGroup
        id="inspector-speed-ramp"
        conditions={{
          'inspector.ramp-too-short': srcDurMs < RAMP_MIN_DUR_MS,
          'inspector.ramp-needs-plain-timing': !plainTiming,
        }}
        blocked="grey"
        onNext={() => void resetTiming()}
      >
        <RampTools clipId={clipId} srcDurMs={srcDurMs} speedRamp={speedRamp} rampBlockers={rampBlockers} onClear={() => void clearRamp()} />
      </AvailabilityGroup>
    </InspectorSection>
  )
}

/** Speed, Reverse and Freeze: one block that a speed ramp blocks as a whole. */
function ConstantTiming({ clipId, speed, reverse, frozen }: { clipId: string; speed: number; reverse: boolean; frozen: boolean }) {
  // Inside a greyed group these answers are the group's; outside they are ready.
  const reverseAnswer = useControl('speed-reverse', {})
  const freezeAnswer = useControl('speed-freeze', {})
  return (
    <>
      <PropertyRow
        label="Speed" propKey="speed" unit="×"
        value={speed} min={SPEED_FACTOR_MIN} max={SPEED_FACTOR_MAX} step={SPEED_FACTOR_STEP} default={1}
        onCommit={(v) => void setSpeed(clipId, v, `inspector: speed ${v}×`)}
      />
      <div className="insp__row">
        <Button
          pressed={reverse}
          data-cut-prop="speed-reverse"
          data-cut-speed-reverse-on={reverse ? 'true' : 'false'}
          availability={reverseAnswer}
          tooltip={reverse ? 'Play this clip forward again' : 'Play this clip backward'}
          onClick={() => void setReverse(clipId, !reverse, 'inspector: reverse')}
        >
          Reverse
        </Button>
        <Button
          pressed={frozen}
          data-cut-prop="speed-freeze"
          data-cut-speed-freeze-on={frozen ? 'true' : 'false'}
          availability={freezeAnswer}
          tooltip={frozen ? 'Release the freeze-frame and play normally' : 'Hold the first frame for the whole clip slot'}
          onClick={() => void setFreeze(clipId, !frozen, 'inspector: freeze frame')}
        >
          Freeze
        </Button>
      </div>
    </>
  )
}

/** The ramp presets, Apply, Clear and the custom curve. */
function RampTools({ clipId, srcDurMs, speedRamp, rampBlockers, onClear }: {
  clipId: string
  srcDurMs: number
  speedRamp: InspectorSpeedRamp | null | undefined
  rampBlockers: RampBlockers
  onClear: () => void
}) {
  const hint1 = useHint('Variable-speed curve to apply over this clip')
  const [rampPreset, setRampPreset] = useState<RampPreset>('slow_fast_slow')
  const [customOpen, setCustomOpen] = useState(false)
  const speedRampApplied = Boolean(speedRamp)
  const applyAnswer = useControl('speed-ramp', {
    'inspector.ramp-animation': rampBlockers.animation,
    'inspector.ramp-keyframes': rampBlockers.keyframes,
    'inspector.ramp-matte': rampBlockers.matte,
    'inspector.ramp-redaction': rampBlockers.redaction,
    'inspector.ramp-stabilization': rampBlockers.stabilization,
  })
  const clearAnswer = useControl('speed-ramp-clear', { 'inspector.no-ramp': !speedRampApplied })
  const customAnswer = useControl('speed-ramp-custom', {})
  const applyRamp = () => {
    const d = Math.round(srcDurMs)
    const preset = RAMP_PRESETS.find((p) => p.key === rampPreset)
    if (!preset) return
    void setRamp(clipId, { points: preset.points(d) }, `inspector: speed ramp ${rampPreset}`, 'The speed ramp could not be set. Try again.')
  }
  return (
    <div className="insp__group" data-cut-speed-ramp>
      <div className="insp__row">
        <Select
          aria-label="Speed ramp curve"
          data-cut-speed-ramp-preset=""
          options={RAMP_PRESETS.map(({ key, label }) => ({ value: key, label }))}
          value={rampPreset}
          {...hint1.props}
          onChange={(value) => setRampPreset(rampPresetFromInput(String(value), rampPreset))}
        />{hint1.node}
        <Button
          data-cut-action="speed-ramp"
          availability={applyAnswer}
          tooltip="Apply a variable-speed curve so the clip speeds up and slows down over its length"
          onClick={applyRamp}
        >Apply ramp</Button>
        <Button
          data-cut-action="speed-ramp-clear"
          availability={clearAnswer}
          tooltip="Remove the speed ramp (back to constant speed)"
          onClick={onClear}
        >Clear</Button>
      </div>
      <Button
        className="speed-ramp-editor__toggle"
        data-cut-action="speed-ramp-custom"
        aria-expanded={customOpen}
        availability={customAnswer}
        onClick={() => setCustomOpen((open) => !open)}
      >{customOpen ? 'Hide custom curve' : 'Custom curve…'}</Button>
      {customOpen ? (
        <SpeedRampCurveEditor
          key={`${clipId}:${JSON.stringify(speedRamp ?? null)}`}
          srcDurMs={srcDurMs}
          stored={speedRamp}
          rampBlockers={rampBlockers}
          onApply={(points, segments) => void setRamp(clipId, { points, segments }, 'inspector: custom speed ramp', 'The speed ramp could not be set. Try again.')}
        />
      ) : null}
    </div>
  )
}
