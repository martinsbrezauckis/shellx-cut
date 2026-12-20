import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type CSSProperties, type RefObject } from 'react'
import { isTauri } from '../../lib/tauri'
import { liveOverlayVideoSource, type OverlayLayer } from './composite'
import type { HiddenElement } from './livePreviewCoverage'
import { paintSample, usesPausedBaseCanvas } from './pausedBaseFrame'
import type { ActiveVideo } from './model'
import { liveOverlayTargetS, MEDIA_START_IN_PLACE_MS, playbackVideoKey } from './playbackClock'
import { proxyForSource, type DeckSlot, type DeckState } from './baseDeckPlan'

// Copy only what the monitor can display. Unlike the stopped-frame check,
// a cut must not wait for a synchronous pixel readback from the GPU.
function drawCutFrame(canvas: HTMLCanvasElement, source: HTMLVideoElement | HTMLCanvasElement, title = false): boolean {
  const videoWidth = source instanceof HTMLCanvasElement ? source.width : source.videoWidth
  const videoHeight = source instanceof HTMLCanvasElement ? source.height : source.videoHeight
  if (!videoWidth || !videoHeight) return false
  const scale = Math.min(1, source.clientWidth * devicePixelRatio / videoWidth, source.clientHeight * devicePixelRatio / videoHeight)
  if (!scale) return false
  canvas.width = Math.max(1, Math.round(videoWidth * scale))
  canvas.height = Math.max(1, Math.round(videoHeight * scale))
  const context = canvas.getContext('2d', { willReadFrequently: title })
  if (!context) return false
  try {
    context.drawImage(source, 0, 0, canvas.width, canvas.height)
    // Commit the transparent surface with its opaque siblings before the
    // native title is released. A fully transparent sample is also valid.
    if (title) context.getImageData(0, 0, 1, 1)
    return true
  } catch {
    // The sample may have become unavailable as the decoder started.
    return false
  }
}

type EndFrameOptions = {
  videoRef: RefObject<HTMLVideoElement | null>
  clip: ActiveVideo | null
  overlays: OverlayLayer[]
  eligible: boolean
  hiddenLive: HiddenElement[]
  rate: number
  playheadMs: number
  durationMs: number
  frameMs: number
  stageScope: string
  seekRevision: number
  posterSrc: string | null
  endSrc: string
  offlineAssetIds: ReadonlySet<string>
  changedAssetIds: ReadonlySet<string>
}

const END_TOLERANCE_MS = 120

// The native Mac and Windows previews skip these movies. Keep its placement and
// asset in the validity checks, but don't wait for an impossible sample.
function omittedMovie(layer: OverlayLayer) {
  return (layer.isQtrleTitle || layer.isQtrleOverlay) && !layer.isImage && isTauri() && !liveOverlayVideoSource(layer, navigator.platform, null)
}

/** Mirror the live layer order, geometry, alpha and grade without keeping the
 * decoders alive. Publish the entire stack together or none of it. */
function copyEndFrame(host: HTMLElement, base: HTMLVideoElement, clip: ActiveVideo,
  overlays: OverlayLayer[], durationMs: number, frameMs: number, remainingMs: number, tailWindowMs: number) {
  if (clip.transform || !host.parentElement) return false
  const videos = host.parentElement.querySelectorAll<HTMLVideoElement>('video[data-cut-overlay-clip]')
  if (videos.length !== overlays.length) return false
  const layers = [base, ...videos]
  const fragment = document.createDocumentFragment()
  const toleranceMs = Math.max(END_TOLERANCE_MS, frameMs * 3)
  let terminal = true
  for (const [i, layer] of [clip, ...overlays].entries()) {
    const video = layers[i]
    if (i && video.dataset.cutOverlayClip !== layer.clipId) return false
    if (layer.startMs + layer.durMs !== durationMs || layer.durMs < frameMs
      || layer.reverse || layer.freezeAtMs != null || layer.speed !== 1) return false
    if (i && omittedMovie(overlays[i - 1])) {
      if (video.src || video.currentSrc) return false
      continue
    }
    const untilEndMs = layer.srcOutMs - video.currentTime * 1000
    if (video.seeking || video.error || video.readyState < 2 || video.currentSrc !== video.src
      || untilEndMs < -toleranceMs || untilEndMs > toleranceMs + remainingMs) return false
    // A copy in sync with the live clock can still be too far from the
    // source end to keep once the clock stops. Check every layer.
    if (untilEndMs > Math.max(toleranceMs, tailWindowMs)) terminal = false
    const canvas = document.createElement('canvas')
    // On GTK the visible title is a checked bitmap. A fresh read from
    // the hidden decoder can silently lose it at EOF, and a transparent
    // title frame cannot be distinguished from an unavailable sample.
    const title = i > 0 && overlays[i - 1].isQtrleTitle
    const startup = title && video.nextElementSibling
    const visible = startup instanceof HTMLCanvasElement && startup.dataset.cutPlayingOverlayFrame === layer.clipId
      && startup.style.display !== 'none' ? startup : video
    const drawn = !overlays.length || title ? drawCutFrame(canvas, visible, title)
      : paintSample(canvas, video, video.videoWidth, video.videoHeight, video)
    if (!drawn) return false
    canvas.className = visible.className
    canvas.style.cssText = visible.style.cssText
    // Proxy copies and inset rings share opacity and geometry on the parent.
    // Copy just that box and the decorative ring, never the hidden decoder.
    const box = video.parentElement
    if (i && box?.classList.contains('pv-overlay')) {
      const group = box.cloneNode(false)
      group.appendChild(canvas)
      const ring = box.querySelector(':scope > span.pv-overlay')
      if (ring) group.appendChild(ring.cloneNode(false))
      fragment.append(group)
    } else fragment.append(canvas)
  }
  host.replaceChildren(fragment)
  return terminal ? 'terminal' : 'live'
}

/** The live deck unmounts at the half-open endpoint. Bridge only a natural
 * stop to the corresponding final poster, never a seek or a mode change. */
export function useEndFrame({
  videoRef, clip, overlays, eligible: supported, hiddenLive, rate, playheadMs, durationMs, frameMs, stageScope, seekRevision,
  posterSrc, endSrc, offlineAssetIds, changedAssetIds,
}: EndFrameOptions) {
  const endFrame = useRef<HTMLDivElement>(null)
  const [last, setLast] = useState<{
    key: string; assets: string[]; clips: string[]; hidden: HiddenElement[]
  } | null>(null)
  const key = JSON.stringify([stageScope, seekRevision, durationMs, endSrc])
  const hiddenMovies = hiddenLive.length > 0 && hiddenLive.every(kind => kind === 'titles' || kind === 'overlays') && overlays.some(omittedMovie)
  const eligible = supported && (!hiddenLive.length || hiddenMovies)
  const liveTail = hiddenMovies || (overlays.length > 0 && usesPausedBaseCanvas())
  const tailWindowMs = liveTail ? MEDIA_START_IN_PLACE_MS : END_TOLERANCE_MS
  const remainingMs = durationMs - playheadMs
  const running = rate === 1 && eligible && !!clip && remainingMs <= tailWindowMs
  const holdingEnd = last?.key === key && last.assets.every(id => !offlineAssetIds.has(id) && !changedAssetIds.has(id))
    && (running ? last.clips[0] === clip.clipId && last.clips.length === overlays.length + 1
      && overlays.every((layer, index) => last.clips[index + 1] === layer.clipId)
      : rate === 0 && playheadMs === durationMs && posterSrc === endSrc)
  const releaseEndFrame = () => setLast(null)
  useLayoutEffect(() => {
    if (last && !holdingEnd) releaseEndFrame()
  }, [last, holdingEnd])

  // WebKit can withdraw the native surfaces before dispatching ended. Publish
  // a complete copy on each final clock update, refreshing it through EOF.
  // Never reuse a previous placement or carry a stalled sample into a stop.
  const prepared = useRef<{ key: string; stack: string; at: number; terminal: boolean } | null>(null)
  const captureEndFrame = useEffectEvent((remaining = 0) => {
    const host = endFrame.current
    const base = videoRef.current
    if (!eligible || !host || !base || !clip) return
    const layers = [clip, ...overlays]
    const stack = JSON.stringify(layers.map(layer => [layer.clipId, layer.assetId, layer.src, layer.startMs, layer.srcOutMs]))
    const copy = copyEndFrame(host, base, clip, overlays, durationMs, frameMs, remaining, tailWindowMs)
    if (copy) {
      prepared.current = { key, stack, at: performance.now(), terminal: copy === 'terminal' }
      if (!holdingEnd || last.hidden.length !== hiddenLive.length) {
        setLast({ key, hidden: hiddenLive,
          assets: layers.map(layer => layer.assetId), clips: layers.map(layer => layer.clipId) })
      }
    } else {
      // GTK can withdraw the decoder for the rest of the tail. Keep the
      // already painted stack for that same bounded window. A failed
      // refresh must neither extend its lifetime nor blank it at stop.
      const prior = prepared.current
      if (!prior || prior.key !== key || prior.stack !== stack || !host.childElementCount
        || (!remaining && !prior.terminal) || performance.now() - prior.at > tailWindowMs) releaseEndFrame()
    }
  })
  useLayoutEffect(() => {
    if (!running) { prepared.current = null; return }
    if (liveTail) captureEndFrame(remainingMs)
  }, [running, remainingMs, liveTail, key])

  // GTK can drop an overlay as its decoder reaches EOF just before the
  // timeline clock. Only bridge an actual decoder ending in the final window.
  useLayoutEffect(() => {
    const stage = endFrame.current?.parentElement
    if (!running || !stage || !liveTail) return
    const ended = (event: Event) => {
      if (event.target instanceof HTMLVideoElement && event.target.dataset.cutOverlayClip) captureEndFrame(remainingMs)
    }
    stage.addEventListener('ended', ended, true)
    return () => stage.removeEventListener('ended', ended, true)
  }, [running, remainingMs, liveTail, key])
  return { endFrame, captureEndFrame, holdingEnd, heldHidden: holdingEnd ? last.hidden : [], releaseEndFrame }
}

/** Keep a playing original on its own clock while the other element loads
 * and seeks the new proxy. Never hold an old edit, seek or project. */
export function usePlayingProxy(active: ActiveVideo | null, scope: string, rate: number, seek: number) {
  const prior = useRef<{ video: ActiveVideo; scope: string; seek: number } | null>(null)
  const [ready, setReady] = useState<ActiveVideo | null>(null)
  const previous = prior.current
  const source = previous?.video
  const waiting = active && previous && source && previous.scope === scope && previous.seek === seek
    && rate === 1 && proxyForSource(source, active)
    && !active.reverse && active.freezeAtMs == null && active.speed === 1
    && playbackVideoKey(ready) !== playbackVideoKey(active)
  const video = waiting && source ? { ...active, src: source.src, kind: source.kind } : active
  useLayoutEffect(() => {
    prior.current = video?.kind === 'source' && rate === 1 && !video.reverse && video.freezeAtMs == null
      ? { video, scope, seek } : null
    if (ready && !waiting) setReady(null)
  })
  const onReady = (proxy: ActiveVideo, element: HTMLVideoElement, liveMs: number) => {
    if (!active || !waiting || playbackVideoKey(active) !== playbackVideoKey(proxy)) return
    // Read the same clock that will start the front element. The last
    // published playhead can be several hundred milliseconds behind.
    const target = liveOverlayTargetS(active, liveMs)
    if (target === null) return
    const lag = target - element.currentTime
    if (lag < 0 || lag * 1000 > MEDIA_START_IN_PLACE_MS / 2) return target
    // A verified decoded sample can start a hidden seek before GTK
    // publishes dimensions. Never promote that decoder until both agree.
    if (!element.videoWidth || !element.videoHeight) return
    setReady(active)
  }
  return { video, preparing: waiting ? active : null, onReady }
}

// A held 8K picture is already covering a recovery seek. Avoid starting
// more expensive seeks on that decoder while its proxy warms. The session
// clock keeps running. Resume recovery if the standby never produces data.
export function useProxyPriority(preparing: ActiveVideo | null, playingStill: boolean) {
  const key = playbackVideoKey(preparing)
  const [expired, setExpired] = useState(false)
  useEffect(() => {
    setExpired(false)
    if (!key) return
    const timeout = window.setTimeout(() => setExpired(true), 5000)
    return () => window.clearTimeout(timeout)
  }, [key])
  return !!key && playingStill && !expired
}

export function useProxyReady(
  ref: RefObject<HTMLVideoElement | null>, slot: DeckSlot | null, shouldPark: boolean,
  onProxyReady?: (video: ActiveVideo, element: HTMLVideoElement) => number | undefined,
) {
  const preparing = !!onProxyReady
  const align = useEffectEvent((video: ActiveVideo, element: HTMLVideoElement) => onProxyReady?.(video, element))
  useEffect(() => {
    const v = ref.current
    if (!v || !slot || !shouldPark || !preparing || slot.video.kind !== 'proxy') return
    // GTK can report canplay with a zero-size surface. Warm it while
    // hidden. Only the decode health check should retry a failed load.
    let alignedSrc = ''
    let frame = 0
    let sample: number | undefined
    const seek = (target: number) => {
      try { v.currentTime = target; alignedSrc = v.currentSrc } catch { /* wait for canplay */ }
    }
    const normalSpeed = () => { if (v.playbackRate !== 1) v.playbackRate = 1 }
    const check = () => {
      cancelAnimationFrame(frame)
      if (!v.currentSrc || v.currentSrc !== v.src || v.seeking || v.error || v.ended || v.readyState < 2) return
      if (v.videoWidth > 0 && v.videoHeight > 0) {
        const target = align(slot.video, v)
        if (target === undefined) { normalSpeed(); return }
        // A slow seek may take longer than the entire handoff tolerance.
        // Seek once, then let only the hidden, muted decoder catch up.
        if (alignedSrc !== v.currentSrc && target > v.currentTime) {
          seek(target)
          return
        }
        frame = requestAnimationFrame(check)
        if (target < v.currentTime) {
          if (!v.paused) v.pause()
          return
        }
        if (v.playbackRate !== 1.5) v.playbackRate = 1.5
      }
      // A video-frame callback can expose the first real picture while
      // videoWidth and videoHeight still read 0. Align the muted standby
      // now so a late resize doesn't put a long seek on the Pause click.
      if (!v.videoWidth && !v.videoHeight && !alignedSrc && sample === undefined && v.requestVideoFrameCallback) {
        const src = v.currentSrc
        sample = v.requestVideoFrameCallback((_, metadata) => {
          sample = undefined
          if (!metadata.width || !metadata.height || v.seeking || v.error || v.ended || v.readyState < 2
            || alignedSrc || v.src !== src || v.currentSrc !== src || v.videoWidth || v.videoHeight) return
          const target = align(slot.video, v)
          if (target !== undefined && target > v.currentTime) seek(target)
        })
      }
      if (v.paused) void v.play().catch(() => { /* wait for a picture */ })
    }
    const events = ['resize', 'seeked', 'loadeddata', 'canplay', 'timeupdate']
    for (const event of events) v.addEventListener(event, check)
    check()
    return () => {
      cancelAnimationFrame(frame)
      if (sample !== undefined) v.cancelVideoFrameCallback(sample)
      normalSpeed()
      for (const event of events) v.removeEventListener(event, check)
    }
  }, [ref, slot, shouldPark, preparing])
}

export function useCutFrame(
  live: DeckState | null,
  elements: RefObject<[HTMLVideoElement | null, HTMLVideoElement | null]>,
  frameMs: number,
  opacity: CSSProperties['opacity'] = 1,
) {
  // Chromium can leave a newly visible video layer unpainted for one
  // compositor frame even though its parked decoder already has the sample.
  // Put that incoming sample beneath the video for the first paint. Never
  // carry the outgoing picture across a gap, seek or stopped-frame handoff.
  const cutFrame = useRef<HTMLCanvasElement | null>(null)
  const previousLive = useRef<DeckState | null>(null)
  useLayoutEffect(() => {
    const previous = previousLive.current
    previousLive.current = live
    if (!live || live.front === null || !previous || previous.front === null || previous.front === live.front) return
    const outgoing = previous.slots[previous.front]?.video
    const incoming = live.slots[live.front]
    const video = elements.current[live.front]
    const canvas = cutFrame.current
    // A second copy would change the blend of a translucent clip.
    if (!canvas || !video || opacity !== 1 || !outgoing || !incoming || previous.slots[live.front] !== incoming
      || video.seeking || video.error || video.readyState < 2 || video.currentSrc !== video.src
      || (!proxyForSource(outgoing, incoming.video) && Math.abs(video.currentTime * 1000 - incoming.parkMs) > Math.max(120, frameMs * 3))) return
    if (outgoing.startMs + outgoing.durMs !== incoming.video.startMs
      && !proxyForSource(outgoing, incoming.video)) return
    if (!drawCutFrame(canvas, video)) return
    canvas.style.display = 'block'
    const clear = () => {
      canvas.style.display = 'none'
      canvas.width = canvas.height = 0
    }
    let frame = requestAnimationFrame(() => { frame = requestAnimationFrame(clear) })
    return () => { cancelAnimationFrame(frame); clear() }
  }, [live, elements, frameMs, opacity])
  return cutFrame
}
