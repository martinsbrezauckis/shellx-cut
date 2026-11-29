import { useState } from 'react'
import { Icon } from '../../icons'
import { Button, IconButton } from '../../ds/controls'
import { NumberField } from '../../ds/inputs'
import { useControl } from '../../lib/availability'
import type { RampBlockers } from './SpeedSection'
import { publishUserActionHint } from '../../lib/userActionFeedback'
import {
  createSpeedRampDraft,
  insertSpeedRampPoint,
  SPEED_RAMP_MAX_POINTS,
  SPEED_RAMP_MIN_POINTS,
  type SpeedRampDraft,
  type StoredSpeedRamp,
  validateSpeedRampDraft,
} from './speedRampEditorModel'
import './speedRamp.css'

interface SpeedRampCurveEditorProps {
  srcDurMs: number
  stored: StoredSpeedRamp | null | undefined
  /** What the clip carries that a speed ramp cannot be combined with (Apply curve greys with the matching rule). */
  rampBlockers: RampBlockers
  onApply: (points: Array<{ at_ms: number; factor: number }>, segments: number) => void
}

function replacePoint(
  draft: SpeedRampDraft,
  index: number,
  field: 'atSeconds' | 'factor',
  value: string,
): SpeedRampDraft {
  return {
    ...draft,
    points: draft.points.map((point, pointIndex) => (
      pointIndex === index ? { ...point, [field]: value } : point
    )),
  }
}

const numberOrNull = (text: string) => (text.trim() !== '' && Number.isFinite(Number(text)) ? Number(text) : null)

export default function SpeedRampCurveEditor({
  srcDurMs,
  stored,
  rampBlockers,
  onApply,
}: SpeedRampCurveEditorProps) {
  const [draft, setDraft] = useState(() => createSpeedRampDraft(stored, srcDurMs))
  const validation = validateSpeedRampDraft(draft, srcDurMs)
  const durationSeconds = Math.max(0, srcDurMs / 1000)
  const applyAnswer = useControl('speed-ramp-custom-apply', {
    'inspector.ramp-animation': rampBlockers.animation,
    'inspector.ramp-keyframes': rampBlockers.keyframes,
    'inspector.ramp-matte': rampBlockers.matte,
    'inspector.ramp-redaction': rampBlockers.redaction,
    'inspector.ramp-stabilization': rampBlockers.stabilization,
  })
  const addAnswer = useControl('speed-ramp-point-add', { 'inspector.curve-max-points': draft.points.length >= SPEED_RAMP_MAX_POINTS })
  // A curve that is not valid yet is a field error: the message sits under the editor and a click on
  // Apply or Add says it again (never a dead click).
  const explainInvalid = () => { if (validation.reason) publishUserActionHint(validation.reason, { source: 'speed-ramp-curve' }) }

  return (
    <div className="speed-ramp-editor" data-cut-speed-ramp-editor>
      <div className="speed-ramp-editor__head" aria-hidden="true">
        <span>Source time</span>
        <span>Speed</span>
        <span />
      </div>
      <div className="speed-ramp-editor__points">
        {draft.points.map((point, index) => (
          <RampPoint
            key={index}
            index={index}
            atSeconds={point.atSeconds}
            factor={point.factor}
            invalid={validation.invalidPoint === index}
            durationSeconds={durationSeconds}
            last={draft.points.length <= SPEED_RAMP_MIN_POINTS}
            onAt={(text) => setDraft((current) => replacePoint(current, index, 'atSeconds', text))}
            onFactor={(text) => setDraft((current) => replacePoint(current, index, 'factor', text))}
            onRemove={() => setDraft((current) => ({
              ...current,
              points: current.points.filter((_, pointIndex) => pointIndex !== index),
            }))}
          />
        ))}
      </div>
      <div className="speed-ramp-editor__footer">
        <Button
          size="sm"
          data-cut-action="speed-ramp-point-add"
          data-cut-speed-ramp-add
          availability={addAnswer}
          tooltip="Add a point in the largest source-time gap"
          onClick={() => { if (validation.points) setDraft(insertSpeedRampPoint(draft, srcDurMs)); else explainInvalid() }}
        >Add point</Button>
        <Button
          variant="primary"
          size="sm"
          data-cut-action="speed-ramp-custom-apply"
          data-cut-speed-ramp-apply-custom
          availability={applyAnswer}
          tooltip="Apply this variable-speed curve"
          onClick={() => { if (validation.points) onApply(validation.points, draft.segments); else explainInvalid() }}
        >Apply curve</Button>
      </div>
      <p
        id="cut-speed-ramp-validation"
        className={`insp__hint${validation.reason ? ' insp__hint--error' : ''}`}
        data-cut-speed-ramp-validation={validation.reason ? 'invalid' : 'valid'}
        role="status"
      >
        {validation.reason ?? `${draft.points.length} points · current render detail retained`}
      </p>
    </div>
  )
}

/** One control point: its two fields and its remove button (own component so each point has its own answer). */
function RampPoint({ index, atSeconds, factor, invalid, durationSeconds, last, onAt, onFactor, onRemove }: {
  index: number
  atSeconds: string
  factor: string
  invalid: boolean
  durationSeconds: number
  last: boolean
  onAt: (text: string) => void
  onFactor: (text: string) => void
  onRemove: () => void
}) {
  const removeAnswer = useControl('speed-ramp-point-remove', { 'inspector.curve-min-points': last })
  return (
    <div className="speed-ramp-editor__point" data-cut-speed-ramp-point={index}>
      <NumberField
        className="speed-ramp-editor__input"
        data-cut-action="speed-ramp-point"
        data-cut-speed-ramp-at={index}
        aria-label={`Point ${index + 1} source time in seconds`}
        aria-describedby="cut-speed-ramp-validation"
        size="sm"
        value={numberOrNull(atSeconds)}
        min={0}
        max={durationSeconds}
        step={0.001}
        unit="s"
        outOfRange="reject"
        invalid={invalid}
        onDraftChange={onAt}
        onCommit={(value) => onAt(String(value))}
      />
      <NumberField
        className="speed-ramp-editor__input"
        data-cut-action="speed-ramp-point"
        data-cut-speed-ramp-factor={index}
        aria-label={`Point ${index + 1} speed factor`}
        aria-describedby="cut-speed-ramp-validation"
        size="sm"
        value={numberOrNull(factor)}
        min={0.25}
        max={4}
        step={0.05}
        unit="×"
        outOfRange="reject"
        invalid={invalid}
        onDraftChange={onFactor}
        onCommit={(value) => onFactor(String(value))}
      />
      <IconButton
        size="xs"
        label={`Remove speed-ramp point ${index + 1}`}
        icon={<Icon name="minus" size={14} />}
        data-cut-action="speed-ramp-point-remove"
        data-cut-speed-ramp-remove={index}
        availability={removeAnswer}
        onClick={onRemove}
      />
    </div>
  )
}
