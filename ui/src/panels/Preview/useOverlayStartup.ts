import { useCallback, useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type RefObject } from 'react'
import type { OverlayLayer } from './composite'
import { liveOverlayVideoSource } from './composite'
import { canPlayPreviewVideo } from './model'
import { mountPausedBaseFrame, paintPausedBaseCanvas } from './pausedBaseFrame'
import { usesPausedBaseCanvas } from './pausedBaseFrame'
import { liveOverlayTargetS, MEDIA_START_IN_PLACE_MS } from './playbackClock'

// An opaque proxy keeps painting under its startup copy on WebKitGTK.
// Revealing it after startup does not require the decoder to repaint.
const STARTUP_MS = 1200
const MAX_SAMPLE_AGE_MS = 90

/** Only GTK's playable QTRLE title needs a copy during Composed to Live. */
export function canCoverTitleStartup(layer: OverlayLayer, rate: number, nativePlatform = navigator.platform): boolean {
  return usesPausedBaseCanvas() && nativePlatform.startsWith('Linux') && typeof createImageBitmap === 'function'
    && !!layer.isQtrleTitle && canPlayPreviewVideo(rate, layer.reverse, layer.freezeAtMs)
    && !!liveOverlayVideoSource(layer, nativePlatform, null)
}

/** Hold a complete Composed frame only during the short title startup window. */
export function useTitleStartupCover(rate: number) {
  const [copies, setCopies] = useState<ReadonlySet<string>>(() => new Set())
  const [eligible, setEligible] = useState(true)
  const onCopyShown = useCallback((clipId: string, shown: boolean) => setCopies(current => {
    if (current.has(clipId) === shown) return current
    const next = new Set(current)
    if (shown) next.add(clipId)
    else next.delete(clipId)
    return next
  }), [])
  useEffect(() => {
    if (rate === 0) { setEligible(true); setCopies(new Set()); return }
    const timer = window.setTimeout(() => setEligible(false), MEDIA_START_IN_PLACE_MS)
    return () => window.clearTimeout(timer)
  }, [rate])
  return { copies, eligible, onCopyShown }
}

export function useLiveOverlayDrawn(stageScope: string) {
  const [drawn, setDrawn] = useState<ReadonlySet<string>>(() => new Set())
  useEffect(() => { setDrawn(new Set()) }, [stageScope])
  const onDrawn = useCallback((clipId: string, value: boolean) => setDrawn(current => {
    if (current.has(clipId) === value) return current
    const next = new Set(current)
    if (value) next.add(clipId)
    else next.delete(clipId)
    return next
  }), [])
  return { drawn, onDrawn }
}

// Transparent QTRLE can leave the probe pixel untouched on WebKitGTK.
// A successful bitmap can also be a completely transparent animation frame.
export function titleBitmapSize(video: HTMLVideoElement) {
  const scale = Math.min(1, 1920 / video.videoWidth, 1080 / video.videoHeight)
  return {
    resizeWidth: Math.max(1, Math.floor(video.videoWidth * scale)),
    resizeHeight: Math.max(1, Math.floor(video.videoHeight * scale)),
  }
}

export function useOverlayStartup(
  ref: RefObject<HTMLVideoElement | null>, enabled: boolean, layer: OverlayLayer,
  targetS: number, pausedSample: boolean, revision?: string, livePlayheadMs?: () => number,
) {
  const canvas = useRef<HTMLCanvasElement>(null)
  const [shown, setShown] = useState(false)
  const [moving, setMoving] = useState(false)
  const prepareResync = useRef<(() => void) | null>(null)
  const target = useEffectEvent(() => layer.isQtrleTitle && livePlayheadMs
    ? liveOverlayTargetS(layer, livePlayheadMs()) ?? targetS : targetS)
  const canResume = useEffectEvent(() => pausedSample)
  const { clipId, src, startMs, srcInMs, srcOutMs, speed, isQtrleTitle } = layer

  useLayoutEffect(() => {
    const video = ref.current
    const front = canvas.current
    if (!enabled || !video || !front) return
    const context = front.getContext('2d')
    if (!context) return
    // The readability probe writes sentinel pixels even on a missed draw.
    const scratch = isQtrleTitle ? null : document.createElement('canvas')
    const start = performance.now()
    // A title cannot paint twice without doubling its alpha. Revealing
    // the hidden native surface costs GTK a paint, so keep sampling the
    // title until this placement ends or the decoder stops delivering.
    const deadline = isQtrleTitle ? Infinity : start + STARTUP_MS
    let frame = 0
    let sampledAt = -Infinity
    let sampledTime = -Infinity
    let source = ''
    let generation = 0
    let pending = false
    let correcting = false
    let enteringPlay = false
    // Keep the exact, already painted paused sample on the same surface
    // through Play. The decoder may not deliver a moving sample until a
    // later paint, even if its playing event has already fired.
    if (canResume() && front.width > 0 && front.height > 0 && video.paused && !video.seeking && !video.error && video.readyState >= 2
      && video.currentSrc === video.src && video.src && Math.abs(video.currentTime - target()) <= 0.02) {
      sampledTime = video.currentTime
      sampledAt = start
      source = video.src
      enteringPlay = !!isQtrleTitle
      setShown(true)
    }
    const inPlace = (time: number) => time * 1000 >= srcInMs && time * 1000 < srcOutMs
      && Math.abs(target() - time) * 1000 <= MEDIA_START_IN_PLACE_MS * Math.max(1, speed)
    // Only the decoder's own small drift correction can bridge a seek.
    // Invalidate pending reads immediately, but retain the already painted
    // sample until its replacement arrives, even on a small rewind.
    if (isQtrleTitle) prepareResync.current = () => {
      generation++
      correcting = !!source && inPlace(sampledTime)
    }
    const clear = (event?: Event) => {
      generation++
      if ((correcting || enteringPlay && source && inPlace(sampledTime)
        && performance.now() - sampledAt < MEDIA_START_IN_PLACE_MS) && event?.type === 'seeking') return
      correcting = false
      enteringPlay = false
      setMoving(false)
      if (source) setShown(false)
      source = ''
      sampledTime = sampledAt = -Infinity
    }
    const events = ['seeking', 'emptied', 'error']
    if (!isQtrleTitle) events.push('ended')
    const stop = () => {
      for (const event of events) video.removeEventListener(event, clear)
      prepareResync.current = null
      cancelAnimationFrame(frame)
      clear()
      if (scratch) scratch.width = scratch.height = 0
    }
    const valid = (time: number) => (!video.seeking || enteringPlay) && video.currentSrc === video.src && (!source || source === video.src)
      && (correcting || time >= sampledTime || enteringPlay && performance.now() - sampledAt < MEDIA_START_IN_PLACE_MS
        && inPlace(sampledTime)) && (inPlace(time) || enteringPlay && time < sampledTime && inPlace(sampledTime))
    const present = (image: HTMLCanvasElement | ImageBitmap, time: number, now: number) => {
      if (front.width !== image.width) front.width = image.width
      if (front.height !== image.height) front.height = image.height
      context.globalCompositeOperation = 'copy'
      context.drawImage(image, 0, 0)
      correcting = false
      enteringPlay = false
      if (isQtrleTitle) setMoving(true)
      sampledTime = time
      sampledAt = now
      if (!source) {
        source = video.src
        setShown(true)
      }
    }
    // Never queue a backlog of bitmaps. A late read can outlive a seek,
    // a source change, or even the canvas returning to paused use.
    const readTitle = async (time: number, now: number) => {
      const current = generation
      const url = video.src
      let bitmap: ImageBitmap | undefined
      pending = true
      try {
        bitmap = await createImageBitmap(video, titleBitmapSize(video))
        const arrived = performance.now()
        if (current !== generation || video.src !== url || video.paused || video.seeking || video.ended || video.error
          || video.readyState < 2 || video.currentTime < time || !valid(time) || !valid(video.currentTime)
          || time < sampledTime || arrived >= deadline || arrived - now >= MAX_SAMPLE_AGE_MS) return
        present(bitmap, time, now)
      } catch {
        // Retry on a later tick, with the same expiry as a missed proxy sample.
      } finally {
        pending = false
        bitmap?.close()
      }
    }
    // requestVideoFrameCallback can be present without firing on WebKitGTK.
    const tick = (now: number) => {
      if (now >= deadline || video.error) { stop(); return }
      const time = video.currentTime
      // GTK can jump to the out point before publishing the last samples.
      // Judge the visible bitmap by its age and alignment with playback,
      // not the size of that jump. A decoder that stopped short still
      // needs a sample near the out point.
      const reachedOut = time * 1000 >= srcOutMs
      const endedNearOut = video.ended && srcOutMs - sampledTime * 1000 <= MEDIA_START_IN_PLACE_MS
      if (isQtrleTitle && source && (reachedOut || endedNearOut) && time >= sampledTime
        && now - sampledAt < MEDIA_START_IN_PLACE_MS && valid(sampledTime)) {
        frame = requestAnimationFrame(tick)
        return
      }
      if (video.ended) { stop(); return }
      frame = requestAnimationFrame(tick)
      if (correcting) {
        if (source !== video.src || source !== video.currentSrc || !inPlace(sampledTime)
          || now - sampledAt >= MEDIA_START_IN_PLACE_MS) clear()
        else if (video.seeking) return
      }
      if (enteringPlay && (source !== video.src || source !== video.currentSrc || !inPlace(sampledTime)
        || now - sampledAt >= MEDIA_START_IN_PLACE_MS)) clear()
      if (enteringPlay && video.seeking) return
      if (!valid(time)) { clear(); return }
      if (!video.paused && video.readyState >= 2 && time !== sampledTime) {
        if (!scratch) {
          if (!pending) void readTitle(time, now)
        } else if (paintPausedBaseCanvas(scratch, video)) {
          present(scratch, time, now)
          return
        }
      }
      // Bitmap reads are asynchronous. Allow a missed title read only
      // within the same in-place window checked against the playhead.
      if (source && now - sampledAt >= (isQtrleTitle ? MEDIA_START_IN_PLACE_MS : MAX_SAMPLE_AGE_MS)) {
        // Fall back to native until a fresh sample advances the clock.
        setShown(false)
        source = ''
      }
    }
    for (const event of events) video.addEventListener(event, clear)
    frame = requestAnimationFrame(tick)
    return stop
  }, [enabled, ref, revision, clipId, src, startMs, srcInMs, srcOutMs, speed, isQtrleTitle])

  // Keep the shared canvas intact while paused or entering playback.
  useLayoutEffect(() => {
    const front = canvas.current
    if (enabled && front && !shown && !canResume()) front.width = front.height = 0
  }, [enabled, shown])

  return { canvas, prepareResync, shown: enabled && shown, moving: enabled && moving }
}

// WebKitGTK can leave the destination untouched under transparent QTRLE
// pixels, so a first-pixel sentinel cannot distinguish a title from a no-op.
// Request an actual bitmap instead. Even a completely clear title is valid.
export function mountPausedTitle(
  video: HTMLVideoElement, canvas: HTMLCanvasElement, targetS: number, report: (shown: boolean) => void,
  refresh: boolean,
) {
  let revision = 0
  // Use the deck's bounded warm-up and return precisely to zero after it.
  const start = () => mountPausedBaseFrame(video, targetS * 1000, targetS === 0 ? 2 : 1000 / 30, ready => {
    const current = ++revision
    if (!ready) { report(false); return }
    const src = video.currentSrc
    const { resizeWidth, resizeHeight } = titleBitmapSize(video)
    void createImageBitmap(video, { resizeWidth, resizeHeight }).then(bitmap => {
      try {
        if (revision !== current || !canvas.isConnected || video.seeking || video.error
          || video.currentSrc !== src || video.src !== src || !video.paused || video.readyState < 2) return
        canvas.width = resizeWidth
        canvas.height = resizeHeight
        const context = canvas.getContext('2d')
        if (!context) return
        context.drawImage(bitmap, 0, 0, resizeWidth, resizeHeight)
        report(true)
      } finally { bitmap.close() }
    }).catch(() => { if (revision === current) report(false) })
  })
  let stop: (() => void) | undefined
  let wait = 0
  const landed = () => {
    video.removeEventListener('seeked', landed)
    window.clearTimeout(wait)
    stop = start()
  }
  // GTK can retain a transparent sample across Composed -> Live at the same
  // playhead. Complete an earlier seek before asking for the title frame.
  if (refresh && targetS > 0 && video.paused && !video.seeking && video.readyState >= 2) {
    video.addEventListener('seeked', landed)
    wait = window.setTimeout(landed, 1200)
    try { video.currentTime = Math.max(0, targetS - 0.1) } catch { landed() }
  } else stop = start()
  return () => { revision++; video.removeEventListener('seeked', landed); window.clearTimeout(wait); stop?.(); report(false) }
}
