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
  const { videoWidth, videoHeight } = video
  if (!Number.isSafeInteger(videoWidth) || !Number.isSafeInteger(videoHeight) || videoWidth <= 0 || videoHeight <= 0) return false
  const scale = Math.min(1, PAUSED_FRAME_MAX_WIDTH / videoWidth, PAUSED_FRAME_MAX_HEIGHT / videoHeight)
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

/** Keep the stopped decoder on the latest requested frame, including requests
 * made before it had data or while a previous seek was still in flight. */
export function mountPausedBaseFrame(
  video: HTMLVideoElement, atMs: number, frameMs: number, onReady: (ready: boolean) => void, present?: () => boolean,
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
  sync()

  // Retry a stuck initial seek once, while the video is still hidden.
  const retry = window.setTimeout(() => { if (video.seeking) reload() }, 1200)
  return () => {
    for (const event of events) video.removeEventListener(event, sync)
    cancelAnimationFrame(paint)
    window.clearTimeout(retry)
    cancelPrime?.()
  }
}
