import { useCallback, useLayoutEffect, useRef, useState } from 'react'
import { mediaHandleIsRecovering } from '../../lib/privateMediaHandle'
import { cannotDecodeProblem, isDecodeErrorCode, MediaDecodeHealth, NO_VIDEO_PICTURE, type PreviewMediaProblem } from './mediaDecodeHealth'

/** Delay before the one retry of a proxy that failed to decode. */
const RETRY_DELAY_MS = 300
const SEEK_WAIT_MS = 6000
const DIMENSION_GRACE_MS = 1500

export interface DecodeReporter {
  /** A proxy element has data (loadeddata); it counts as decoded only with a picture. */
  onDecoded: (element: HTMLVideoElement, assetId: string, warming?: boolean) => void
  /** A proxy element failed; `assetId` is the clip's asset. */
  onDecodeError: (element: HTMLMediaElement, assetId: string) => void
}

function isCurrent(element: HTMLMediaElement, src: string) {
  return element.isConnected && !!src && element.src === src && (!element.currentSrc || element.currentSrc === src)
}

function hasPicture(element: HTMLMediaElement) {
  return element instanceof HTMLVideoElement && !element.error && element.readyState >= 2
    && element.currentSrc === element.src && element.videoWidth > 0 && element.videoHeight > 0
}

function deliveredFrames(element: HTMLMediaElement) {
  if (!(element instanceof HTMLVideoElement)) return undefined
  try {
    const quality = element.getVideoPlaybackQuality?.()
    return quality && quality.totalVideoFrames - quality.droppedVideoFrames
  } catch {
    return undefined
  }
}

/** Tracks whether the preview's proxy video can be decoded at all on this
 * system (see mediaDecodeHealth.ts) and gives the monitor the problem to show.
 * A first failure is retried once with a reload; a repeat with no proxy ever
 * decoded is reported. Reset when the project changes. */
export function usePreviewDecodeHealth(os: string | null | undefined, projectKey: string | null) {
  const health = useRef(new MediaDecodeHealth())
  const [assetIds, setAssetIds] = useState<string[]>([])
  const pending = useRef(new Map<HTMLMediaElement, () => void>())
  const cancelAll = useCallback(() => {
    for (const cancel of pending.current.values()) cancel()
  }, [])
  useLayoutEffect(() => {
    health.current = new MediaDecodeHealth()
    setAssetIds([])
    return cancelAll
  }, [projectKey, cancelAll])

  const decoded = useCallback(() => {
    cancelAll()
    if (health.current.decoded()) setAssetIds((ids) => (ids.length ? [] : ids))
  }, [cancelAll])
  const judge = useCallback((element: HTMLMediaElement, assetId: string, code: number | typeof NO_VIDEO_PICTURE | undefined, warming = false) => {
    const src = element.src
    if (health.current.hasDecoded || !isDecodeErrorCode(code) || !isCurrent(element, src)) return
    pending.current.get(element)?.()
    const controller = new AbortController()
    const { signal } = controller
    // An incoming standby can stall before the first frame counter update
    // while the front decoder still occupies the pipeline. Give it the same
    // bounded window up front. A real error supersedes the wait immediately.
    const initialGraceMs = warming ? SEEK_WAIT_MS : 0
    let remainingGraceMs = SEEK_WAIT_MS - initialGraceMs
    let lastFrames = code === NO_VIDEO_PICTURE ? deliveredFrames(element) : undefined
    let timer = 0
    const cancel = () => {
      controller.abort()
      window.clearTimeout(timer)
      pending.current.delete(element)
    }
    const check = () => {
      if (signal.aborted) return
      if (!isCurrent(element, src) || mediaHandleIsRecovering(element)) cancel()
      else if (hasPicture(element)) decoded()
    }
    // A second load can supersede this attempt even at the same URL.
    // WebKitGTK can expose dimensions after loadeddata, including during
    // playback. Keep listening after a warning until a picture disproves it.
    for (const event of ['emptied', 'loadstart']) element.addEventListener(event, cancel, { signal })
    for (const event of ['resize', 'canplay', 'playing', 'timeupdate', 'seeked']) element.addEventListener(event, check, { signal })
    pending.current.set(element, cancel)
    // GTK can report HAVE_ENOUGH_DATA with a 0x0 picture mid-seek.
    // Give the landed sample its own delay. A stuck seek belongs to
    // transport recovery and supplies no evidence of a missing decoder.
    const seeking = () => code === NO_VIDEO_PICTURE && element.seeking
    const schedule = () => {
      window.clearTimeout(timer)
      check()
      if (signal.aborted) return
      if (seeking()) {
        element.addEventListener('seeked', schedule, { signal, once: true })
        timer = window.setTimeout(cancel, SEEK_WAIT_MS)
      } else {
        timer = window.setTimeout(decide, RETRY_DELAY_MS + initialGraceMs)
      }
    }
    const decide = () => {
      check()
      if (signal.aborted) return
      if (seeking()) { schedule(); return }
      // Under load GTK can deliver several seconds of frames before
      // reporting dimensions. Only renewed progress earns another wait.
      // Bound the total even if counters keep rising without a picture.
      const frames = lastFrames === undefined ? undefined : deliveredFrames(element)
      if (lastFrames !== undefined && frames !== undefined && frames > lastFrames
        && !element.error && !element.paused && !element.ended && element.readyState >= 2 && element.currentSrc === src
        && remainingGraceMs > 0) {
        remainingGraceMs -= DIMENSION_GRACE_MS
        lastFrames = frames
        timer = window.setTimeout(decide, DIMENSION_GRACE_MS)
        return
      }
      const verdict = health.current.failed(src, code)
      if (verdict === 'cannot_decode') {
        setAssetIds((ids) => (ids.includes(assetId) ? ids : [...ids, assetId]))
        return
      }
      cancel()
      if (verdict === 'retry') element.load()
    }
    schedule()
  }, [decoded])
  const onDecoded = useCallback((element: HTMLVideoElement, assetId: string, warming = false) => {
    if (!isCurrent(element, element.src)) return
    if (hasPicture(element)) decoded()
    else judge(element, assetId, NO_VIDEO_PICTURE, warming)
  }, [decoded, judge])
  const onDecodeError = useCallback((element: HTMLMediaElement, assetId: string) => {
    judge(element, assetId, element.error?.code)
  }, [judge])
  const problem: PreviewMediaProblem | null = assetIds.length ? cannotDecodeProblem(os, assetIds) : null
  const reporter: DecodeReporter = { onDecoded, onDecodeError }
  return { problem, reporter }
}

/** The monitor notice: same card as the FFmpeg setup notice. `ui.state`
 * reads the same fact from these attributes (preview.media_problem). */
export function PreviewDecodeNotice({ problem }: { problem: PreviewMediaProblem }) {
  return (
    <div
      className="pv-setup"
      role="alert"
      data-cut-preview-media-problem={problem.kind}
      data-cut-preview-media-assets={problem.assetIds.join(' ')}
    >
      <div className="pv-setup-copy">
        <strong data-cut-preview-media-problem-title>{problem.title}</strong>
        <span data-cut-preview-media-problem-detail>{problem.detail}</span>
      </div>
    </div>
  )
}
