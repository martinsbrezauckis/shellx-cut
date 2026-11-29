import { useEffect, useState } from 'react'
import type { Keyframe, KfInterp } from '../../lib/client'
import { Icon } from '../../icons'
import { Button, IconButton } from '../../ds/controls'
import { NumberField, Select } from '../../ds/inputs'
import { AvailabilityGroup, availabilitySentence as sentence, useControl } from '../../lib/availability'
import { useVolumeAutomation } from '../../app/VolumeAutomationContext'
import {
  clampAutomationPercent,
  clampAutomationTime,
  formatAutomationPercent,
  formatAutomationTime,
  removeVolumeAutomationPoint,
  replaceVolumeAutomationPoint,
  volumeAutomationInterpolation,
  VOLUME_AUTOMATION_MAX_PERCENT,
  VOLUME_AUTOMATION_INTERPOLATIONS,
} from './volumeAutomationModel'
import { seedVolumeAutomationPoints } from '../Timeline/volumeAutomationLaneModel'
export interface VolumeAutomationEditorProps {
  clipId: string
  /** Realized clip-local duration after any retime, as enforced by edit.keyframe. */
  durationMs: number
  keyframes: Keyframe[] | null | undefined
  /** Ephemeral project.state revision, carried separately from durable Project. */
  projectRevision?: string | null
  /** `edit.keyframe` fails closed while the clip has a non-linear speed ramp. */
  hasSpeedRamp?: boolean
  /** Static gain seeds the first automation track without changing playback. */
  staticGainDb?: number
}
/** Inspector-level manual volume automation: a real clip-local control-point editor, not a faux timeline lane. */
export default function VolumeAutomationEditor(props: VolumeAutomationEditorProps) {
  // A speed ramp or a clip with no usable length blocks the whole editor: one line, every control greyed in place.
  return (
    <AvailabilityGroup
      id="inspector-automation"
      conditions={{
        'inspector.automation-ramp': props.hasSpeedRamp === true,
        'inspector.automation-too-short': !(Number.isFinite(props.durationMs) && props.durationMs > 0),
      }}
      blocked="grey"
    >
      <VolumeAutomationBody {...props} />
    </AvailabilityGroup>
  )
}

function VolumeAutomationBody({
  clipId,
  durationMs,
  keyframes,
  projectRevision,
  hasSpeedRamp = false,
  staticGainDb = 0,
}: VolumeAutomationEditorProps) {
  const automation = useVolumeAutomation({ clipId, durationMs, keyframes, projectRevision, hasSpeedRamp, staticGainDb })
  const track = automation.track
  const [timeMs, setTimeMs] = useState(0)
  const [percent, setPercent] = useState(100)
  const [interp, setInterp] = useState<KfInterp>(track.interp)
  const [selectedPointMs, setSelectedPointMs] = useState<number | null>(null)
  // A second edit while one is being saved is ignored (well under a second). When the project itself is not ready
  // (still loading, changed underneath), the coordinator answers in the status line below.
  const busy = automation.mutationState.inFlight
  const addAnswer = useControl('volume-automation-add', {})
  const interpAnswer = useControl('volume-automation-interpolation', { 'inspector.no-points': track.points.length === 0 })
  const clearAnswer = useControl('volume-automation-clear', { 'inspector.no-points': track.points.length === 0 })

  // A new clip needs a fresh drafting point; project refresh supplies the list.
  useEffect(() => {
    setTimeMs(0)
    setPercent(100)
    setInterp(track.interp)
    setSelectedPointMs(null)
  }, [clipId]) // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => setInterp(track.interp), [track.interp])

  const commit = (points: { t_ms: number; value: number }[], nextInterp: KfInterp, rationale: string) =>
    automation.commit(points, nextInterp, rationale)

  const addOrUpdate = () => {
    if (busy) return
    const nextTime = clampAutomationTime(timeMs, durationMs)
    const nextPercent = clampAutomationPercent(percent)
    setTimeMs(nextTime)
    setPercent(nextPercent)
    setSelectedPointMs(nextTime)
    const seeded = seedVolumeAutomationPoints(track.points, durationMs, staticGainDb)
    const points = replaceVolumeAutomationPoint(seeded, nextTime, nextPercent)
    void commit(points, interp, `inspector: volume automation at ${nextTime}ms = ${nextPercent}%`)
  }

  const changeInterpolation = (value: string) => {
    if (busy) return
    const next = volumeAutomationInterpolation(value, interp)
    setInterp(next)
    if (track.points.length) void commit(track.points, next, `inspector: volume automation interpolation ${next}`)
  }

  const removePoint = (tMs: number) => {
    if (busy) return
    const points = removeVolumeAutomationPoint(track.points, tMs)
    if (selectedPointMs === tMs) setSelectedPointMs(null)
    void commit(points, interp, `inspector: remove volume automation point at ${tMs}ms`)
  }

  const selectPoint = (point: { t_ms: number; value: number }) => {
    setTimeMs(point.t_ms)
    setPercent(Math.round(point.value * 100))
    setSelectedPointMs(point.t_ms)
  }

  useEffect(() => {
    const editFromTimeline = (event: Event) => {
      const detail = (event as CustomEvent<{ clipId?: string; tMs?: number }>).detail
      if (detail?.clipId !== clipId || typeof detail.tMs !== 'number') return
      const point = track.points.find((candidate) => candidate.t_ms === detail.tMs)
      if (!point) return
      selectPoint(point)
      requestAnimationFrame(() => {
        document.querySelector<HTMLElement>(`[data-cut-volume-automation-point="${point.t_ms}"] [data-cut-action="volume-automation-point"]`)?.focus()
      })
    }
    document.addEventListener('cut:edit-volume-automation-point', editFromTimeline)
    return () => document.removeEventListener('cut:edit-volume-automation-point', editFromTimeline)
  }, [clipId, track.points])

  const basic = VOLUME_AUTOMATION_INTERPOLATIONS.filter((option) => option.group === 'Basic')
  const advanced = VOLUME_AUTOMATION_INTERPOLATIONS.filter((option) => option.group === 'Advanced')
  const maxTime = Math.max(0, Math.round(durationMs))

  return (
    <div
      className="insp__group insp__automation"
      data-cut-volume-automation
      data-cut-volume-automation-points={track.points.length}
      data-cut-volume-automation-interp={track.interp}
      data-cut-volume-automation-selected={selectedPointMs ?? undefined}
    >
      <div className="insp__group-title insp__group-title--sub">Volume automation</div>
      <p className="insp__hint">
        Add points to shape this clip’s level over time.
      </p>
      <p className="insp__hint">
        Automation overrides static Gain while points exist. Clear it to return to the Gain control above.
      </p>
      {track.points.length === 1 && <p className="insp__hint">One point holds its level for the whole clip. Add another point to make a ramp.</p>}
      <div className="insp__row">
        <NumberField
          label="Time in clip (seconds)"
          inline
          data-cut-action="volume-automation-time"
          value={timeMs / 1000}
          min={0}
          max={maxTime / 1000}
          step={0.01}
          size="sm"
          onPreview={(value) => setTimeMs(Math.round(value * 1000))}
          onCommit={(value) => setTimeMs(Math.round(value * 1000))}
        />
        <NumberField
          label="Level (%)"
          inline
          data-cut-action="volume-automation-level"
          value={percent}
          min={0}
          max={VOLUME_AUTOMATION_MAX_PERCENT}
          step={1}
          size="sm"
          onPreview={setPercent}
          onCommit={setPercent}
        />
      </div>

      <div className="insp__row">
        <Select
          label="Interpolation"
          aria-label="Volume automation interpolation"
          data-cut-action="volume-automation-interpolation"
          options={[
            { group: 'Basic', options: basic.map((option) => ({ value: option.value, label: option.label })) },
            { group: 'Advanced', options: advanced.map((option) => ({ value: option.value, label: option.label })) },
          ]}
          value={interp}
          availability={interpAnswer}
          onChange={(value) => changeInterpolation(String(value))}
        />
      </div>
      <div className="insp__row insp__automation-actions">
        <Button
          data-cut-action="volume-automation-add"
          availability={addAnswer}
          onClick={addOrUpdate}
        >
          Add / update point
        </Button>
        <Button
          data-cut-action="volume-automation-clear"
          availability={clearAnswer}
          onClick={() => { if (!busy) void commit([], interp, 'inspector: clear volume automation') }}
        >
          Clear automation
        </Button>
      </div>

      {track.points.length > 0 ? (
        <ul className="insp__list" aria-label="Volume automation points">
          {track.points.map((point) => (
            <PointRow
              key={point.t_ms}
              point={point}
              selected={selectedPointMs === point.t_ms}
              onSelect={() => selectPoint(point)}
              onRemove={() => removePoint(point.t_ms)}
            />
          ))}
        </ul>
      ) : (
        <p className="insp__hint" data-cut-volume-automation-empty>{sentence('inspector.no-points')}</p>
      )}
      <p className={`insp__hint${automation.message.startsWith('Could not') || automation.message.startsWith('Project changed') ? ' insp__hint--error' : ''}`} data-cut-volume-automation-status role="status" aria-live="polite">{automation.message}</p>
    </div>
  )
}

/** One automation point: select it to edit it, or remove it. */
function PointRow({ point, selected, onSelect, onRemove }: {
  point: { t_ms: number; value: number }
  selected: boolean
  onSelect: () => void
  onRemove: () => void
}) {
  const answer = useControl('volume-automation-point', {})
  return (
    <li className="insp__list-row" data-cut-volume-automation-point={point.t_ms}>
      <Button
        variant="quiet"
        size="sm"
        className="insp__list-label"
        data-cut-action="volume-automation-point"
        aria-label={`Edit volume point at ${formatAutomationTime(point.t_ms)}`}
        pressed={selected}
        availability={answer}
        onClick={onSelect}
      >
        {formatAutomationTime(point.t_ms)} · {formatAutomationPercent(point.value)}
      </Button>
      <IconButton
        size="xs"
        label={`Remove volume point at ${formatAutomationTime(point.t_ms)}`}
        icon={<Icon name="minus" size={14} />}
        data-cut-action="volume-automation-remove"
        availability={answer}
        onClick={onRemove}
      />
    </li>
  )
}
