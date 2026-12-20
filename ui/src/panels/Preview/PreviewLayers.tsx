import { useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type RefObject } from 'react'
import type { ClipTransform, Project } from '../../lib/client'
import { sourceMsAtTimelinePosition } from '../../lib/mediaTime'
import { beginPlaybackPause, paintSample, playbackStill, usesPausedBaseCanvas } from './pausedBaseFrame'
import { opaqueAvc } from './pausedColor'
import { proxyForSource, type DeckSlot } from './baseDeckPlan'
import { mountParkedMediaSync } from './BaseVideoDeck'
import { unsupportedTitleStream } from './mediaDecodeHealth'
import { canPlayPreviewVideo, type ActiveVideo } from './model'
import { MEDIA_RESYNC_INTERVAL_MS, MEDIA_STALL_MS, MEDIA_START_IN_PLACE_MS, OverlayDriftTracker, liveOverlayTargetS, startsInPlace } from './playbackClock'
import { paintPausedBaseCanvas } from './pausedBaseFrame'
import { mountPausedTitle, useOverlayStartup } from './useOverlayStartup'
import { useReleasedMediaRef } from './mediaElementRelease'
import { isTauri } from '../../lib/tauri'
import { useEditorMediaElement } from '../../lib/useEditorMediaElement'
import { mediaHandleIsRecovering } from '../../lib/privateMediaHandle'
import { useEditorMediaUrl } from '../../lib/useEditorMediaUrl'
import { publishUserActionMessage } from '../../lib/userActionFeedback'
import type { DecodeReporter } from './usePreviewDecodeHealth'
import {
  gradeFilter,
  liveOverlayVideoSource,
  overlayBoxStyle,
  type CaptionLayer,
  type OverlayLayer as OverlayLayerData,
} from './composite'

// WebKitGTK can drop a paused native overlay even after a successful seek.
// Keep the decoder mounted for playback, but present a readable copy at rest.
// The copy operation preserves alpha, including a fully transparent title.
function pausedOverlayFrame(
  video: HTMLVideoElement, canvas: HTMLCanvasElement, targetS: number,
  report: (shown: boolean) => void, warn: () => void,
) {
  let paint = 0
  let shown = false
  let attempts = 0
  let seeks = 0
  // Clamp to the last addressable millisecond of a shorter proxy. Request
  // even a small step once, then allow the decoder's normal clock rounding.
  const target = () => Number.isFinite(video.duration) ? Math.min(targetS, Math.max(0, video.duration - 0.001)) : targetS
  const atTarget = () => Math.abs(video.currentTime - target()) <= (seeks ? 0.02 : 0.001)
  let warning = window.setTimeout(warn, 2000)
  const ready = () => video.paused && !video.seeking && !video.error && video.readyState >= 2
    && video.currentSrc === video.src && atTarget()
  const clear = (event?: Event) => {
    if (event?.type === 'emptied') seeks = 0
    cancelAnimationFrame(paint)
    paint = 0
    attempts = 0
    if (shown) {
      shown = false
      report(false)
      warning = window.setTimeout(warn, 2000)
    }
  }
  // The existing seek watchdog also retries a decoded but unreadable frame.
  // Stop copying after a bounded number of attempts until the decoder changes.
  const sync = () => {
    if (!ready()) { clear(); return }
    if (shown || paint || attempts >= 6) return
    paint = requestAnimationFrame(() => {
      paint = 0
      if (!ready() || !canvas.isConnected) return
      attempts++
      if (paintPausedBaseCanvas(canvas, video)) {
        window.clearTimeout(warning)
        shown = true
        report(true)
      }
    })
  }
  const events = ['seeking', 'emptied', 'error']
  for (const event of events) video.addEventListener(event, clear)
  report(false)
  return {
    sync,
    nextSeek() {
      if (atTarget() || seeks >= 3) return
      seeks++
      return target()
    },
    stop() {
      for (const event of events) video.removeEventListener(event, clear)
      window.clearTimeout(warning)
      cancelAnimationFrame(paint)
      report(false)
    },
  }
}

export function OverlayVideo({
  layer,
  playheadMs,
  livePlayheadMs,
  playbackRevision,
  composedOnTop = false,
  rate,
  override,
  preroll = false,
  decode,
  onLiveDrawn,
  onTitleCopyShown,
}: {
  layer: OverlayLayerData
  playheadMs: number
  livePlayheadMs?: () => number
  playbackRevision?: string
  composedOnTop?: boolean
  rate: number
  override?: (ClipTransform & { opacity: number }) | null
  /** The clip starts shortly: load it, park it paused on its first frame and
   * keep it invisible, so it only has to play when it appears. */
  preroll?: boolean
  /** Proxy decode health (a system without the H.264 decoder). */
  decode?: DecodeReporter
  /** Whether this webview really draws the clip (a picture loaded) or not
   * (error); a title movie in a format the webview cannot play is hidden. */
  onLiveDrawn?: (clipId: string, drawn: boolean) => void
  onTitleCopyShown?: (clipId: string, shown: boolean) => void
}) {
  const ref = useRef<HTMLVideoElement>(null)
  const releasedRef = useReleasedMediaRef(ref)
  // Decide before binding, including preroll. A skipped title still belongs
  // to the exact frame and the live preview's list of hidden elements.
  const [unsupportedSrc, setUnsupportedSrc] = useState<string | null>(null)
  const videoSrc = liveOverlayVideoSource(layer, isTauri() ? navigator.platform : null, unsupportedSrc)
  useEffect(() => {
    // An edit can replace a previously playable source under the same clip id.
    if (!videoSrc && !layer.isImage) onLiveDrawn?.(layer.clipId, false)
  }, [videoSrc, layer.clipId, layer.isImage, onLiveDrawn])
  const mediaSrc = useEditorMediaElement(ref, videoSrc, message => {
    // The native binding can report the same error before React's onError runs.
    if (videoSrc && !unsupportedTitleStream(layer, ref.current)) {
      publishUserActionMessage(message, { source: 'preview-media', code: 'media_connection_failed' })
    }
    onLiveDrawn?.(layer.clipId, false)
  })
  const imageSrc = useEditorMediaUrl(layer.isImage ? layer.src : null, message => {
    publishUserActionMessage(message, { source: 'preview-image', code: 'media_connection_failed' })
    onLiveDrawn?.(layer.clipId, false)
  })
  const shouldPlay = !preroll && canPlayPreviewVideo(rate, layer.reverse, layer.freezeAtMs)
  const playedInRun = useRef(false)
  useLayoutEffect(() => { playedInRun.current = false }, [shouldPlay, layer.src, layer.clipId, playbackRevision])
  const [shownFrame, setShownFrame] = useState<string | null>(null)
  const targetS = Math.max(0, sourceMsAtTimelinePosition(layer, playheadMs) / 1000)
  // Opaque proxies can paint behind their copies. Transparent titles
  // must show only one surface, even while the decoder starts playing.
  const canCopy = !!videoSrc && usesPausedBaseCanvas()
  const proxy = canCopy && layer.kind === 'proxy' && !layer.isDrawnTitle
  const title = canCopy && !!layer.isQtrleTitle && typeof createImageBitmap === 'function'
  // A transparent first pixel cannot confirm a GTK canvas copy. Read
  // imported QTRLE overlays as bitmaps too, including fully clear frames.
  const alphaFrame = !!(layer.isDrawnTitle || layer.isQtrleOverlay)
  const titleComposed = alphaFrame && composedOnTop
  const previousComposed = useRef(titleComposed)
  const frameKey = proxy || title ? `${videoSrc}:${targetS}:${playbackRevision}` : `${videoSrc}:${targetS}`
  const pausedKey = canCopy && rate === 0 && !preroll ? frameKey : null
  const starting = (proxy || title) && shouldPlay
  const startup = useOverlayStartup(ref, starting, layer, targetS, shownFrame === frameKey, playbackRevision, livePlayheadMs)
  useEffect(() => {
    if (title && starting) onTitleCopyShown?.(layer.clipId, startup.moving)
  }, [title, starting, layer.clipId, startup.moving, onTitleCopyShown])
  const pausedCanvas = startup.canvas
  // Do not hide the matching paused surface during the first Play commit,
  // before the startup effect adopts that same bitmap.
  const showCanvas = (!!pausedKey || starting) && shownFrame === frameKey
  // A native title may keep the previous seek visible even when the Live notice says it is missing.
  const hideVideo = !proxy && (showCanvas || startup.shown || (pausedKey && alphaFrame))
  const activePlayRef = useRef(shouldPlay)
  activePlayRef.current = shouldPlay
  // React can publish multiple consecutive ticks late on GTK. Compare
  // the decoder with the same live transport clock used by monitor audio.
  const currentTarget = useEffectEvent(() => canCopy && shouldPlay && livePlayheadMs
    ? liveOverlayTargetS(layer, livePlayheadMs()) : targetS)
  const syncStateRef = useRef({ lastSeekAt: -Infinity, seekingSince: Number.NaN, lastTime: Number.NaN, stalledSince: Number.NaN, drift: new OverlayDriftTracker(playbackRevision), srcKey: '' })

  useEffect(() => {
    const v = ref.current
    if (!v || !videoSrc || !preroll) return undefined
    const firstS = Math.max(0, sourceMsAtTimelinePosition(layer, layer.startMs) / 1000)
    return mountParkedMediaSync({
      video: v,
      wantS: firstS,
      frameMs: 1000 / 30,
      delayFrames: 0,
      activeRef: activePlayRef,
    })
  }, [preroll, videoSrc, layer.clipId, layer.startMs, layer.srcInMs, layer.speed, layer.reverse, layer.freezeAtMs])

  useEffect(() => {
    const enteringLive = previousComposed.current && !titleComposed
    previousComposed.current = titleComposed
    const v = ref.current
    if (!v || !videoSrc || preroll) return undefined
    const report = (shown: boolean) => {
      setShownFrame(shown ? pausedKey : null)
      onLiveDrawn?.(layer.clipId, shown)
    }
    if (pausedKey && pausedCanvas.current && alphaFrame && typeof createImageBitmap === 'function') {
      return mountPausedTitle(v, pausedCanvas.current, targetS, report, enteringLive)
    }
    const frame = pausedKey && pausedCanvas.current
      ? pausedOverlayFrame(v, pausedCanvas.current, targetS, report, () => {
        if (!alphaFrame) publishUserActionMessage('Live preview could not confirm an overlay frame. Turn Composed on to check it.',
          { source: 'preview-media', code: 'overlay_frame_unavailable' })
      }) : null
    const st = syncStateRef.current
    const srcKey = `${layer.clipId}:${layer.src}`
    if (!shouldPlay || st.srcKey !== srcKey) st.drift.reset(playbackRevision)
    if (st.srcKey !== srcKey) {
      st.srcKey = srcKey
      st.lastSeekAt = -Infinity
      st.seekingSince = Number.NaN
      st.lastTime = Number.NaN
      st.stalledSince = Number.NaN
    }
    const sync = () => {
      const wantS = currentTarget()
      if (wantS === null) return
      const now = performance.now()
      if (canPlayPreviewVideo(rate, layer.reverse, layer.freezeAtMs)) {
        v.playbackRate = layer.speed
        if (v.error) {
          if (now - st.lastSeekAt >= MEDIA_RESYNC_INTERVAL_MS) {
            st.lastSeekAt = now
            st.seekingSince = Number.NaN
            st.stalledSince = now
            v.load()
          }
          return
        }
        if (v.seeking) {
          if (!Number.isFinite(st.seekingSince)) st.seekingSince = now
          if (now - st.seekingSince >= MEDIA_STALL_MS && now - st.lastSeekAt >= MEDIA_RESYNC_INTERVAL_MS) {
            st.lastSeekAt = now
            st.seekingSince = Number.NaN
            st.stalledSince = now
            v.load()
          }
          return
        }
        st.seekingSince = Number.NaN
        if (v.readyState < 1) return
        const behindMs = (wantS - v.currentTime) * 1000
        // GTK may omit the playing event on a resumed title. An advancing
        // decoder in sync with this placement also confirms the current run.
        if (!playedInRun.current && !v.paused && !v.ended && v.readyState >= 2 && v.played.length
          && v.videoWidth && v.currentSrc === v.src && Math.abs(behindMs) <= 120) {
          playedInRun.current = true
          onLiveDrawn?.(layer.clipId, true)
        }
        // play() after EOF restarts at zero. Keep a decoder which finished
        // just before the timeline on its last sample through the handoff.
        if (v.ended && playedInRun.current && Math.abs(behindMs) <= 120 && layer.srcOutMs - wantS * 1000 <= 120) return
        // A final GTK playhead publication can trail a still-playing or
        // just-ended decoder by over 120 ms. A rewind then discards its
        // last sample before handoff. Preserve only this run's final sample.
        if (playedInRun.current && behindMs < 0 && !layer.reverse && layer.speed === 1
          && -behindMs <= MEDIA_START_IN_PLACE_MS && layer.srcOutMs - wantS * 1000 <= MEDIA_START_IN_PLACE_MS
          && layer.srcOutMs - v.currentTime * 1000 <= 120 && usesPausedBaseCanvas()) return
        const pausedInPlace = v.paused && v.readyState >= 2
          && ((behindMs >= -90 && behindMs <= 250 * Math.max(1, layer.speed))
            || startsInPlace(true, false, v.readyState, behindMs, layer.speed))
        const needsInitialSeek = v.paused && !pausedInPlace && Math.abs(behindMs) > 60
        const needsDriftResync = !v.paused
          && st.drift.needsSeek(behindMs, layer.speed, now, canCopy, playbackRevision, st.lastSeekAt)
        if (v.ended || needsInitialSeek || needsDriftResync) {
          st.drift.reset(playbackRevision)
          st.lastSeekAt = now
          st.seekingSince = now
          st.stalledSince = now
          if (needsDriftResync && Math.abs(behindMs) <= MEDIA_START_IN_PLACE_MS * Math.max(1, layer.speed)) {
            startup.prepareResync.current?.()
          }
          try { v.currentTime = wantS } catch { /* not seekable yet */ }
        } else if (!v.paused) {
          if (!Number.isFinite(st.lastTime) || Math.abs(v.currentTime - st.lastTime) > 0.001) {
            st.lastTime = v.currentTime
            st.stalledSince = now
          } else if (Math.abs(behindMs) > MEDIA_STALL_MS && now - st.stalledSince >= MEDIA_STALL_MS + 300 && now - st.lastSeekAt >= MEDIA_RESYNC_INTERVAL_MS) {
            st.lastSeekAt = now
            st.seekingSince = Number.NaN
            st.stalledSince = now
            v.load()
            return
          }
        }
        if (v.paused) void v.play().catch(() => { /* autoplay race; retried next sync */ })
      } else {
        if (!v.paused) v.pause()
        if (v.seeking) {
          if (!Number.isFinite(st.seekingSince)) st.seekingSince = now
        } else {
          st.seekingSince = Number.NaN
          const seekTo = v.readyState < 1 ? undefined : frame ? frame.nextSeek()
            : Math.abs(v.currentTime - wantS) > 0.02 ? wantS : undefined
          if (seekTo !== undefined) {
            st.seekingSince = now
            try { v.currentTime = seekTo } catch { /* not seekable yet */ }
          }
        }
        frame?.sync()
      }
    }
    sync()
    v.addEventListener('loadedmetadata', sync)
    v.addEventListener('canplay', sync)
    v.addEventListener('seeked', sync)
    const pausedWatchdog = !canPlayPreviewVideo(rate, layer.reverse, layer.freezeAtMs)
      ? window.setInterval(() => {
        if (v.error || (v.seeking && Number.isFinite(st.seekingSince) && performance.now() - st.seekingSince >= 900)) {
          st.seekingSince = Number.NaN
          v.load()
          return
        }
        sync()
      }, 250)
      : 0
    return () => {
      frame?.stop()
      if (pausedWatchdog) window.clearInterval(pausedWatchdog)
      v.removeEventListener('loadedmetadata', sync)
      v.removeEventListener('canplay', sync)
      v.removeEventListener('seeked', sync)
    }
  }, [targetS, rate, layer.clipId, layer.src, layer.srcOutMs, layer.speed, layer.reverse, layer.freezeAtMs, alphaFrame,
    preroll, videoSrc, pausedKey, onLiveDrawn, playbackRevision, shouldPlay, canCopy, titleComposed])

  const filter = gradeFilter(layer.grade)
  const style = { ...overlayBoxStyle(override ?? layer.transform, layer.sourceAspect), ...(filter ? { filter } : null), ...(preroll ? { opacity: 0 } : null) }
  if (layer.isImage) {
    return (
      <img
        className="pv-overlay"
        src={imageSrc}
        alt=""
        style={style}
        data-cut-overlay={layer.trackId}
        data-cut-overlay-clip={layer.clipId}
      />
    )
  }
  // WebKit can paint a native video over its own inset outline. Put the
  // ring above the decoder and paused copy, with one opacity for the group.
  // Keep the same video mounted when the editor toggles the ring.
  const { outline, outlineOffset: _offset, ...box } = style
  // Keep the proxy painting behind its moving copy throughout playback.
  // Revealing a previously hidden native video costs WebKitGTK a frame.
  // Apply the clip opacity and grade once, even after the copy goes away.
  const grouped = !!outline || proxy
  const mediaStyle: CSSProperties = grouped
    ? { top: 0, left: 0, width: '100%', height: '100%', borderRadius: box.borderRadius, objectFit: box.objectFit }
    : style
  return (
    <div className={grouped ? 'pv-overlay' : undefined} style={grouped ? box : { display: 'contents' }}>
      <video
        ref={releasedRef}
        className="pv-overlay"
        src={mediaSrc}
        muted
        playsInline
        preload="auto"
        style={hideVideo ? { ...mediaStyle, opacity: 0 } : mediaStyle}
        aria-hidden={preroll || undefined}
        data-cut-overlay={preroll ? undefined : layer.trackId}
        data-cut-overlay-clip={preroll ? undefined : layer.clipId}
        data-cut-overlay-preroll={preroll ? layer.clipId : undefined}
        onPlaying={() => {
          // ended can already be true before its queued event arrives.
          playedInRun.current = shouldPlay
          if (videoSrc && !pausedKey) onLiveDrawn?.(layer.clipId, true)
        }}
        onLoadedData={(e) => {
          if (layer.kind === 'proxy') decode?.onDecoded(e.currentTarget, layer.assetId)
          if (!pausedKey) onLiveDrawn?.(layer.clipId, !!videoSrc && e.currentTarget.videoWidth > 0)
        }}
        onError={(e) => {
          if (unsupportedTitleStream(layer, e.currentTarget)) setUnsupportedSrc(layer.src)
          if (layer.kind === 'proxy' && (e.currentTarget.error?.code === 3 || e.currentTarget.error?.code === 4) && !mediaHandleIsRecovering(e.currentTarget)) decode?.onDecodeError(e.currentTarget, layer.assetId)
          onLiveDrawn?.(layer.clipId, false)
        }}
      />
      {(pausedKey || starting) && <canvas ref={pausedCanvas} className="pv-overlay" aria-hidden="true"
        data-cut-paused-overlay-frame={pausedKey ? layer.clipId : undefined}
        data-cut-playing-overlay-frame={starting ? layer.clipId : undefined}
        style={showCanvas || startup.shown ? mediaStyle : { display: 'none' }} />}
      {outline && <span className="pv-overlay" aria-hidden="true"
        style={{ inset: 0, borderRadius: box.borderRadius, border: outline }} />}
    </div>
  )
}

export function CaptionText({ cap, projectHeight }: { cap: CaptionLayer; projectHeight: number }) {
  const s = cap.style
  const pos = (s.pos as 'bottom' | 'top' | 'center' | undefined) ?? 'bottom'
  const sizeCqh = projectHeight > 0 ? (s.size / projectHeight) * 100 : 5
  const style: CSSProperties = {
    fontFamily: typeof s.font === 'string' ? s.font : undefined,
    fontSize: `${sizeCqh.toFixed(3)}cqh`,
    // ds-allow: inline-color unstyled footage captions use the white default from DEFAULT_CAPTION_STYLE
    color: typeof s.color === 'string' ? s.color : '#fff',
    background: typeof s.bg === 'string' ? s.bg : undefined,
  }
  return (
    <div className={`pv-caption pv-caption--${pos}`} data-cut-caption={cap.id}>
      <span className="pv-caption-text" style={style}>{cap.text}</span>
    </div>
  )
}

// Probe dimensions can identify a large original even before first canplay.
export function usePlaybackStill(video: ActiveVideo | null, project: Project | null, playheadMs: number, exact: boolean) {
  const still = useRef<ReturnType<typeof playbackStill> | null>(null)
  const [playingStill, onPlayingStill] = useState(false)
  const probe = video && project?.assets[video.assetId]?.probe as { width?: number; height?: number } | undefined
  const pixels = (probe?.width ?? 0) * (probe?.height ?? 0)
  const largeOriginal = video?.kind === 'source' && pixels > 4096 * 2160
  const sourceId = video?.kind === 'source' ? video.assetId : undefined
  const opaqueAssetId = useMemo(() => sourceId && pixels > 0 && pixels < 3840 * 2160 && opaqueAvc(probe)
    ? sourceId : undefined, [sourceId, pixels, probe])
  const compatible = video && !video.transform && !video.reverse && video.freezeAtMs == null && video.speed === 1
  const openingAt = largeOriginal && exact ? playheadMs : null
  return { still, playingStill, eligible: compatible && (!exact || largeOriginal),
    pending: { still, onPlayingStill, largeOriginal, opaqueAssetId, playheadMs, openingAt } }
}

type ProxyStatus = 'switching' | 'pending'

// Mount only for one uninterrupted hold during Play. Pause can keep the
// same picture on screen, but should never inherit the proxy suggestion.
function PlaybackStillStatus({ proxyStatus }: { proxyStatus?: ProxyStatus }) {
  const [slow, setSlow] = useState(false)
  useEffect(() => {
    const timer = window.setTimeout(() => setSlow(true), 2000)
    return () => window.clearTimeout(timer)
  }, [])
  if (!slow) return 'Playback still · Loading video…'
  if (proxyStatus === 'switching') return 'Playback still · Slow playback. Switching to proxy…'
  return proxyStatus ? 'Playback still · Slow playback.' : 'Playback still · Slow playback. Try a proxy.'
}

/** A seek or edit remounts this layer and a cut replaces its slot. Only
 * uninterrupted playback may carry a temporary picture through Pause. */
export function PendingBaseFrame({ videoRef, slot, rate, waiting, decodeProblem, proxyStatus, still, onPlayingStill, openingAt, playheadMs, largeOriginal, opaqueAssetId, canFreeRun, frameMs }: {
  videoRef: RefObject<HTMLVideoElement | null>
  slot: DeckSlot | null
  rate: number
  waiting: boolean
  decodeProblem: boolean
  proxyStatus?: ProxyStatus
  still: RefObject<ReturnType<typeof playbackStill> | null>
  onPlayingStill: (held: boolean) => void
  largeOriginal: boolean
  opaqueAssetId?: string
  canFreeRun: boolean
  frameMs: number
  openingAt: number | null
  playheadMs: number
}) {
  const playing = useRef<{ slot: DeckSlot; handoff?: { src: string; at: number }; picture: ReturnType<typeof playbackStill> | null } | null>(null)
  const position = useEffectEvent(() => playheadMs)
  const stopped = useRef<{ slot: DeckSlot; at: number } | null>(null)
  const opening = useRef<{ slot: DeckSlot; at: number; src: string; image: HTMLImageElement } | null>(null)
  const canvas = useRef<HTMLCanvasElement | null>(null)
  const [held, setHeld] = useState(false)
  const [handoff, setHandoff] = useState(false)
  // The paused decoder can report a painted sample before WebKitGTK commits
  // its canvas layer. Keep the verified playback copy through that commit.
  useLayoutEffect(() => {
    if (rate !== 0 || !held) { setHandoff(false); return }
    setHandoff(true)
    if (waiting) return
    let second = 0
    const first = requestAnimationFrame(() => { second = requestAnimationFrame(() => setHandoff(false)) })
    return () => { cancelAnimationFrame(first); cancelAnimationFrame(second) }
  }, [rate, held, waiting])
  const showing = held && (waiting || rate === 1 || handoff)
  // Keep the empty canvas on its own layer for this plain source. GTK
  // can miss its first paint if the layer is created on the Pause click.
  const opaque = slot?.video.kind === 'source' && opaqueAssetId === slot.video.assetId
  // The decoder reports ready before React paints the paused deck. Keep the
  // still intact until the commit that hides it, even across a delayed render.
  useLayoutEffect(() => {
    if (!held && canvas.current && !playing.current?.handoff) canvas.current.width = canvas.current.height = 0
  }, [held])
  useLayoutEffect(() => {
    if (held && !showing && slot?.video.kind === 'proxy') setHeld(false)
  }, [held, showing, slot])
  useLayoutEffect(() => {
    onPlayingStill(showing && rate === 1)
    return () => onPlayingStill(false)
  }, [rate, showing, onPlayingStill])
  useLayoutEffect(() => {
    const previous = playing.current
    const poster = opening.current
    const paused = stopped.current
    opening.current = null
    playing.current = null
    const video = videoRef.current
    const target = canvas.current
    if (!slot || !video || !target) { setHeld(false); return }
    // A seek, edit or project change remounts this layer. The proxy may
    // take over on the Pause click itself or later at the same position.
    if (rate === 0 && slot.video.kind === 'proxy') {
      const source = previous?.picture?.matches() ? previous.slot : paused?.at === position() ? paused.slot : null
      if (source && proxyForSource(source.video, slot.video)) return
    }
    if (rate === 0 && openingAt !== null) {
      const image = target.parentElement?.querySelector<HTMLImageElement>('[data-cut-frame-visible] img[data-cut-composed-frame][data-cut-frame-active]')
      if (image) opening.current = { slot, at: openingAt, src: image.currentSrc, image }
    }
    if (rate === 0 && previous?.slot === slot && openingAt === null) {
      if (previous.picture?.waitingForFrame()) { setHeld(false); return }
      const fallback = previous.handoff
      const recovering = !!fallback && fallback.src === video.src && video.currentSrc === video.src && !video.error
        && (video.seeking || video.readyState < 2) && performance.now() - fallback.at < MEDIA_RESYNC_INTERVAL_MS
      const retained = recovering || !!previous.picture?.matches(video)
      setHeld(retained)
      return beginPlaybackPause(video, slot.video, target, setHeld, retained, largeOriginal, opaqueAssetId)
    }
    setHeld(false)
    if (rate !== 1) return
    const clip = slot.video
    const large = largeOriginal || video.videoWidth * video.videoHeight > 4096 * 2160
    const plain = canFreeRun && large && clip.kind === 'source' && clip.speed === 1 && !clip.reverse && clip.freezeAtMs == null && !clip.transform
    const image = poster?.slot === slot && poster.at === position() && poster.image.currentSrc === poster.src
      ? poster.image : undefined
    // A previous seek can land after a newer stopped seek and Play. Until
    // presentation, trust only an already settled sample at this start.
    const startMs = clip.srcInMs + position() - clip.startMs
    const settled = paused?.slot === slot && !video.seeking && video.readyState >= 2 && video.currentSrc === video.src
      && Math.abs(video.currentTime * 1000 - startMs) <= frameMs / 2
    const picture = plain ? playbackStill(video, clip, target, setHeld, settled, image) : null
    // During a late handoff Pause can arrive while the proxy is already
    // seeking again. Keep one verified, monitor-sized sample for that gap,
    // scoped to this placement and only until the next recovery interval.
    const handoff = previous?.picture && proxyForSource(previous.slot.video, clip)
      && !video.seeking && video.readyState >= 2 && !video.error && video.currentSrc === video.src
      && paintSample(target, video, video.videoWidth, video.videoHeight, video)
      ? { src: video.src, at: performance.now() } : undefined
    playing.current = { slot, picture, handoff }
    still.current = picture
    return () => {
      picture?.dispose()
      still.current = null
    }
  }, [rate, slot, videoRef, still, openingAt, largeOriginal, opaqueAssetId, canFreeRun, frameMs])
  // The clock can publish one final position after the Pause click.
  useLayoutEffect(() => {
    stopped.current = rate === 0 && slot ? { slot, at: playheadMs } : null
  }, [rate, slot, playheadMs])
  return (
    <>
      {(rate === 0 || rate === 1) && slot && usesPausedBaseCanvas() && <canvas className="pv-base" aria-hidden="true" ref={canvas}
        data-cut-playback-still={showing || undefined}
        style={{ display: showing || (opaque && !held) ? 'block' : 'none',
          transform: opaque ? 'translateZ(0)' : undefined, zIndex: 'var(--z-clip)' }} />}
      {/* A decoder warning can replace the spinner, never a saved frame. */}
      {((waiting && !decodeProblem) || showing) && (
        <div className="pv-chip pv-chip--loading" role="status" data-cut-preview-loading>
          {!showing ? 'Loading preview frame…'
            : rate === 1 ? <PlaybackStillStatus key={slot?.key} proxyStatus={proxyStatus} /> : 'Playback still · Loading paused frame…'}
        </div>
      )}
    </>
  )
}
