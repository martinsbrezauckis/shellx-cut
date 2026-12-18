// The browser decodes all frames. Large Linux originals also need a cancellable request.
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from 'react'
import { usesPausedBaseCanvas } from './pausedBaseFrame'
import type { CutError } from '../../lib/client'
import type { DoctorReport } from '../../lib/doctor'
import { editorMedia } from '../../lib/editorMedia'
import { useEditorMediaUrl } from '../../lib/useEditorMediaUrl'

export interface PreviewFrameFailure { url: string; status: number | null; error: CutError }
export const FRAME_RECOVERY_MS = 3000
export const FRAME_DETAIL_LIMIT = 2000
export const frameBusyDelay = (attempt: number) => Math.min(400 * 2 ** Math.min(attempt, 3), FRAME_RECOVERY_MS)
export const isFrameBusy = (error: Pick<CutError, 'code' | 'message'>, status?: number | null) =>
  error.code.toLowerCase() === 'guardrail' && (status === 429 || /frame preview capacity is busy/i.test(error.message))

/** Only video-tool changes invalidate a frame; unrelated doctor progress does not. */
export function usePreviewToolRevision(doctor: DoctorReport | null): number {
  const identity = JSON.stringify(['ffmpeg', 'ffprobe'].map(id => {
    const card = doctor?.cards.find(card => card.id === id)
    return [id, card?.status, card?.source, card?.version, card?.details?.resolved, card?.details?.runnable]
  }))
  const current = useRef({ identity, revision: 0 })
  if (current.current.identity !== identity) current.current = { identity, revision: current.current.revision + 1 }
  return current.current.revision
}

const record = (value: unknown): Record<string, unknown> =>
  value !== null && typeof value === 'object' ? value as Record<string, unknown> : {}
const words = (value: unknown): string => typeof value === 'string' ? value.slice(0, FRAME_DETAIL_LIMIT) : ''
async function refusalText(response: Response): Promise<string> {
  const reader = response.body?.getReader()
  if (!reader) return ''
  const decoder = new TextDecoder()
  const limit = FRAME_DETAIL_LIMIT * 8 // Parse ordinary structured refusals; bound oversized bodies.
  let body = ''
  try {
    while (body.length < limit) {
      const { value, done } = await reader.read()
      if (done) { body += decoder.decode().slice(0, limit - body.length); break }
      const remaining = limit - body.length
      body += decoder.decode(value.subarray(0, remaining * 4), { stream: true }).slice(0, remaining)
    }
  } finally { void reader.cancel().catch(() => {}) }
  return body
}
async function refusal(response: Response, url: string): Promise<PreviewFrameFailure> {
  const body = await refusalText(response)
  let parsed: unknown
  try { parsed = JSON.parse(body) } catch { /* An HTTP failure may have a plain-text body. */ }
  const error = record(record(parsed).error)
  return { url, status: response.status, error: {
    code: words(error.code) || 'frame_request_failed',
    message: words(error.message) || 'The preview request could not be completed.',
    cause: words(error.cause) || words(body) || 'The server returned no explanation.',
    suggested_action: words(error.suggested_action) || 'Try again shortly. If the problem continues, reopen the project.',
  } }
}

interface PosterProps {
  src: string; alt: string; className?: string; style?: CSSProperties; composed?: boolean; active?: boolean
  abortable?: boolean
  decodeBeforeLoad?: boolean
  onLoad: () => void; onError: (failure: PreviewFrameFailure) => void; onBusy?: () => void; onRequest?: () => void
}

// The end poster sits outside the live deck. Keep its element through
// one paused seek back into a stack, even if its image is still loading.
// Its late load cannot settle the new seek. The stage key fences projects.
export function StagePoster({ src, endSrc, seek, duration, waiting, exact, ...props }: Omit<PosterProps, 'src'> & {
  src: string | null; endSrc: string; seek: number; duration: number; waiting: boolean; exact: boolean
}) {
  const endpoint = useRef<{ src: string; seek: number; duration: number } | null>(null)
  const last = endpoint.current
  // The exact image can decode before GTK has painted its new layer.
  // Leave the poster behind it until a complete paint opportunity has passed.
  const [painted, setPainted] = useState<typeof last>(null)
  const keep = !src && last?.src === endSrc && last.seek + 1 === seek && last.duration === duration
    && (waiting || (exact && usesPausedBaseCanvas() && last !== painted))
  useLayoutEffect(() => {
    if (!exact || !keep) return
    let frame = requestAnimationFrame(() => { frame = requestAnimationFrame(() => setPainted(last)) })
    return () => cancelAnimationFrame(frame)
  }, [exact, keep, last])
  useLayoutEffect(() => {
    if (!keep) endpoint.current = src === endSrc && props.decodeBeforeLoad ? { src, seek, duration } : null
  })
  if (!src && !keep) return null
  return <PreviewPoster {...props} src={src ?? endSrc} active={!keep} alt={keep ? '' : props.alt}
    className={keep ? 'pv-stale pv-end-cover' : props.className} />
}

/** Keep the image mounted so the browser paints the previous frame while the next loads. */
export function PreviewPoster({ src, alt, className, style, composed, abortable, decodeBeforeLoad = composed, active = true, ...handlers }: PosterProps) {
  // Retry work belongs to this address, not to the persistent image element.
  const request = useMemo(() => ({ src, timer: null as ReturnType<typeof setTimeout> | null,
    controller: null as AbortController | null, diagnosing: false,
    failures: 0, busyAttempts: 0, undecodable: 0, shownFailure: '',
  }), [src])
  const [image, setImage] = useState<{
    request: typeof request; attempt: number; hidden: boolean; decodedUrl?: string
  }>({ request, attempt: 0, hidden: false })
  const attempt = image.request === request ? image.attempt : 0
  const hidden = image.request === request && image.hidden
  const callbacks = useRef(handlers)
  callbacks.current = handlers
  const alive = useRef(true)
  const activeRef = useRef(active)
  activeRef.current = active
  const url = attempt ? `${src}${src.includes('?') ? '&' : '?'}retry=${attempt}` : src
  // Renew private links while loading. Once the composed bitmap is decoded,
  // keep its src unchanged: a ticket refresh would replace the visible frame
  // and restart its latency measurement even when the playhead never moved.
  const decodedUrl = image.request === request ? image.decodedUrl : undefined
  const ticket = useEditorMediaUrl(decodedUrl || (abortable && !active) ? null : url, message => publish({ url, status: null, error: {
    code: 'frame_connection_failed', message: 'The preview could not reach Cut.',
    cause: message, suggested_action: 'Check that the engine is running, then try again.',
  } }))
  const data = usePendingOriginal(abortable && active && !decodedUrl ? ticket : undefined, () => { void diagnose(url) })
  const mediaUrl = decodedUrl ?? (abortable ? data : ticket)
  // Keep the existing bitmap while the next scoped URL is being acquired.
  // Removing src would clear it before the browser can retain it during load.
  const lastMediaUrl = useRef<string | undefined>(undefined)
  if (mediaUrl) lastMediaUrl.current = mediaUrl
  const wanted = useRef({ request, url })
  wanted.current = { request, url }
  const clearTimer = () => { if (request.timer !== null) clearTimeout(request.timer); request.timer = null }
  useEffect(() => {
    alive.current = true
    return () => { alive.current = false }
  }, [])
  useEffect(() => () => { clearTimer(); request.controller?.abort() }, [request])
  useEffect(() => {
    if (!active) { clearTimer(); request.controller?.abort() }
  }, [active, request])
  useEffect(() => { callbacks.current.onRequest?.() }, [url])
  const current = (address: string) => alive.current && activeRef.current && wanted.current.request === request && wanted.current.url === address
  const schedule = (address: string, delay: number, work: () => void) => {
    clearTimer()
    request.timer = setTimeout(() => { request.timer = null; if (current(address)) work() }, delay)
  }
  const updateImage = (hidden: boolean) => setImage(previous => ({ request,
    attempt: previous.request === request ? previous.attempt : 0, hidden,
    decodedUrl: composed && !hidden ? mediaUrl : decodedUrl,
  }))
  const reload = () => setImage(previous => ({ request,
    attempt: (previous.request === request ? previous.attempt : 0) + 1,
    hidden: previous.request === request && previous.hidden,
  }))
  const publish = (failure: PreviewFrameFailure) => {
    const key = JSON.stringify([failure.status, failure.error])
    if (key !== request.shownFailure) { request.shownFailure = key; callbacks.current.onError(failure) }
    // Quiet recovery while the tile stands: one diagnostic request per try.
    schedule(failure.url, FRAME_RECOVERY_MS, () => { void diagnose(failure.url) })
  }
  const diagnose = async (address: string) => {
    if (!current(address) || request.diagnosing) return
    request.diagnosing = true
    const abort = new AbortController()
    request.controller = abort
    try {
      callbacks.current.onRequest?.()
      const ticket = await editorMedia.mint(address)
      const response = await fetch(ticket.url, { signal: abort.signal, cache: 'no-store', redirect: 'error' })
      if (!current(address)) return
      if (response.ok) {
        void response.body?.cancel().catch(() => {})
        request.busyAttempts = 0
        if (++request.undecodable < 3 || request.shownFailure) {
          schedule(address, request.shownFailure ? FRAME_RECOVERY_MS : 400, reload)
        } else publish({ url: address, status: response.status, error: {
          code: 'frame_decode_failed', message: 'The returned preview image could not be displayed.',
          cause: 'The frame request succeeded, but the browser could not decode its image.',
          suggested_action: 'Try again shortly. If the problem continues, reopen the project.',
        } })
        return
      }
      const failure = await refusal(response, address)
      if (!current(address)) return
      if (isFrameBusy(failure.error, failure.status)) {
        request.shownFailure = ''
        callbacks.current.onBusy?.()
        schedule(address, frameBusyDelay(request.busyAttempts++), () => { void diagnose(address) })
      } else if (request.shownFailure || ++request.failures >= 3) publish(failure)
      else schedule(address, 400, reload)
    } catch (error) {
      if (!abort.signal.aborted && current(address)) {
        const failure = { url: address, status: null, error: {
          code: 'frame_connection_failed', message: 'The preview could not reach Cut.',
          cause: words(error instanceof Error ? error.message : String(error)),
          suggested_action: 'Check that the engine is running, then try again.',
        } }
        if (request.shownFailure || ++request.failures >= 3) publish(failure)
        else schedule(address, 400, reload)
      }
    } finally { request.diagnosing = false }
  }
  return <img src={mediaUrl ?? lastMediaUrl.current} alt={alt} className={className} style={{ ...style, visibility: hidden ? 'hidden' : undefined }}
    data-cut-poster data-cut-composed-frame={composed || undefined} data-cut-frame-active={composed && active || undefined}
    decoding={decodeBeforeLoad ? 'sync' : undefined}
    onLoad={async ({ currentTarget: poster }) => {
      if (!mediaUrl || !current(url)) return
      // Showing the exact frame also covers the live base and releases the
      // playback still. Load alone can precede a drawable bitmap on WebKit.
      if (decodeBeforeLoad && poster.decode) {
        const stillWanted = () => current(url) && poster.isConnected && poster.getAttribute('src') === mediaUrl
        try {
          await poster.decode()
        } catch {
          if (stillWanted()) { updateImage(true); void diagnose(url) }
          return
        }
        if (!stillWanted()) return
      }
      clearTimer(); request.failures = 0; request.busyAttempts = 0; request.undecodable = 0; request.shownFailure = ''
      updateImage(false); callbacks.current.onLoad()
    }}
    onError={() => { if (mediaUrl && current(url)) { updateImage(true); void diagnose(url) } }} />
}

// A detached WebKit image can keep the previous Pause render running
// throughout playback. Abort the pending HTTP request so the engine can
// cancel its worker. Only the small composed JPEG goes through this path.
function usePendingOriginal(ticket: string | undefined, onError: () => void) {
  const [image, setImage] = useState<{ ticket: string; url: string }>()
  const failure = useRef(onError)
  failure.current = onError
  useEffect(() => {
    if (!ticket) return
    const controller = new AbortController()
    const { signal } = controller
    const reader = new FileReader()
    const failed = () => { if (!signal.aborted) failure.current() }
    reader.onerror = failed
    reader.onload = () => {
      if (!signal.aborted && typeof reader.result === 'string') setImage({ ticket, url: reader.result })
    }
    void fetch(ticket, { signal, redirect: 'error', cache: 'no-store' }).then(async response => {
      if (!response.ok) { failed(); return }
      const blob = await response.blob()
      if (!signal.aborted) reader.readAsDataURL(blob)
    }).catch(failed)
    return () => { controller.abort(); reader.abort() }
  }, [ticket])
  return image?.ticket === ticket ? image?.url : undefined
}
