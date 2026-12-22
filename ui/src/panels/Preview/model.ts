import type { CSSProperties } from 'react'
import { sourceUrl, type ClipTransform, type Project } from '../../lib/client'
import { scopeMediaUrl } from '../../lib/mediaScope'
import { baseVideoTrackId } from '../../lib/layerStack'
import { sourceMsAtTimelinePosition } from '../../lib/mediaTime'
import { layoutTrack } from '../Timeline/layout'

/**
 * A playable video under the playhead: the proxy if built, else the source.
 * startMs/srcInMs/durMs carry the active clip's timeline placement so the
 * free-run clock can map the <video> element's presented source time back to a
 * timeline position and detect the clip's out point to hand off to the next clip.
 */
export type ActiveVideo = {
  clipId: string
  src: string
  srcMs: number
  kind: 'proxy' | 'source'
  assetId: string
  startMs: number
  srcInMs: number
  srcOutMs: number
  durMs: number
  speed: number
  reverse: boolean
  freezeAtMs?: number
  trackId: string
  transform?: ClipTransform
}

/** Place the conformed base frame using the same normalized size and position as export. */
export function baseTransformStyle(t?: ClipTransform): CSSProperties {
  if (!t) return {}
  return { left: `${t.x * 100}%`, top: `${t.y * 100}%`, right: 'auto', bottom: 'auto',
    width: `${t.scale * 100}%`, height: `${t.scale * 100}%`, opacity: t.opacity ?? 1 }
}

/** Frozen and reverse video are driven by the timeline seek clock. */
export function canPlayPreviewVideo(rate: number, reverse: boolean, freezeAtMs?: number): boolean {
  return rate === 1 && !reverse && freezeAtMs == null
}

type VideoFrameCallback = (now: number, meta: { mediaTime: number }) => void

export const RVFC_SUPPORTED =
  typeof HTMLVideoElement !== 'undefined' && 'requestVideoFrameCallback' in HTMLVideoElement.prototype

export function videoFrameCallbacks(el: HTMLVideoElement): {
  request: (cb: VideoFrameCallback) => number
  cancel: (handle: number) => void
} | null {
  const request = Reflect.get(el, 'requestVideoFrameCallback')
  const cancel = Reflect.get(el, 'cancelVideoFrameCallback')
  if (typeof request !== 'function' || typeof cancel !== 'function') return null
  return {
    request: request.bind(el),
    cancel: cancel.bind(el),
  }
}

/**
 * A timeline is half-open: its exact content extent has no frame. Playback
 * stops at that extent, though, and the paused monitor should keep showing the
 * final exported frame instead of replacing it with an all-black end frame.
 * Seeking beyond the extent remains untouched so real timeline gaps stay black.
 */
export function previewFrameMs(atMs: number, durationMs: number, frameMs: number, project?: Project | null): number {
  const at = Math.max(0, Math.round(atMs))
  const duration = Math.max(0, Math.round(durationMs))
  if (duration > 0 && at === duration) {
    // Export rounds the half-open endpoint to a frame count. Subtracting one
    // frame from the unrounded millisecond endpoint misses the final picture
    // whenever a fractional end rounds up (for example 6026 ms at 30 fps).
    const fps = 1000 / frameMs
    const ntscNominal = Math.round(fps * 1001 / 1000)
    const ntsc = Math.abs(fps - ntscNominal * 1000 / 1001) < 0.001
    const numerator = ntsc ? ntscNominal * 1000 : Math.round(fps)
    const denominator = ntsc ? 1001 : 1
    // Export rounds source in/out separately. Seek within the final included
    // source frame when the base clip itself reaches this endpoint.
    const baseId = project && baseVideoTrackId(project.tracks)
    const base = project?.tracks.find((track) => track.id === baseId)
    const ending = base && layoutTrack(base).find((item) => item.kind === 'video'
      && item.startMs + item.durMs === duration && item.srcInMs != null && item.srcOutMs != null
      && !item.reverse && item.freezeAtMs == null && (!item.speed || item.speed === 1))
    if (ending?.srcInMs != null && ending.srcOutMs != null) {
      const lastSourceFrame = Math.round(ending.srcOutMs * numerator / (denominator * 1000)) - 1
      const sourceMs = Math.max(ending.srcInMs, Math.ceil(lastSourceFrame * denominator * 1000 / numerator))
      const timelineMs = ending.startMs + sourceMs - ending.srcInMs
      if (timelineMs >= ending.startMs && timelineMs < duration) return timelineMs
    }
    const frames = Math.max(1, Math.round(duration * numerator / (denominator * 1000)))
    return Math.ceil((frames - 1) * denominator * 1000 / numerator)
  }
  return at
}

/** The base visual asset occupying a timeline position, independent of whether
 * its source can currently be opened. */
export function activeBaseAssetId(project: Project | null, atMs: number): string | null {
  if (!project) return null
  const trackId = baseVideoTrackId(project.tracks)
  const track = project.tracks.find((candidate) => candidate.id === trackId)
  if (!track || track.visible === false) return null
  const item = layoutTrack(track).find((candidate) => (
    candidate.kind === 'video'
    && !!candidate.asset
    && atMs >= candidate.startMs
    && atMs < candidate.startMs + candidate.durMs
  ))
  return item?.asset ?? null
}

export function activeVideo(project: Project | null, atMs: number, failed: Set<string>): ActiveVideo | null {
  if (!project) return null
  const trackId = baseVideoTrackId(project.tracks)
  const track = project.tracks.find((candidate) => candidate.id === trackId)
  // A hidden or gapped base must stay a black canvas. Promoting a higher PiP
  // track to the <video> base would discard its transform and change z-order.
  if (!track || track.visible === false) return null
  for (const it of layoutTrack(track)) {
    if (it.kind !== 'video' || !it.asset) continue
    if (atMs >= it.startMs && atMs < it.startMs + it.durMs) {
      const asset = project.assets[it.asset]
      const srcInMs = it.srcInMs ?? 0
      const srcOutMs = it.srcOutMs ?? srcInMs + it.durMs
      const speed = it.speed && it.speed > 0 ? it.speed : 1
      const reverse = !!it.reverse
      const srcMs = sourceMsAtTimelinePosition({ startMs: it.startMs, srcInMs, srcOutMs, speed, reverse, freezeAtMs: it.freezeAtMs }, atMs)
      const placement = { clipId: it.id, startMs: it.startMs, srcInMs, srcOutMs, durMs: it.durMs, speed, reverse, freezeAtMs: it.freezeAtMs, trackId: track.id, transform: it.transform }
      // Editing proxies are 16:9 and already contain bars around other source
      // shapes. In a non-16:9 project, fitting that proxy would add bars again.
      // Use the original there; if it cannot decode, the composed frame takes over.
      const probe = asset?.probe as { width?: number; height?: number } | undefined
      const sourceWidth = probe?.width, sourceHeight = probe?.height
      const projectWidth = project.settings?.width, projectHeight = project.settings?.height
      const sourceHasBars = !!sourceWidth && !!sourceHeight && Math.abs(sourceWidth / sourceHeight - 16 / 9) >= 0.01
      const projectIsWide = !projectWidth || !projectHeight || Math.abs(projectWidth / projectHeight - 16 / 9) < 0.01
      // A proxy address the media-address guard refuses ('') plays the source.
      const proxied = asset?.proxy && (!sourceHasBars || projectIsWide) ? scopeMediaUrl(asset.proxy) : ''
      if (proxied) return { src: proxied, srcMs, kind: 'proxy', assetId: it.asset, ...placement }
      if (asset && !failed.has(it.asset)) return { src: sourceUrl(it.asset), srcMs, kind: 'source', assetId: it.asset, ...placement }
      return null
    }
  }
  return null
}
