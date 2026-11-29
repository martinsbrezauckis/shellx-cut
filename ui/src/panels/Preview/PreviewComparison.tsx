import { useCallback, useEffect, useRef, useState } from 'react'
import { useBlockingOverlay } from '../../components/overlay/useBlockingOverlay'
import { Button } from '../../ds/controls'
import { Icon } from '../../icons'
import { useControl } from '../../lib/availability'
import { callVerb, type Project } from '../../lib/client'
import type { PreviewComparisonResult } from '../../lib/clientResults'
import { timecode } from '../Timeline/layout'
import './previewComparison.css'
import { frameBusyDelay, isFrameBusy } from './PreviewPoster'
import { humanFailureMessage } from '../../lib/userActionFeedback'

interface PreviewComparisonProps {
  project: Project | null
  playheadMs: number
  revision?: string
  onPause: () => void
}

function isComparisonResult(value: unknown): value is PreviewComparisonResult {
  if (!value || typeof value !== 'object') return false
  const result = value as Partial<PreviewComparisonResult>
  return result.schema === 'shellx-cut/preview-comparison/1'
    && typeof result.at_ms === 'number'
    && typeof result.current_revision === 'string'
    && typeof result.prior_revision === 'string'
    && typeof result.compared_operation?.id === 'string'
    && typeof result.compared_operation?.verb === 'string'
    && typeof result.before?.base64 === 'string'
    && typeof result.current?.base64 === 'string'
}

function frameUrl(base64: string): string {
  return `data:image/jpeg;base64,${base64}`
}

/** The playhead position once it has held still (no change for SETTLE_MS), or the latest one after MAX_SETTLE_MS. */
const SETTLE_MS = 120
const MAX_SETTLE_MS = 1500
async function settledPlayhead(ref: { current: number }): Promise<number> {
  const started = performance.now()
  let last = ref.current
  let since = started
  for (;;) {
    await new Promise<void>((resolve) => setTimeout(resolve, 30))
    const now = performance.now()
    if (ref.current !== last) { last = ref.current; since = now }
    if (now - since >= SETTLE_MS || now - started >= MAX_SETTLE_MS) return Math.max(0, Math.round(ref.current))
  }
}

function retryPause(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise(resolve => {
    const cancel = () => { clearTimeout(timer); resolve() }
    const timer = setTimeout(() => { signal.removeEventListener('abort', cancel); resolve() }, ms)
    signal.addEventListener('abort', cancel, { once: true })
    if (signal.aborted) cancel()
  })
}

/** A locked, read-only revision pair. The actual historical replay stays in
 * Cut's server; this UI never mutates the timeline or simulates Undo. */
export default function PreviewComparison({ project, playheadMs, revision, onPause }: PreviewComparisonProps) {
  const [comparison, setComparison] = useState<PreviewComparisonResult | null>(null)
  const [busy, setBusy] = useState(false)
  const [notice, setNotice] = useState<string | null>(null)
  const requestId = useRef(0)
  const abortRef = useRef<AbortController | null>(null)
  const bound = useRef<{ atMs: number; revision: string; project: string | undefined } | null>(null)
  const projectKey = project?.project_identity?.origin_path_sha256 ?? project?.name
  const playheadRef = useRef(playheadMs)
  playheadRef.current = playheadMs
  const close = useCallback(() => {
    requestId.current += 1
    abortRef.current?.abort()
    bound.current = null
    setComparison(null)
    setBusy(false)
  }, [])
  const overlay = useBlockingOverlay<HTMLElement>(close, Boolean(comparison))
  const compare = useControl('preview-compare-trigger', { 'preview.no-edit-to-compare': !!project && !revision })

  const open = useCallback(async () => {
    // The button is greyed without a saved edit (preview.no-edit-to-compare); this is the same fact for any other route.
    if (!project || !revision) return
    abortRef.current?.abort()
    const abort = new AbortController()
    abortRef.current = abort
    bound.current = null
    const request = requestId.current + 1
    requestId.current = request
    onPause()
    setNotice(null)
    setBusy(true)
    // Playback was running: the playhead still takes the last positions of the stopping player. The comparison binds to the position at
    // which it has actually stopped, never to a moving one (otherwise the next position update would close it at once).
    const atMs = await settledPlayhead(playheadRef)
    if (request !== requestId.current) return
    bound.current = { atMs, revision, project: projectKey }
    let busyAttempts = 0
    try {
      while (request === requestId.current && !abort.signal.aborted) {
        try {
          const response = await callVerb('render.compare', { at_ms: atMs, revision }, abort.signal)
          if (request !== requestId.current || abort.signal.aborted) return
          if (!response.ok) {
            if (response.error && isFrameBusy(response.error)) {
              setNotice(null); setBusy(true)
              await retryPause(frameBusyDelay(busyAttempts++), abort.signal)
            } else {
              setNotice(humanFailureMessage(response.error, 'Cut could not prepare this comparison.'))
              return
            }
            continue
          }
          if (!isComparisonResult(response.result)) {
            setNotice('Cut returned an incomplete comparison. Try again after the edit settles.')
            return
          }
          if (response.result.current_revision !== revision || response.result.at_ms !== atMs) {
            setNotice('The edit changed while comparison was loading. Try again.')
            return
          }
          setNotice(null)
          setComparison(response.result)
          return
        } catch {
          if (request !== requestId.current || abort.signal.aborted) return
          setNotice('Cut could not be reached to prepare comparison. Try Compare again.')
          return
        }
      }
    } finally { if (request === requestId.current) setBusy(false) }
  }, [onPause, project, projectKey, revision])

  useEffect(() => () => { abortRef.current?.abort(); requestId.current += 1 }, [])
  useEffect(() => {
    const target = bound.current
    if (target && (target.revision !== revision || target.atMs !== Math.max(0, Math.round(playheadMs)) || target.project !== projectKey)) {
      close()
      setNotice('Comparison closed because the playhead or edit changed.')
    }
  }, [close, playheadMs, projectKey, revision])

  if (!project) return null
  return (
    <>
      <Button
        variant="quiet"
        size="sm"
        className="pv-compare-trigger"
        icon={<Icon name="diff" size={16} />}
        data-cut-action="preview-compare-trigger"
        data-cut-preview-compare-trigger
        data-cut-preview-compare-state={busy ? 'loading' : comparison ? 'open' : notice ? 'refused' : 'idle'}
        aria-haspopup="dialog"
        tooltip="Compare this exact frame with the timeline state before the latest edit"
        busy={busy}
        availability={compare}
        onClick={() => void open()}
      >
        {busy ? 'Comparing' : 'Compare'}
      </Button>
      {notice && !comparison && (
        <p className="pv-compare-notice" data-cut-preview-compare-notice role="status">{notice}</p>
      )}
      {comparison && (
        <section
          ref={overlay.dialogRef}
          className="pv-compare"
          data-cut-preview-comparison
          data-cut-preview-compare-at-ms={comparison.at_ms}
          data-cut-blocking-overlay
          data-cut-overlay-part
          role="dialog"
          aria-modal="true"
          aria-label={`Comparison at ${timecode(comparison.at_ms)}`}
          tabIndex={-1}
          onKeyDown={overlay.onDialogKeyDown}
        >
          <header className="pv-compare__head">
            <div>
              <strong>Compare frame</strong>
              <span>Paused at {timecode(comparison.at_ms)}</span>
            </div>
            <span className="pv-compare__exact">Exact composed frames</span>
            <Button
              size="sm"
              className="pv-compare__close"
              icon={<Icon name="close" size={16} />}
              data-cut-action="close-preview-comparison"
              onClick={close}
            >
              Close
            </Button>
          </header>
          <div className="pv-compare__frames">
            <figure className="pv-compare__frame" data-cut-preview-compare-before>
              <figcaption>
                <strong>Before</strong>
                <span>Before the latest edit</span>
              </figcaption>
              <img src={frameUrl(comparison.before.base64)} alt={`Before the current edit at ${timecode(comparison.at_ms)}`} />
            </figure>
            <figure className="pv-compare__frame" data-cut-preview-compare-current>
              <figcaption>
                <strong>Current</strong>
                <span data-cut-preview-compare-operation={comparison.compared_operation.verb}>Current edit</span>
              </figcaption>
              <img src={frameUrl(comparison.current.base64)} alt={`Current edit at ${timecode(comparison.at_ms)}`} />
            </figure>
          </div>
        </section>
      )}
    </>
  )
}
