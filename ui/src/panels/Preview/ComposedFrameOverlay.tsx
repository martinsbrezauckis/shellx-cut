import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { usesPausedBaseCanvas } from './pausedBaseFrame'
import { Loading, Notice } from '../../ds/feedback'
import { frameUrl } from '../../lib/client'
import { previewFrameMs } from './model'
import type { Project } from '../../lib/client'
import { FRAME_DETAIL_LIMIT, PreviewPoster, type PreviewFrameFailure } from './PreviewPoster'
import { humanFailureMessage } from '../../lib/userActionFeedback'

/** The playhead has to rest this long before the exact frame is requested:
 * scrubbing and stepping stay on the instant live preview and never queue
 * engine renders. */
export const COMPOSED_REST_MS = 150
/** A request still running after this long shows the small busy mark. */
const BUSY_MARK_MS = 400

export type ComposedFrameState = 'off' | 'waiting' | 'pending' | 'shown' | 'failed'

export interface ComposedFrameStatus {
  state: ComposedFrameState
  atMs: number | null
  reason: string | null
  /** Rest -> picture on screen, for the last shown frame. */
  latencyMs: number | null
  /** Requests started since the monitor mounted (debug evidence for scrubbing cost). */
  requests: number
}

interface Request { large: boolean; key: string; atMs: number; url: string; startedAt: number }

const keyOf = (atMs: number, op: string | undefined, tools: number) => `${atMs}|${op ?? ''}|${tools}`

/** Show the same bounded, human-formatted reason retained for the monitor. */
export function frameFailureSentence(detail: string): string {
  return detail.trim() || 'The exact picture could not be loaded.'
}

/** The exact composed frame, drawn ON TOP of the still-mounted live preview
 * while the playhead rests (COMPOSED on, paused). It is removed the moment
 * play, a seek or an edit starts. A paused seek may keep a dimmed
 * composite while a base layer or the final poster is loading.
 * Turning Composed off can hold the current picture until the live decoder
 * reaches that same frame. The live preview underneath stays mounted,
 * so starting play never re-creates media elements. One request at a time; a
 * failure is said on the picture. State is published on the element for
 * ui.state (preview.composed_frame). */
export function ComposedFrameOverlay({
  largeOriginal, enabled, holdUntilLive = false, playCover = false, seekRevision, pendingEnd, seekCover, playheadMs, headOpId, durationMs, frameMs, project, toolRevision = 0, onShownChange,
}: {
  largeOriginal?: boolean
  enabled: boolean
  holdUntilLive?: boolean
  /** Keep the last complete exact picture until a starting transparent title has its first copy. */
  playCover?: boolean
  seekRevision?: number
  pendingEnd?: boolean
  seekCover?: 'layers' | 'rewind' | false
  playheadMs: number
  headOpId?: string
  durationMs: number
  frameMs: number
  project?: Project | null
  toolRevision?: number
  /** The exact frame is (true) or is not (false) what the person sees now. */
  onShownChange?: (shown: boolean) => void
}) {
  const atMs = previewFrameMs(playheadMs, durationMs, frameMs, project)
  const [request, setRequest] = useState<Request | null>(null)
  // Keep the decoded opening in this stage only. The edit and tool
  // revision must still match when Rewind needs it again.
  const opening = useRef<Request | null>(null)
  const large = !!largeOriginal && usesPausedBaseCanvas()
  const [shownKey, setShownKey] = useState<string | null>(null)
  const frameKey = keyOf(atMs, headOpId, toolRevision)
  const [failed, setFailed] = useState<{ key: string; reason: string } | null>(null)
  const holding = holdUntilLive && (shownKey === frameKey || (request?.key === frameKey && failed?.key !== frameKey))
  const wantKey = enabled || holding ? frameKey : null
  useLayoutEffect(() => { opening.current = null }, [headOpId, toolRevision, large])
  const saved = opening.current
  const reuse = large && saved?.key === wantKey
  const [busy, setBusy] = useState(false)
  const [latencyMs, setLatencyMs] = useState<number | null>(null)
  const [requests, setRequests] = useState(0)
  // The key whose rest timer has fired, and when: a request for it may start.
  const rested = useRef<{ key: string | null; at: number }>({ key: null, at: 0 })
  const inFlight = useRef<Request | null>(null)
  const want = useRef<{ key: string | null; atMs: number; op?: string; tools: number; large: boolean }>({ key: null, atMs: 0, tools: 0, large: false })
  want.current = { key: wantKey, atMs, op: headOpId, tools: toolRevision, large }

  const start = useCallback(() => {
    const target = want.current
    if (!target.key || inFlight.current) return
    const next = { large: target.large, key: target.key, atMs: target.atMs, url: `${frameUrl(target.atMs, target.op, true)}&t=${target.tools}`, startedAt: performance.now() }
    inFlight.current = next
    setRequest(next)
  }, [])

  // A new position, edit or mode: drop the old picture at once, then wait for rest.
  useEffect(() => {
    inFlight.current = null
    setShownKey(null)
    setFailed(null)
    setBusy(false)
    if (!wantKey) return undefined
    if (want.current.large && opening.current?.key === wantKey) {
      setRequest(opening.current)
      setShownKey(wantKey)
      setLatencyMs(0)
      return
    }
    const rest = window.setTimeout(() => {
      rested.current = { key: wantKey, at: performance.now() }
      start()
    }, COMPOSED_REST_MS)
    const mark = window.setTimeout(() => setBusy(true), COMPOSED_REST_MS + BUSY_MARK_MS)
    return () => {
      window.clearTimeout(rest)
      window.clearTimeout(mark)
    }
  }, [wantKey, start])

  const settle = (done: Request, ok: boolean, failure?: PreviewFrameFailure) => {
    if (inFlight.current?.key !== done.key && done.key !== want.current.key) return
    inFlight.current = null
    if (done.key === want.current.key) {
      setBusy(false)
      if (ok) {
        setFailed(null)
        if (done.large && done.atMs === 0) opening.current = done
        setShownKey(done.key)
        const restAt = rested.current.key === done.key ? rested.current.at : done.startedAt
        setLatencyMs(Math.round(performance.now() - restAt))
      } else {
        const reason = humanFailureMessage(failure?.error, 'The exact picture could not be loaded.')
        console.warn('[cut] exact preview frame failed', failure)
        setFailed({ key: done.key, reason })
      }
    } else if (want.current.key && rested.current.key === want.current.key) {
      // The playhead moved on and came to rest while this one rendered: now
      // ask for the latest position (never more than one request at a time).
      start()
    }
  }

  const visible = !!wantKey && (reuse || shownKey === wantKey)
  // The endpoint has no live deck. The stage key fences project changes.
  // Remember only the image that actually painted on the previous seek,
  // never an unfinished request or an image from an earlier seek.
  const last = useRef<{ picture: Request; seek: number; duration: number } | null>(null)
  const prior = last.current
  const startingPicture = playCover && prior && prior.seek === seekRevision && prior.duration === durationMs
    && prior.picture.key === keyOf(prior.picture.atMs, headOpId, toolRevision) ? prior.picture : null
  // The overlay decoder may already show its video while the base deck is
  // seeking. Keep the last complete picture eligible from the first commit,
  // before the deck reports its new visibility in a layout effect.
  const rewind = seekCover === 'rewind' && playheadMs === 0 && usesPausedBaseCanvas()
  const cover = (rewind || seekCover === 'layers') && enabled && !visible && failed?.key !== wantKey
  const previous = (pendingEnd || cover) && prior && prior.seek + 1 === seekRevision && prior.duration === durationMs
    && prior.picture.key === keyOf(prior.picture.atMs, headOpId, toolRevision) ? prior.picture : null
  useLayoutEffect(() => {
    if (previous || startingPicture) return
    const picture = reuse ? saved : request
    last.current = visible && enabled && picture?.key === wantKey && seekRevision !== undefined
      ? { picture, seek: seekRevision, duration: durationMs } : null
  })
  // Keep the active element first for the copy into the playback still.
  // The live deck can still report the old slot on the first commit.
  // Show the labelled picture only while neither new surface is ready.
  const placeholder = startingPicture ?? (pendingEnd || holdUntilLive ? previous : null)
  const posters = pendingEnd && placeholder ? [placeholder] : reuse ? [saved] : [request, placeholder ?? previous ?? saved]
  const distinct = posters.filter((item, index) => item && posters.indexOf(item) === index)
  useLayoutEffect(() => { onShownChange?.(visible) }, [visible, onShownChange])
  const failedHere = failed && failed.key === wantKey ? failed.reason : null
  const waitingForLayers = cover && seekCover === 'layers' && holdUntilLive
  const state: ComposedFrameState = placeholder || waitingForLayers ? 'pending' : !wantKey ? 'off' : visible ? 'shown' : failedHere ? 'failed'
    : inFlight.current?.key === wantKey ? 'pending' : 'waiting'
  return (
    <div
      className="pv-composed-frame"
      data-cut-frame-visible={visible || undefined}
      style={placeholder ? { background: 'var(--media-well)' } : undefined}
      data-cut-composed-frame-state={state}
      data-cut-composed-frame-at={wantKey || placeholder ? atMs : undefined}
      data-cut-composed-frame-error={failedHere?.slice(0, FRAME_DETAIL_LIMIT)}
      data-cut-composed-frame-latency={latencyMs ?? undefined}
      data-cut-composed-frame-requests={requests}
    >
      {distinct.map(request => request && (
        <PreviewPoster
          // A new element per request: asking again for the same position and
          // edit gives the same URL, and an <img> whose src does not change
          // never fires load again (it stayed "pending" for ever).
          key={request.startedAt}
          src={request.url}
          alt=""
          data-cut-poster
          composed
          abortable={request.large && request.atMs > 0}
          active={request.key === wantKey}
          className={request === placeholder && request !== startingPicture ? 'pv-stale' : undefined}
          style={request === startingPicture ? { opacity: 1 }
            : request === placeholder ? undefined : { opacity: visible && request.key === wantKey ? 1 : 0 }}
          onRequest={() => setRequests(n => n + 1)}
          onLoad={() => settle(request, true)}
          onError={(failure) => settle(request, false, failure)}
          onBusy={() => { if (request.key === want.current.key) { setFailed(null); setBusy(true); inFlight.current = request } }}
        />
      ))}
      {(busy || waitingForLayers || (cover && placeholder)) && state === 'pending' && (
        <div className="pv-composed-feedback">
          <Loading size="sm" label={rewind && placeholder ? "Loading first frame…" : "Loading exact frame…"} slowLabel="Still loading exact frame…" data-cut-spinner />
        </div>
      )}
      {failedHere && (
        <div className="pv-composed-feedback pv-composed-frame-error ds-focusable ds-focusable--inset" role="status" tabIndex={0} data-cut-composed-frame-failure>
          <Notice tone="error" form="compact" live="off">{frameFailureSentence(failedHere)}</Notice>
        </div>
      )}
    </div>
  )
}
