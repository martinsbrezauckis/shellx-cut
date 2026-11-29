import { useEffect, useState } from 'react'
import type { RecordingZoomSegment } from '../../lib/client'
import type { ControlAnswer } from '../../lib/availability'
import { Button, Segmented } from '../../ds/controls'
import { NumberField, Slider } from '../../ds/inputs'
import { speedPatch } from './recordingZoomModel'

export type ZoomPatch = Partial<RecordingZoomSegment> & { target?: 'pointer' }

interface CommitSliderProps {
  field: string
  label: string
  value: number
  min: number
  max: number
  step?: number
  availability: ControlAnswer
  commit: (value: number) => void
}

// A slider that follows the drag locally and commits ONCE when the drag or the
// key run ends (the old range input committed on pointer-up / arrow key-up).
function CommitSlider({ field, label, value, min, max, step = 0.1, availability, commit }: CommitSliderProps) {
  const [draft, setDraft] = useState(value)
  useEffect(() => setDraft(value), [value])
  return (
    <div className="insp__zoom-field">
      <span className="insp__label" id={`zoom-${field}-label`}>{label}</span>
      <Slider
        data-cut-recording-zoom-field={field}
        aria-labelledby={`zoom-${field}-label`}
        min={min}
        max={max}
        step={step}
        value={draft}
        availability={availability}
        onChange={setDraft}
        onCommit={(next) => { if (next !== value) commit(next) }}
      />
      <output>{draft}</output>
    </div>
  )
}

interface CommitNumberProps {
  field: string
  label: string
  value: number
  min: number
  max: number
  availability: ControlAnswer
  commit: (value: number) => void
}

function CommitNumber({ field, label, value, min, max, availability, commit }: CommitNumberProps) {
  return (
    <NumberField
      data-cut-recording-zoom-field={field}
      label={label}
      size="sm"
      min={min}
      max={max}
      step={0.001}
      precision={3}
      value={value}
      availability={availability}
      onCommit={(next) => { if (Number.isFinite(next) && next !== value) commit(next) }}
    />
  )
}

function ZoomSpeed({ segment, update, availability }: {
  segment: RecordingZoomSegment
  update: (patch: ZoomPatch) => void
  availability: ControlAnswer
}) {
  const choices = ['Slow', 'Normal', 'Fast']
  const selected = choices.find((choice) => {
    const ramps = speedPatch(choice)
    return segment.ramp_in_ms === ramps.ramp_in_ms && segment.ramp_out_ms === ramps.ramp_out_ms
  })

  return (
    <div className="insp__group">
      <span className="insp__label" id="zoom-speed-label">Zoom speed</span>
      <Segmented
        aria-labelledby="zoom-speed-label"
        size="sm"
        block
        mode="toggle"
        value={selected ?? null}
        onChange={(choice) => update(speedPatch(choice))}
        options={choices.map((choice) => ({
          value: choice, label: choice, availability, props: { 'data-cut-recording-zoom-speed': choice.toLowerCase() },
        }))}
      />
      {!selected && <p className="insp__hint">Custom ramp lengths</p>}
    </div>
  )
}

export default function RecordingZoomControls({ segment, durationMs, update, remove, availability }: {
  segment: RecordingZoomSegment
  durationMs: number
  update: (patch: ZoomPatch) => void
  remove: () => void
  /** The zooms are being updated into the video (or the track is locked): every edit waits. */
  availability: ControlAnswer
}) {
  return (
    <div className="insp__group">
      <CommitSlider field="strength" label="Strength" value={segment.scale} min={1.2} max={4}
        availability={availability} commit={(scale) => update({ scale })} />
      <Button data-cut-action="recording-zoom-pointer" availability={availability} onClick={() => update({ target: 'pointer' })}>
        Where the pointer was
      </Button>
      <p className="insp__hint">Choose a point to pin the target.</p>
      <div className="insp__zoom-grid" role="group" aria-label="Target grid">
        {['↖', '↑', '↗', '←', '•', '→', '↙', '↓', '↘'].map((symbol, index) => (
          <Button
            key={symbol}
            size="sm"
            data-cut-recording-zoom-target={index}
            aria-label={`Target row ${Math.floor(index / 3) + 1}, column ${index % 3 + 1}`}
            availability={availability}
            onClick={() => update({ cx: (index % 3 + 0.5) / 3, cy: (Math.floor(index / 3) + 0.5) / 3 })}
          >
            {symbol}
          </Button>
        ))}
      </div>
      <CommitSlider field="target-x" label="Target X" value={segment.cx} min={0} max={1} step={0.01}
        availability={availability} commit={(cx) => update({ cx })} />
      <CommitSlider field="target-y" label="Target Y" value={segment.cy} min={0} max={1} step={0.01}
        availability={availability} commit={(cy) => update({ cy })} />
      <CommitNumber
        field="start"
        label="Start (recording seconds)"
        value={segment.start_ms / 1000}
        min={0}
        max={segment.end_ms / 1000 - 0.001}
        availability={availability}
        commit={(value) => update({ start_ms: Math.round(value * 1000) })}
      />
      <CommitNumber
        field="length"
        label="Length (seconds)"
        value={(segment.end_ms - segment.start_ms) / 1000}
        min={0.001}
        max={(durationMs - segment.start_ms) / 1000}
        availability={availability}
        commit={(value) => update({ end_ms: segment.start_ms + Math.round(value * 1000) })}
      />
      <ZoomSpeed segment={segment} update={update} availability={availability} />
      <Button data-cut-action="recording-zoom-delete" availability={availability} onClick={remove}>Delete zoom</Button>
    </div>
  )
}
