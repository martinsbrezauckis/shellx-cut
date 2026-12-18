import { useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent } from 'react'
import type { Keyframe } from '../../lib/client'
import { useVolumeAutomation } from '../../app/VolumeAutomationContext'
import {
  clampAutomationTime,
  formatAutomationTime,
} from '../Inspector/volumeAutomationModel'
import {
  VOLUME_AUTOMATION_MAX_DB,
  VOLUME_AUTOMATION_MIN_DB,
  addVolumeAutomationPoint,
  formatAutomationDb,
  linearVolumeToDb,
  moveVolumeAutomationPoint,
  playheadIsOverSelectedClip,
  volumeAutomationDragStillCurrent,
} from './volumeAutomationLaneModel'
import { msToPx, type LaidItem } from './layout'
import { IconButton } from '../../ds/controls'
import { useControlAvailability } from '../../ds/base'
import { Icon } from '../../icons'
import { explainIfUnavailable, useControl, type ControlAnswer } from '../../lib/availability'
import { SENTENCES } from './timelineSentences'
import { Hint } from '../../components/Hint'

interface TimelineVolumeAutomationLaneProps {
  item: LaidItem
  clip: { id: string; keyframes?: Keyframe[]; gain_db?: number; speed_ramp?: unknown }
  playheadMs: number
  projectRevision: string
  locked: boolean
  zoom: number
}

type LanePoint = { t_ms: number; value: number }

function pointStyle(point: LanePoint, durationMs: number) {
  const left = `${(100 * point.t_ms) / Math.max(1, durationMs)}%`
  const top = `${(100 * (VOLUME_AUTOMATION_MAX_DB - linearVolumeToDb(point.value))) / (VOLUME_AUTOMATION_MAX_DB - VOLUME_AUTOMATION_MIN_DB)}%`
  return { left, top }
}

function curvePoints(points: LanePoint[], durationMs: number) {
  return points.map((point) => {
    const x = (100 * point.t_ms) / Math.max(1, durationMs)
    const y = (100 * (VOLUME_AUTOMATION_MAX_DB - linearVolumeToDb(point.value))) / (VOLUME_AUTOMATION_MAX_DB - VOLUME_AUTOMATION_MIN_DB)
    return `${x},${y}`
  }).join(' ')
}

/** A volume point: a handle ON the curve, hand-made (it is placed in percent of the
 * lane and captures the pointer while dragged). It goes through the shared
 * availability hook so a press while the lane is read-only says why instead of
 * dragging; it stays drawn (the curve is the person's data) and is never greyed. */
function VolumePoint({ point, durationMs, answer, clipId, onDragStart }: {
  point: LanePoint
  durationMs: number
  answer: ControlAnswer
  clipId: string
  onDragStart: (event: PointerEvent<HTMLButtonElement>, point: LanePoint) => void
}) {
  const av = useControlAvailability({ availability: answer, kind: 'action' }, {
    type: 'button' as const,
    className: 'tl-volume-lane__point ds-focusable ds-focusable--inset',
    style: pointStyle(point, durationMs),
    'data-cut-action': 'timeline-volume-point',
    'data-cut-volume-point': point.t_ms,
    'aria-label': `Volume point at ${formatAutomationTime(point.t_ms)}, ${formatAutomationDb(point.value)}. Drag to adjust; use Inspector for exact values.`,
    onPointerDown: (event: PointerEvent<HTMLButtonElement>) => av.guard(onDragStart)(event, point),
    onKeyDown: (event: ReactKeyboardEvent<HTMLButtonElement>) => {
      if (event.key !== 'Enter' && event.key !== ' ') return
      event.preventDefault()
      event.stopPropagation()
      document.dispatchEvent(new CustomEvent('cut:edit-volume-automation-point', { detail: { clipId, tMs: point.t_ms } }))
    },
  })
  return <><button {...av.props} data-cut-action="timeline-volume-point" />{av.tooltip}</>
}

/** Selected-audio clip rubber band. Its pointer transaction stays local until
 * pointer-up; the shared coordinator then sends exactly one full sorted SET. */
export default function TimelineVolumeAutomationLane({ item, clip, playheadMs, projectRevision, locked, zoom }: TimelineVolumeAutomationLaneProps) {
  const durationMs = Math.max(0, Math.round(item.durMs))
  const gainDb = typeof clip.gain_db === 'number' ? clip.gain_db : 0
  const automation = useVolumeAutomation({
    clipId: clip.id,
    durationMs,
    keyframes: clip.keyframes,
    projectRevision,
    hasSpeedRamp: clip.speed_ramp != null,
    staticGainDb: gainDb,
  })
  const [preview, setPreview] = useState<LanePoint[] | null>(null)
  const [dragging, setDragging] = useState(false)
  const [laneNotice, setLaneNotice] = useState('')
  const dragRef = useRef<{
    originalTimeMs: number
    initial: LanePoint[]
    revision: string | null
    trackFingerprint: string
  } | null>(null)
  const previewRef = useRef<LanePoint[] | null>(null)
  const dragCleanupRef = useRef<(() => void) | null>(null)
  previewRef.current = preview
  const points = preview ?? automation.track.points
  const currentRevisionRef = useRef<string | null>(automation.mutationState.projectRevision)
  const currentTrackFingerprintRef = useRef(JSON.stringify(automation.track))
  currentRevisionRef.current = automation.mutationState.projectRevision
  currentTrackFingerprintRef.current = JSON.stringify(automation.track)
  const clipPlayheadMs = clampAutomationTime(playheadMs - item.startMs, durationMs)
  const playheadIsOnClip = playheadIsOverSelectedClip(playheadMs, item.startMs, durationMs)
  const hasSpeedRamp = clip.speed_ramp != null
  // One answer for the whole lane: the first condition that holds decides. "Saving" is not one of
  // them (a save under a second is not shown as busy; a second action simply waits), and
  // "playhead outside the clip" is refused after the click (it changes with every frame).
  const add = useControl('timeline-volume-add', { 'track.locked': locked, 'clip.speed-ramp': hasSpeedRamp })
  const readOnly = add.state !== 'ready'
  const saving = automation.mutationState.inFlight
  const tooShort = durationMs <= 0
  const noticeTimer = useRef<number | null>(null)
  const tell = (message: string) => {
    setLaneNotice(message)
    if (noticeTimer.current !== null) window.clearTimeout(noticeTimer.current)
    noticeTimer.current = window.setTimeout(() => { setLaneNotice(''); noticeTimer.current = null }, 5000)
  }
  useEffect(() => () => { if (noticeTimer.current !== null) window.clearTimeout(noticeTimer.current) }, [])
  const polyline = useMemo(() => curvePoints(points, durationMs), [points, durationMs])

  const cancelDrag = () => {
    dragCleanupRef.current?.()
    dragCleanupRef.current = null
    dragRef.current = null
    previewRef.current = null
    setPreview(null)
    setDragging(false)
  }

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && dragRef.current) {
        event.preventDefault()
        cancelDrag()
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [])

  useEffect(() => () => {
    dragCleanupRef.current?.()
    dragCleanupRef.current = null
    dragRef.current = null
    previewRef.current = null
  }, [])

  const addAtPlayhead = () => {
    if (saving) return
    if (!playheadIsOnClip) { tell(SENTENCES.playheadOntoThisClip); return }
    const next = addVolumeAutomationPoint(automation.track.points, durationMs, clipPlayheadMs, gainDb)
    void automation.commit(next, automation.track.interp, `timeline: add volume point at ${clipPlayheadMs}ms`)
  }

  const onCurvePointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (!event.ctrlKey && !event.metaKey) return
    event.preventDefault()
    event.stopPropagation()
    if (readOnly) { explainIfUnavailable('timeline-volume-add'); return }
    if (saving) return
    const rect = event.currentTarget.getBoundingClientRect()
    const time = clampAutomationTime(((event.clientX - rect.left) / Math.max(1, rect.width)) * durationMs, durationMs)
    const next = addVolumeAutomationPoint(automation.track.points, durationMs, time, gainDb)
    void automation.commit(next, automation.track.interp, `timeline: add volume point at ${time}ms (accelerator)`)
  }

  const startDrag = (event: PointerEvent<HTMLButtonElement>, point: LanePoint) => {
    if (saving) return
    event.preventDefault()
    event.stopPropagation()
    const initial = automation.track.points.slice()
    const lane = event.currentTarget.closest<HTMLElement>('[data-cut-volume-lane]')
    setLaneNotice('')
    dragRef.current = {
      originalTimeMs: point.t_ms,
      initial,
      revision: automation.mutationState.projectRevision,
      trackFingerprint: JSON.stringify(automation.track),
    }
    previewRef.current = initial
    setPreview(initial)
    setDragging(true)
    const onMove = (move: globalThis.PointerEvent) => {
      const current = dragRef.current
      if (!current) return
      const rect = lane?.getBoundingClientRect()
      if (!rect) return
      const time = clampAutomationTime(((move.clientX - rect.left) / Math.max(1, rect.width)) * durationMs, durationMs)
      const db = VOLUME_AUTOMATION_MAX_DB - ((move.clientY - rect.top) / Math.max(1, rect.height)) * (VOLUME_AUTOMATION_MAX_DB - VOLUME_AUTOMATION_MIN_DB)
      const next = moveVolumeAutomationPoint(current.initial, current.originalTimeMs, time, db, durationMs)
      previewRef.current = next
      setPreview(next)
    }
    const cleanup = () => {
      window.removeEventListener('pointermove', onMove)
      window.removeEventListener('pointerup', onEnd)
      window.removeEventListener('pointercancel', onCancel)
    }
    const onEnd = (up: globalThis.PointerEvent) => {
      cleanup()
      dragCleanupRef.current = null
      const current = dragRef.current
      const next = previewRef.current
      dragRef.current = null
      previewRef.current = null
      setPreview(null)
      setDragging(false)
      if (!current || !next || up.type !== 'pointerup') return
      if (!volumeAutomationDragStillCurrent(
        current.revision,
        current.trackFingerprint,
        currentRevisionRef.current,
        currentTrackFingerprintRef.current,
      )) {
        setLaneNotice('Project changed while dragging. Review the current volume points and try again.')
        return
      }
      void automation.commit(next, automation.track.interp, `timeline: move volume point from ${current.originalTimeMs}ms`)
    }
    const onCancel = () => {
      cleanup()
      dragCleanupRef.current = null
      cancelDrag()
    }
    dragCleanupRef.current = cleanup
    window.addEventListener('pointermove', onMove)
    window.addEventListener('pointerup', onEnd)
    window.addEventListener('pointercancel', onCancel)
  }

  if (tooShort) return null
  return (
    <Hint as="div"
      className={`tl-volume-lane${dragging ? ' tl-volume-lane--dragging' : ''}${readOnly ? ' tl-volume-lane--readonly' : ''}`}
      style={{ left: msToPx(item.startMs, zoom), width: Math.max(2, msToPx(item.durMs, zoom)) }}
      data-cut-volume-lane={clip.id}
      data-cut-volume-lane-disabled={readOnly ? add.rule : undefined}
      aria-label={`Clip volume for ${item.label}`}
      tip="Clip volume. Drag a point, use Add point at the playhead, or Ctrl/Cmd-click the curve."
      onPointerDown={onCurvePointerDown}
    >
      <div className="tl-volume-lane__clip">
        <svg className="tl-volume-lane__curve" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
          {points.length > 0 && <polyline points={polyline} />}
        </svg>
        <IconButton
          className="tl-volume-lane__add"
          size="xs"
          label={`Add volume point at playhead ${formatAutomationTime(clipPlayheadMs)}`}
          tooltip="Add a volume point at the playhead"
          icon={<Icon name="plus" size={14} />}
          availability={add}
          data-cut-action="timeline-volume-add"
          onPointerDown={(event) => event.stopPropagation()}
          onMouseDown={(event) => event.stopPropagation()}
          onClick={(event) => { event.stopPropagation(); addAtPlayhead() }}
        />
        {points.map((point) => (
          <VolumePoint key={`${point.t_ms}:${point.value}`} point={point} durationMs={durationMs} answer={add} clipId={clip.id} onDragStart={startDrag} />
        ))}
        {(laneNotice || automation.message) && <span className="tl-volume-lane__status" role="status" aria-live="polite">{laneNotice || automation.message}</span>}
      </div>
    </Hint>
  )
}
