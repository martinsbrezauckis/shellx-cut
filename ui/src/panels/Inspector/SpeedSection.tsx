import { useState } from 'react'
import { runUserVerb } from '../../lib/userActionFeedback'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import InspectorSection from '../../components/inspector/InspectorSection'
import PropertyRow from '../../components/inspector/PropertyRow'
import { SPEED_FACTOR_MAX, SPEED_FACTOR_MIN, SPEED_FACTOR_STEP } from '../Timeline/speedFactor'
import SpeedRampCurveEditor from './SpeedRampCurveEditor'
import type { InspectorSpeedRamp } from './model'
import type { MediaClipKind } from './inspectorMediaTarget'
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
  showComposed = true,
): Promise<boolean> {
  const result = await run()
  if (result?.ok && showComposed) document.dispatchEvent(new CustomEvent('cut:show-composed'))
  return result?.ok === true
}

export interface SpeedSectionProps {
  clipId: string
  clipKind?: MediaClipKind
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

const setSpeed = (clip: string, factor: number, rationale: string, showComposed = true) =>
  runTiming(() => runUserVerb('edit.speed', { clip, factor, rationale }, 'The speed could not be changed. Try again.'), showComposed)
const setReverse = (clip: string, enabled: boolean, rationale: string, showComposed = true) =>
  runTiming(() => runUserVerb('edit.reverse', { clip, enabled, rationale }, 'Reverse could not be changed. Try again.'), showComposed)
const setFreeze = (clip: string, enabled: boolean, rationale: string) =>
  runTiming(() => runUserVerb('edit.freeze', { clip, enabled, rationale }, 'Freeze could not be changed. Try again.'), true)
const setRamp = (clip: string, args: { points: { at_ms: number; factor: number }[]; segments?: number }, rationale: string, fallback: string, showComposed = true) =>
  runTiming(() => runUserVerb('edit.speed_ramp', { clip, ...args, rationale }, fallback), showComposed)

/** SPEED / RETIME section (video, audio, and still clips; stills greyed with reason, audio Freeze greyed). */
export default function SpeedSection({
  clipId,
  clipKind = 'video',
  speed,
  reverse,
  frozen,
  speedRamp,
  srcDurMs,
  rampBlockers,
}: SpeedSectionProps) {
  const isAudio = clipKind === 'audio'
  const isStill = clipKind === 'image'
  const showComposed = !isAudio
  const speedRampApplied = Boolean(speedRamp)
  const plainTiming = speed === 1 && !reverse && !frozen
  const clearRamp = () => setRamp(clipId, { points: [] }, 'inspector: clear speed ramp', 'The speed ramp could not be cleared. Try again.', showComposed)
  // A ramp has to go first: with a ramp set the engine refuses speed, reverse and freeze, even to switch them off.
  const resetTiming = async () => {
    if (isStill) return
    if (speedRampApplied && !(await clearRamp())) return
    if (speed !== 1 && !(await setSpeed(clipId, 1, 'inspector: reset speed', showComposed))) return
    if (reverse && !(await setReverse(clipId, false, 'inspector: reset reverse', showComposed))) return
    if (frozen) await setFreeze(clipId, false, 'inspector: reset freeze')
  }
  const activeTiming = [
    speedRampApplied ? 'Speed ramp' : '',
    speed !== 1 ? `${speed}×` : '',
    reverse ? 'Reverse' : '',
    frozen ? 'Frozen' : '',
  ].filter(Boolean)
  const resetAnswer = useControl('inspector-section-reset', {
    'inspector.nothing-to-reset': plainTiming && !speedRampApplied,
    'inspector.speed-still': isStill,
  })

  return (
    <InspectorSection
      title="Speed & timing"
      sectionKey="speed"
      defaultCollapsed
      summary={isStill ? 'Not applicable' : activeTiming.length > 0 ? activeTiming.join(' · ') : '1× · forward'}
      summaryTone={isStill || activeTiming.length === 0 ? 'neutral' : 'active'}
      resetAvailability={resetAnswer}
      onReset={() => void resetTiming()}
    >
      <AvailabilityGroup id="inspector-speed-still" conditions={{ 'inspector.speed-still': isStill }} blocked="grey">
        <AvailabilityGroup id="inspector-speed-constant" conditions={{ 'clip.speed-ramp': speedRampApplied }} blocked="grey" onNext={() => void clearRamp()}>
          <ConstantTiming clipId={clipId} isAudio={isAudio && !speedRampApplied} showComposed={showComposed} speed={speed} reverse={reverse} frozen={frozen} />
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
          <RampTools clipId={clipId} showComposed={showComposed} srcDurMs={srcDurMs} speedRamp={speedRamp} rampBlockers={rampBlockers} onClear={() => void clearRamp()} />
        </AvailabilityGroup>
      </AvailabilityGroup>
    </InspectorSection>
  )
}

/** Speed, Reverse and Freeze: one block that a speed ramp blocks as a whole. */
function ConstantTiming({ clipId, isAudio, showComposed, speed, reverse, frozen }: { clipId: string; isAudio: boolean; showComposed: boolean; speed: number; reverse: boolean; frozen: boolean }) {
  // Inside a greyed group these answers are the group's; outside they are ready.
  const reverseAnswer = useControl('speed-reverse', {})
  return (
    <>
      <PropertyRow
        label="Speed" propKey="speed" unit="×"
        value={speed} min={SPEED_FACTOR_MIN} max={SPEED_FACTOR_MAX} step={SPEED_FACTOR_STEP} default={1}
        onCommit={(v) => void setSpeed(clipId, v, `inspector: speed ${v}×`, showComposed)}
      />
      <div className="insp__row">
        <Button
          pressed={reverse}
          data-cut-prop="speed-reverse"
          data-cut-speed-reverse-on={reverse ? 'true' : 'false'}
          availability={reverseAnswer}
          tooltip={reverse ? 'Play this clip forward again' : 'Play this clip backward'}
          onClick={() => void setReverse(clipId, !reverse, 'inspector: reverse', showComposed)}
        >
          Reverse
        </Button>
        <AvailabilityGroup id="inspector-speed-freeze" conditions={{ 'inspector.freeze-audio': isAudio }} blocked="grey">
          <FreezeButton clipId={clipId} frozen={frozen} />
        </AvailabilityGroup>
      </div>
    </>
  )
}

function FreezeButton({ clipId, frozen }: { clipId: string; frozen: boolean }) {
  const freezeAnswer = useControl('speed-freeze', {})
  return (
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
  )
}

/** The ramp presets, Apply, Clear and the custom curve. */
function RampTools({ clipId, showComposed, srcDurMs, speedRamp, rampBlockers, onClear }: {
  clipId: string
  showComposed: boolean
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
    void setRamp(clipId, { points: preset.points(d) }, `inspector: speed ramp ${rampPreset}`, 'The speed ramp could not be set. Try again.', showComposed)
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
          onApply={(points, segments) => void setRamp(clipId, { points, segments }, 'inspector: custom speed ramp', 'The speed ramp could not be set. Try again.', showComposed)}
        />
      ) : null}
    </div>
  )
}
