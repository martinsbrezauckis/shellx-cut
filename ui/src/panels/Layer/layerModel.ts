// panels/Layer/layerModel — the pure part of the Layer drawer: where the selected clip sits, its source
// size, the keyframe choices and the identity values. No React, no DOM.
import {
  mediaClipTimelineDurationMs,
  type ClipAnimation, type ClipCrop, type ClipFreeze, type ClipTransform, type Keyframe, type KfInterp, type KfParam, type Project,
} from '../../lib/client'
import { baseVideoTrackId } from '../../lib/layerStack'

/** The animatable parameters the Layer keyframe editor exposes (video overlay clips). Volume keyframes live on
 *  audio clips, edited elsewhere. size = an eased animated ZOOM (centred), the multi-point form of edit.animate. */
export type LayerKfParam = Extract<KfParam, 'opacity' | 'pos_x' | 'pos_y' | 'scale'>
export const KF_PARAMS: { value: LayerKfParam; label: string; lo: number; hi: number; def: number }[] = [
  { value: 'opacity', label: 'Opacity', lo: 0, hi: 1, def: 1 },
  { value: 'pos_x', label: 'Left to right', lo: -0.5, hi: 1.5, def: 0 },
  { value: 'pos_y', label: 'Top to bottom', lo: -0.5, hi: 1.5, def: 0 },
  { value: 'scale', label: 'Size', lo: 1, hi: 4, def: 1 },
]

/** Interpolation presets for the keyframe editor — linear/hold + the Penner curve set (one stored interp per
 *  track). Mirrors cut-core::KfInterp; the words are the person's, the values are the engine's. */
export const KF_INTERPS: { value: KfInterp; label: string }[] = [
  { value: 'linear', label: 'Steady' },
  { value: 'hold', label: 'Jump' },
  { value: 'ease_in_out_cubic', label: 'Smooth' },
  { value: 'ease_out_cubic', label: 'Slow down at the end' },
  { value: 'ease_in_cubic', label: 'Speed up from the start' },
  { value: 'ease_in_out_quad', label: 'Gentle' },
  { value: 'ease_in_out_expo', label: 'Sharp' },
  { value: 'ease_out_back', label: 'Overshoot' },
  { value: 'ease_out_elastic', label: 'Spring' },
  { value: 'ease_out_bounce', label: 'Bounce' },
]

/** Ken Burns presets exposed in the Motion section (mirror the engine set). */
export type KenBurnsPreset = 'zoom_in' | 'zoom_out' | 'pan_left' | 'pan_right' | 'pan_up' | 'pan_down'
export const KEN_BURNS_PRESETS: { value: KenBurnsPreset; label: string }[] = [
  { value: 'zoom_in', label: 'Zoom in' },
  { value: 'zoom_out', label: 'Zoom out' },
  { value: 'pan_left', label: 'Pan left' },
  { value: 'pan_right', label: 'Pan right' },
  { value: 'pan_up', label: 'Pan up' },
  { value: 'pan_down', label: 'Pan down' },
]

export type SlideEdge = 'left' | 'right' | 'top' | 'bottom'
export type SlideMode = 'in' | 'out'
export const SLIDE_EDGES: { value: SlideEdge; label: string }[] = [
  { value: 'left', label: 'From left' }, { value: 'right', label: 'From right' },
  { value: 'top', label: 'From top' }, { value: 'bottom', label: 'From bottom' },
]
export const SLIDE_MODES: { value: SlideMode; label: string }[] = [
  { value: 'in', label: 'Slide in (enter)' }, { value: 'out', label: 'Slide out (exit)' },
]

/** Identity transform — full-frame, fully opaque (clears the stored transform). */
export const IDENTITY = { x: 0, y: 0, scale: 1, opacity: 1 }

/** The selected clip and its track placement, so the drawer can seed the transform and reason about z-order. */
export interface ClipPlacement {
  found: boolean
  transform: ClipTransform | null
  /** Current SOURCE crop rectangle (edit.crop), or null = whole frame. */
  crop: ClipCrop | null
  /** The clip's asset id — to look up the source pixel geometry for crop bounds. */
  assetId: string | null
  trackId: string | null
  /** Persisted timeline edit guard for this track. */
  locked: boolean
  /** True when this clip sits on the FIRST video track with clips = the base canvas (the bottom layer). */
  isBaseVideo: boolean
  /** Motion state (edit.reverse / edit.freeze / edit.animate) to seed the controls. */
  reverse: boolean
  freeze: ClipFreeze | null
  animation: ClipAnimation | null
  /** Visible source span (src_out − src_in) in ms — the freeze at_ms range. */
  srcSpanMs: number
  /** Realized constant-speed timeline span — the keyframe time range. */
  timelineSpanMs: number
  /** Parameter keyframes on the clip (edit.keyframe) — seeds the keyframe editor. */
  keyframes: Keyframe[]
}

const NO_PLACE: ClipPlacement = { found: false, transform: null, crop: null, assetId: null, trackId: null, locked: false, isBaseVideo: false, reverse: false, freeze: null, animation: null, srcSpanMs: 0, timelineSpanMs: 0, keyframes: [] }

/** Only a clip on a VIDEO track is the thing this drawer works on (an audio or title clip is not). */
export function findPlacement(project: Project | null, clipId: string | null): ClipPlacement {
  if (!project || !clipId) return NO_PLACE
  const baseTrackId = baseVideoTrackId(project.tracks)
  for (const t of project.tracks) {
    if (t.kind !== 'video') continue
    for (const c of t.clips) {
      if ('asset' in c && c.id === clipId) {
        return {
          found: true,
          transform: c.transform ?? null,
          crop: c.crop ?? null,
          assetId: c.asset,
          trackId: t.id,
          locked: !!t.locked,
          isBaseVideo: t.id === baseTrackId,
          reverse: c.reverse ?? false,
          freeze: c.freeze ?? null,
          animation: c.animation ?? null,
          srcSpanMs: Math.max(0, (c.src_out_ms ?? 0) - (c.src_in_ms ?? 0)),
          timelineSpanMs: mediaClipTimelineDurationMs(c),
          keyframes: c.keyframes ?? [],
        }
      }
    }
  }
  return NO_PLACE
}

/** Source pixel geometry from the clip's asset probe — crop is in SOURCE px and must stay inside this.
 *  Null until the asset is probed (the crop section then says the size is still being read). */
export function sourceDims(project: Project | null, assetId: string | null): { w: number; h: number } | null {
  if (!project || !assetId) return null
  const probe = project.assets?.[assetId]?.probe as { width?: number; height?: number } | undefined
  if (!probe?.width || !probe?.height) return null
  return { w: probe.width, h: probe.height }
}

/** The curve of a keyframe track in an SVG box: clip time (x) against value (y), linear between points. */
export function curvePoints(points: { t_ms: number; value: number }[], maxT: number, lo: number, hi: number, w = 232, h = 52, pad = 5) {
  const xOf = (t: number) => pad + (Math.max(0, Math.min(t, maxT)) / maxT) * (w - 2 * pad)
  const yOf = (v: number) => h - pad - Math.max(0, Math.min((v - lo) / (hi - lo || 1), 1)) * (h - 2 * pad)
  return points.map((p) => ({ t_ms: p.t_ms, x: xOf(p.t_ms), y: yOf(p.value) }))
}
