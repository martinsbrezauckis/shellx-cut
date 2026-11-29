import { useCallback, useEffect, useRef, useState } from 'react'
import { frameUrl } from '../../lib/client'
import { previewFrameMs } from './model'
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

interface Request { key: string; atMs: number; url: string; startedAt: number }

const keyOf = (atMs: number, op: string | undefined) => `${atMs}|${op ?? ''}`

/** What the person reads when the exact picture could not be shown: one plain sentence and what to do. The engine's own
 * words (`detail`: a status, an ffmpeg line) stay in the monitor's state for the agent (`ui.state`) and in the log. */
export function frameFailureSentence(detail: string): string {
  if (detail.startsWith('the frame loaded on a second try')) return 'The exact picture was slow to load. Move the playhead to show it.'
  return 'The exact picture for this frame could not be loaded. Showing the playback preview instead; move the playhead to try again.'
}

/** The exact composed frame, drawn ON TOP of the still-mounted live preview
 * while the playhead rests (COMPOSED on, paused). It is removed the moment
 * play, a seek or an edit starts, so it never shows a picture from another
 * position or from before the edit; the live preview underneath stays mounted,
 * so starting play never re-creates media elements. One request at a time; a
 * failure is said on the picture. State is published on the element for
 * ui.state (preview.composed_frame). */
export function ComposedFrameOverlay({
  enabled, playheadMs, headOpId, durationMs, frameMs, toolRevision = 0, onShownChange,
}: {
  enabled: boolean
  playheadMs: number
  headOpId?: string
  durationMs: number
  frameMs: number
  toolRevision?: number
  /** The exact frame is (true) or is not (false) what the person sees now. */
  onShownChange?: (shown: boolean) => void
}) {
  const atMs = previewFrameMs(playheadMs, durationMs, frameMs)
  const wantKey = enabled ? `${keyOf(atMs, headOpId)}|${toolRevision}` : null
  const [request, setRequest] = useState<Request | null>(null)
  const [shownKey, setShownKey] = useState<string | null>(null)
  const [failed, setFailed] = useState<{ key: string; reason: string } | null>(null)
  const [busy, setBusy] = useState(false)
  const [latencyMs, setLatencyMs] = useState<number | null>(null)
  const [requests, setRequests] = useState(0)
  // The key whose rest timer has fired, and when: a request for it may start.
  const rested = useRef<{ key: string | null; at: number }>({ key: null, at: 0 })
  const inFlight = useRef<Request | null>(null)
  const want = useRef<{ key: string | null; atMs: number; op?: string; tools: number }>({ key: null, atMs: 0, tools: 0 })
  want.current = { key: wantKey, atMs, op: headOpId, tools: toolRevision }

  const start = useCallback(() => {
    const target = want.current
    if (!target.key || inFlight.current) return
    const next = { key: target.key, atMs: target.atMs, url: `${frameUrl(target.atMs, target.op, true)}&t=${target.tools}`, startedAt: performance.now() }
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

  const visible = !!wantKey && shownKey === wantKey
  useEffect(() => { onShownChange?.(visible) }, [visible, onShownChange])
  const failedHere = failed && failed.key === wantKey ? failed.reason : null
  const state: ComposedFrameState = !wantKey ? 'off' : visible ? 'shown' : failedHere ? 'failed'
    : inFlight.current?.key === wantKey ? 'pending' : 'waiting'
  return (
    <div
      className="pv-composed-frame"
      data-cut-frame-visible={visible || undefined}
      data-cut-composed-frame-state={state}
      data-cut-composed-frame-at={wantKey ? atMs : undefined}
      data-cut-composed-frame-error={failedHere?.slice(0, FRAME_DETAIL_LIMIT)}
      data-cut-composed-frame-latency={latencyMs ?? undefined}
      data-cut-composed-frame-requests={requests}
    >
      {request && (
        <PreviewPoster
          // A new element per request: asking again for the same position and
          // edit gives the same URL, and an <img> whose src does not change
          // never fires load again (it stayed "pending" for ever).
          key={request.startedAt}
          src={request.url}
          alt=""
          data-cut-poster
          composed
          active={request.key === wantKey}
          style={{ opacity: visible && request.key === wantKey ? 1 : 0 }}
          onRequest={() => setRequests(n => n + 1)}
          onLoad={() => settle(request, true)}
          onError={(failure) => settle(request, false, failure)}
          onBusy={() => { if (request.key === want.current.key) { setFailed(null); setBusy(true); inFlight.current = request } }}
        />
      )}
      {busy && state === 'pending' && <div className="pv-spinner" data-cut-spinner />}
      {failedHere && (
        <div className="pv-chip pv-chip--warn pv-composed-frame-error" role="status" data-cut-composed-frame-failure>
          {frameFailureSentence(failedHere)}
        </div>
      )}
    </div>
  )
}
