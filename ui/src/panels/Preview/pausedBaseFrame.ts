import type { ActiveVideo } from './model'

const warmedSources = new WeakMap<HTMLVideoElement, string>()
const PRIME_LIMIT_MS = 240

const PAUSED_FRAME_MAX_WIDTH = 1920
const PAUSED_FRAME_MAX_HEIGHT = 1080

export function usesPausedBaseCanvas(): boolean {
  return document.documentElement.classList.contains('engine-webkit') && /^Linux/.test(navigator.platform)
}

/** A paused WebKitGTK video can have a decoded sample while its native layer
 * stays black. Present a copy of that sample on the ordinary stage instead. */
export function paintPausedBaseCanvas(canvas: HTMLCanvasElement, video: HTMLVideoElement): boolean {
  return paintSample(canvas, video, video.videoWidth, video.videoHeight)
}

export function paintSample(canvas: HTMLCanvasElement, video: HTMLVideoElement | HTMLImageElement,
  videoWidth: number, videoHeight: number, monitor?: HTMLVideoElement): boolean {
  if (!Number.isSafeInteger(videoWidth) || !Number.isSafeInteger(videoHeight) || videoWidth <= 0 || videoHeight <= 0) return false
  const scale = Math.min(1, PAUSED_FRAME_MAX_WIDTH / videoWidth, PAUSED_FRAME_MAX_HEIGHT / videoHeight,
    monitor ? monitor.clientWidth * devicePixelRatio / videoWidth : 1,
    monitor ? monitor.clientHeight * devicePixelRatio / videoHeight : 1)
  if (!scale) return false
  const width = Math.max(1, Math.floor(videoWidth * scale))
  const height = Math.max(1, Math.floor(videoHeight * scale))
  if (canvas.width !== width) canvas.width = width
  if (canvas.height !== height) canvas.height = height
  const context = canvas.getContext('2d', { willReadFrequently: true })
  if (!context) return false

  try {
    // drawImage can silently skip an unavailable sample. Two different
    // probe colors also accept real black and fully transparent video.
    for (const red of [0, 255]) {
      context.globalCompositeOperation = 'source-over'
      // ds-allow: inline-color the decoder probe compares these exact pixel bytes below
      context.fillStyle = `rgb(${red}, 0, 255)`
      context.fillRect(0, 0, 1, 1)
      context.globalCompositeOperation = 'copy'
      context.drawImage(video, 0, 0, width, height)
      const pixel = context.getImageData(0, 0, 1, 1).data
      if (pixel[0] !== red || pixel[1] !== 0 || pixel[2] !== 255 || pixel[3] !== 255) return true
    }
  } catch {
    // A media element without readable data cannot replace the current still.
  }
  return false
}

/** Lives for one plain clip in one uninterrupted forward run. Copy before
 * automatic clock writes only. Never probe into an already visible canvas. */
export function playbackStill(video: HTMLVideoElement, clip: ActiveVideo, canvas: HTMLCanvasElement,
  hold: (held: boolean) => void, settled: boolean, opening?: HTMLImageElement) {
  // A remount while playing (seek, edit, cut) may inherit the previous
  // decoder sample. Wait for the clock to verify this placement first.
  let waiting = !settled
  let src: string | null = null
  const clear = () => {
    if (src !== null) hold(false)
    src = null
  }
  const matches = (element = video) => src !== null && element === video && video.src === src
    && (!video.currentSrc || video.currentSrc === src) && !video.error
  const check = () => { if (!matches(video)) clear() }
  const copy = (sample: HTMLVideoElement | HTMLImageElement, width: number, height: number) => {
    if (src !== null || video.error || (video.currentSrc && video.currentSrc !== video.src)) return
    if (!paintSample(canvas, sample, width, height, video)) return
    canvas.style.filter = ''
    src = video.src
    hold(true)
  }
  if (opening) {
    copy(opening, opening.naturalWidth, opening.naturalHeight)
    if (src !== null) waiting = false
  }
  video.addEventListener('error', clear)
  video.addEventListener('emptied', check)
  video.addEventListener('loadstart', check)
  return {
    capture() {
      check()
      if (waiting || video.seeking || video.readyState < 2 || video.currentSrc !== video.src || !video.played.length
        || video.videoWidth * video.videoHeight <= 4096 * 2160
        || !(video.currentTime * 1000 >= clip.srcInMs && video.currentTime * 1000 < clip.srcOutMs)) return
      copy(video, video.videoWidth, video.videoHeight)
    },
    presented() { waiting = false; clear() },
    waitingForFrame: () => waiting,
    clear, matches,
    dispose() {
      video.removeEventListener('error', clear)
      video.removeEventListener('emptied', check)
      video.removeEventListener('loadstart', check)
    },
  }
}

// The video is already hidden by the time Pause copies its last decoded
// sample. Keep the last playing correction for that exact original only.
// A new play without a correction (including a grade) invalidates it.
const playingFilters = new WeakMap<HTMLVideoElement, { src: string; assetId: string; filter: string }>()
export function rememberPlayingFilter(video: HTMLVideoElement, assetId: string, filter?: string) {
  if (filter && video.src && video.src === video.currentSrc) playingFilters.set(video, { src: video.src, assetId, filter })
  else playingFilters.delete(video)
}

// A large original can still be decoding a playback seek when Pause
// arrives. Restarting it after 1.2 s throws away progress and its picture.
const playbackPauses = new WeakMap<HTMLVideoElement, { settle: () => void; longRetry: boolean }>()
const ORIGINAL_PAUSE_MS = 6000

export function beginPlaybackPause(
  video: HTMLVideoElement, clip: ActiveVideo, canvas: HTMLCanvasElement, hold: (held: boolean) => void, retained = false,
  largeOriginal = false, opaqueAssetId?: string,
): (() => void) | undefined {
  const original = clip.kind === 'source'
  if (!usesPausedBaseCanvas() || clip.speed !== 1 || clip.reverse || clip.freezeAtMs != null || clip.transform
    || video.error) return
  // Preserve the long recovery window for large originals, even when
  // the decoder presents a smaller picture than the probed source.
  const longRetry = original && (retained || largeOriginal || video.videoWidth * video.videoHeight >= 3840 * 2160)
  if (!retained && (video.currentSrc !== video.src || !video.played.length)) return
  // Smaller opaque originals, like proxies, may only copy a ready sample.
  if (!longRetry && (video.seeking || video.readyState < 2
    || (original && (!opaqueAssetId || clip.assetId !== opaqueAssetId)))) return
  const capture = () => {
    if (video.seeking || video.readyState < 2 || video.error || video.currentSrc !== video.src
      || video.currentTime * 1000 < clip.srcInMs || video.currentTime * 1000 >= clip.srcOutMs) return
    if (paintPausedBaseCanvas(canvas, video)) {
      const color = playingFilters.get(video)
      canvas.style.filter = original && color?.src === video.src && color.assetId === clip.assetId ? color.filter : ''
      hold(true)
    } else if (original && !longRetry) canvas.width = canvas.height = 0
  }
  if (!retained) {
    if (video.seeking) video.addEventListener('seeked', capture, { once: true })
    else capture()
  }
  // A retry can outlast the first seek. Keep the labeled picture through
  // that reload until the real frame settles, an error, or cancellation.
  const source = video.src
  const checkSource = () => {
    if (source !== video.src || (video.currentSrc && video.currentSrc !== source)) cancel()
  }
  const detach = () => {
    if (playbackPauses.get(video)?.settle !== settle) return
    video.removeEventListener('loadstart', checkSource)
    video.removeEventListener('emptied', checkSource)
    video.removeEventListener('error', cancel)
    video.removeEventListener('seeked', capture)
    playbackPauses.delete(video)
  }
  const settle = () => {
    detach()
    hold(false)
  }
  const cancel = () => {
    if (playbackPauses.get(video)?.settle !== settle) return
    settle()
    canvas.width = canvas.height = 0
  }
  playbackPauses.set(video, { settle, longRetry })
  if (retained) {
    video.addEventListener('loadstart', checkSource)
    video.addEventListener('emptied', checkSource)
  }
  video.addEventListener('error', cancel)
  // The pending layer owns the canvas. A new proxy may still need its
  // picture after we stop listening to the original decoder.
  return detach
}

/** Keep the stopped decoder on the latest requested frame, including requests
 * made before it had data or while a previous seek was still in flight. */
export function mountPausedBaseFrame(
  video: HTMLVideoElement, atMs: number, frameMs: number, onReady: (ready: boolean) => void, present?: () => boolean,
  kind?: ActiveVideo['kind'],
): () => void {
  const want = Math.max(0, atMs / 1000)
  const tolerance = frameMs / 2000
  const gtk = usesPausedBaseCanvas()
  let paint = 0
  let cancelPrime: (() => void) | undefined
  let retried = false
  let failedPrimeSource: string | null = null
  const target = () => Number.isFinite(video.duration) ? Math.min(want, video.duration) : want
  const hasData = () => !video.seeking && !video.error && video.readyState >= 2 && video.currentSrc === video.src
  const atTarget = (time: number) => Math.abs(video.currentTime - time) <= tolerance

  const reload = () => {
    if (retried) return
    retried = true
    video.load()
  }

  // WebKitGTK can report a completed seek with decoded data while the paused
  // video surface is still black. Advance this source briefly while hidden,
  // then land the stopped seek again on the warmed pipeline.
  const prime = () => {
    const src = video.currentSrc
    const start = video.currentTime
    let pulse = 0
    const cancel = () => {
      window.clearTimeout(limit)
      cancelAnimationFrame(pulse)
      cancelPrime = undefined
      video.pause()
    }
    const finish = (advanced: boolean) => {
      if (cancelPrime !== cancel) return
      const warmed = advanced && video.currentSrc === src && !video.error
      if (warmed) warmedSources.set(video, src)
      else if (retried) failedPrimeSource = src
      cancel()
      // A GTK base decoder can retain the next sample when warm-up
      // stops within half a frame. Seek back once even inside tolerance.
      // Titles use a separate bitmap path and pass no base video kind.
      if (kind && warmed && hasData() && atTarget(target())) {
        try { video.currentTime = target() } catch { /* sync checks readiness below */ }
      }
      if (warmed) sync()
      else reload()
    }
    const advanced = () => video.currentTime > start + 0.002
    const tick = () => {
      if (cancelPrime !== cancel) return
      if (video.currentSrc !== src || video.error) { finish(false); return }
      if (advanced() && !video.seeking && video.currentTime >= target()) {
        finish(true)
        return
      }
      pulse = requestAnimationFrame(tick)
    }
    // A hidden window can stop receiving animation frames while media keeps playing.
    const limit = window.setTimeout(() => finish(advanced()), PRIME_LIMIT_MS)
    cancelPrime = cancel
    video.playbackRate = 1
    void video.play().catch(() => finish(false))
    pulse = requestAnimationFrame(tick)
  }

  const sync = () => {
    if (cancelPrime) return
    cancelAnimationFrame(paint)
    const ready = () => hasData() && video.paused && atTarget(target())
    const needsPrime = gtk && warmedSources.get(video) !== video.currentSrc
    if (!needsPrime && ready()) {
      let attempts = 3
      const publish = () => {
        if (!ready()) return
        if (!present || present()) {
          playbackPauses.get(video)?.settle()
          onReady(true)
        } else if (--attempts > 0) {
          paint = requestAnimationFrame(publish)
        } else {
          onReady(false)
        }
      }
      paint = requestAnimationFrame(publish)
      return
    }
    onReady(false)
    if (!video.paused) video.pause()
    if (!hasData() || (needsPrime && failedPrimeSource === video.currentSrc)) return
    const seekTo = needsPrime ? Math.max(0, target() - Math.max(0.06, frameMs / 500)) : target()
    if (!atTarget(seekTo)) {
      try { video.currentTime = seekTo } catch { /* wait for a seekable resource */ }
    } else if (needsPrime) {
      prime()
    }
  }

  const events = ['loadeddata', 'canplay', 'seeking', 'seeked', 'emptied', 'pause', 'error']
  for (const event of events) video.addEventListener(event, sync)
  // Rewind can arrive during an expensive accurate seek to a previous
  // Pause. Request the opening now, once, while the decoder is still warm.
  // Keep the normal landing checks and single reload if it stays stuck.
  if (gtk && kind === 'source' && atMs === 0 && !playbackPauses.has(video)
    && video.paused && video.seeking && !video.error && video.readyState >= 1
    && video.currentSrc === video.src && video.videoWidth * video.videoHeight > 4096 * 2160
    && video.currentTime > tolerance) {
    try { video.currentTime = 0 } catch { /* sync retries when data arrives */ }
  }
  sync()

  // Retry a stuck initial seek once, while the video is still hidden.
  const retryMs = playbackPauses.get(video)?.longRetry ? ORIGINAL_PAUSE_MS : 1200
  const retry = window.setTimeout(() => { if (video.seeking) reload() }, retryMs)
  return () => {
    for (const event of events) video.removeEventListener(event, sync)
    cancelAnimationFrame(paint)
    window.clearTimeout(retry)
    cancelPrime?.()
  }
}
