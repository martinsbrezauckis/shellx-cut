import { engineMediaUrl } from '../../lib/mediaUrl'
import { MediaVideo } from '../../lib/MediaVideo'
import { recordingNotice } from './recordingUiModel'
import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from 'react'
import {
  API_BASE,
  callVerb,
  type ScreenRecordRehearsalStartResult,
} from '../../lib/client'
import type { RecordingSourceKind } from './regionPickerModel'
import { useControl } from '../../lib/availability'
import type { GreyConditions } from '../../lib/availability/types'
import { Button } from '../../ds/controls'
import { Disclosure, MediaPlayer } from '../../ds/containers'
import { Notice } from '../../ds/feedback'

type RehearsalState =
  | { kind: 'idle' }
  | { kind: 'running' }
  | { kind: 'ready'; take: ScreenRecordRehearsalStartResult }
  | { kind: 'error'; detail: string }

interface RecordingRehearsalProps {
  /** What holds Rehearse now (a current source, finished checks, an applied frame rate); the first true one decides. */
  conditions?: GreyConditions
  sourceKind: RecordingSourceKind
  fps: number
  monitor: number | null
  monitorId: string | null
  windowId: string | null
  /** Refreshes Doctor after the native take returns or is cleaned up. */
  onRefresh: () => void
}

/** Every disposable take is bound to this exact current recorder selection. */
export function recordingRehearsalConfigKey({
  sourceKind,
  fps,
  monitor,
  monitorId,
  windowId,
}: Pick<RecordingRehearsalProps, 'sourceKind' | 'fps' | 'monitor' | 'monitorId' | 'windowId'>): string {
  return JSON.stringify([sourceKind, fps, monitor, monitorId, windowId])
}

function sourceLabel(source: RecordingSourceKind): string {
  if (source === 'window') return 'selected window'
  if (source === 'region') return 'selected area'
  return 'selected display'
}

/** Own Space before the browser controls so inline and fullscreen toggle once. */
export function recordingRehearsalPlaybackKey(event: KeyboardEvent<HTMLVideoElement>): void {
  const video = event.currentTarget
  if (event.key !== ' ' || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey
    || event.defaultPrevented || event.target !== video || video.ownerDocument.activeElement !== video) return
  event.preventDefault()
  event.stopPropagation()
  if (event.type !== 'keydown' || event.repeat) return
  if (video.paused) {
    // A discarded take or blocked browser play request must not reject globally.
    // Actual media failures still use the video's existing onError surface.
    void video.play().catch(() => {})
  } else video.pause()
}

/**
 * A rehearsal is deliberately a real but disposable native video take. The
 * endpoint in its result is an opaque, revocable server capability; it is not
 * a project media path and cannot turn into a recording implicitly.
 */
export function RecordingRehearsal({
  conditions,
  sourceKind,
  fps,
  monitor,
  monitorId,
  windowId,
  onRefresh,
}: RecordingRehearsalProps) {
  const [state, setState] = useState<RehearsalState>({ kind: 'idle' })
  const availability = useControl('record-rehearse', { ...conditions, 'record.region-rehearsal': sourceKind === 'region' })
  const requestId = useRef(0)
  const activeHandle = useRef<string | null>(null)
  const configKey = recordingRehearsalConfigKey({ sourceKind, fps, monitor, monitorId, windowId })
  const configKeyRef = useRef(configKey)

  const discard = useCallback(async (handle = activeHandle.current) => {
    if (!handle) return
    if (activeHandle.current === handle) activeHandle.current = null
    try {
      await callVerb('screen_record.rehearsal_discard', { handle })
    } finally {
      onRefresh()
    }
  }, [onRefresh])

  // Closing/navigating away always drops the short-lived capability. If an
  // in-flight native take returns after cleanup begins, `rehearse` below sees
  // the bumped request id and explicitly discards that late result too.
  useEffect(() => () => {
    requestId.current += 1
    void discard()
  }, [discard])

  // A ready or running take is evidence only for the configuration that
  // created it. Replacing any source identity or fps hides it immediately;
  // the increment also makes a late start response discard itself.
  useEffect(() => {
    if (configKeyRef.current === configKey) return
    configKeyRef.current = configKey
    requestId.current += 1
    const priorHandle = activeHandle.current
    activeHandle.current = null
    setState({ kind: 'idle' })
    if (priorHandle) void discard(priorHandle)
  }, [configKey, discard])

  const rehearse = useCallback(async () => {
    if (sourceKind === 'region') {
      setState({ kind: 'error', detail: 'Use the area preview, or record a short take with Start.' })
      return
    }
    const id = ++requestId.current
    await discard()
    if (id !== requestId.current) return
    setState({ kind: 'running' })
    const args: { duration_ms: number; fps: number; monitor?: number; monitor_id?: string; window?: string } = {
      duration_ms: 3_000,
      fps,
    }
    if (sourceKind === 'window' && windowId) args.window = windowId
    else {
      if (monitor !== null) args.monitor = monitor
      if (monitorId) args.monitor_id = monitorId
    }
    try {
      const response = await callVerb('screen_record.rehearsal_start', args)
      const take = response.result
      if (id !== requestId.current) {
        if (response.ok && take) void discard(take.playback_handle)
        return
      }
      if (!response.ok || !take) {
        setState({
          kind: 'error',
          detail: response.error?.suggested_action ?? response.error?.message ?? 'The practice recording did not finish. Check the setup and try again.',
        })
        return
      }
      activeHandle.current = take.playback_handle
      setState({ kind: 'ready', take })
      onRefresh()
    } catch {
      if (id === requestId.current) {
        setState({ kind: 'error', detail: 'The practice recording could not start. Check the setup and try again.' })
      }
    }
  }, [discard, fps, monitor, monitorId, onRefresh, sourceKind, windowId])

  const status = state.kind === 'running'
    ? `Capturing a 3-second rehearsal of your ${sourceLabel(sourceKind)}…`
    : state.kind === 'ready'
      ? 'Playback is ready. It is temporary and will be discarded when you leave or start recording.'
      : state.kind === 'error'
        ? state.detail
        : `Optionally take a 3-second rehearsal of your ${sourceLabel(sourceKind)} to check it before recording.`

  return (
    <section className="rec-rehearsal" data-cut-rec-rehearsal data-cut-rec-rehearsal-state={state.kind}>
      <div className="rec-rehearsal__head">
        <div>
          <span className="rec__eyebrow">Optional check</span>
          <strong>Rehearse setup</strong>
        </div>
        <Button
          variant="quiet"
          size="sm"
          data-cut-action="record-rehearse"
          availability={availability}
          reasonPlace="tooltip"
          busy={state.kind === 'running'}
          onClick={() => { void rehearse() }}
        >
          {state.kind === 'running' ? 'Capturing…' : state.kind === 'ready' ? 'Try again' : 'Rehearse'}
        </Button>
      </div>
      {state.kind === 'error'
        ? <Notice tone="error" className="rec-rehearsal__status" data-cut-rec-rehearsal-status>{recordingNotice(status, 'The practice recording could not be completed. Check your recording setup and try again.')}</Notice>
        : <p className="rec-rehearsal__status" data-cut-rec-rehearsal-status role="status" aria-live="polite">{recordingNotice(status, 'The practice recording could not be completed. Check your recording setup and try again.')}</p>}
      <Notice tone="neutral" live="off" className="rec-rehearsal__boundary" data-cut-rec-rehearsal-disposable>
        This is a disposable test take: it does not create a project, recording, recovery item, or timeline media.
      </Notice>
      <Disclosure
        variant="details"
        title="What rehearsal checks"
        keepMounted
        data-cut-action="record-rehearsal-details-toggle"
        containerProps={{ className: 'rec-rehearsal__details', 'data-cut-rec-rehearsal-details': '' }}
      >
        <Notice tone="neutral" live="off" className="rec-rehearsal__boundary" data-cut-rec-rehearsal-audio-boundary>
          Playback verifies the selected picture source. Microphone and system-audio checks remain separate, so this take never claims audio that it did not capture.
        </Notice>
      </Disclosure>
      {state.kind === 'ready' && (
        <div className="rec-rehearsal__playback" data-cut-rec-rehearsal-playback>
          <MediaPlayer label="Practice recording" failure="This recording could not play. Try a new practice recording.">
            <MediaVideo
              data-cut-rec-rehearsal-video
              src={engineMediaUrl(`${API_BASE}${state.take.playback_url}`)}
              autoPlay
              playsInline
              onKeyDownCapture={recordingRehearsalPlaybackKey}
              onKeyUpCapture={recordingRehearsalPlaybackKey}
              onError={() => setState({ kind: 'error', detail: 'The practice recording finished, but Cut could not play it. Try a new practice recording.' })}
            />
          </MediaPlayer>
          <Button
            variant="link"
            data-cut-action="record-rehearsal-discard"
            onClick={() => {
              void discard(state.take.playback_handle)
              setState({ kind: 'idle' })
            }}
          >
            Discard rehearsal
          </Button>
        </div>
      )}
    </section>
  )
}
