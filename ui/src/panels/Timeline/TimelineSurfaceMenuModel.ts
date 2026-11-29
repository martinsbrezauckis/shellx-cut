import type { Track } from '../../lib/client'
import type { LaidItem } from './layout'
import { SPEED_FACTOR_MAX, SPEED_FACTOR_MIN } from './speedFactor'

export type TimelineSurfaceMenuState =
  | { kind: 'empty'; x: number; y: number; atMs: number; trackId: string | null }
  | { kind: 'gap'; x: number; y: number; itemId: string }
  | { kind: 'track'; x: number; y: number; trackId: string; atMs: number }
  | { kind: 'locked'; x: number; y: number; trackId: string; itemId: string | null; atMs: number }

export type TimelineContextTarget =
  | { kind: 'clip'; itemId: string }
  | TimelineSurfaceMenuState
  | { kind: 'none' }

export type ClipPointerDownIntent =
  | { kind: 'ignore' }
  | { kind: 'primary'; selection: string[] | null }

interface TimelinePointerEnvironment {
  platform?: string
  userAgent?: string
}

/** Codes only: the sentences are greying rules (grey/timeline.ts). */
export type SurfaceMenuCode = 'track-locked' | 'clipboard-empty' | 'kind-differs' | 'speed-range' | 'base-track' | 'no-track'
export interface SurfaceActionState { visibility: 'visible' | 'hidden'; enabled: boolean; code: SurfaceMenuCode | null }
const hidden = (code: SurfaceMenuCode): SurfaceActionState => ({ visibility: 'hidden', enabled: false, code })
const disabled = (code: SurfaceMenuCode): SurfaceActionState => ({ visibility: 'visible', enabled: false, code })
const enabled = (): SurfaceActionState => ({ visibility: 'visible', enabled: true, code: null })

/** Browser and automation context-menu events must provide finite viewport
 * coordinates before they reach DOM hit-testing or timeline conversion. */
export function isFiniteTimelineContextPoint(x: number, y: number): boolean {
  return Number.isFinite(x) && Number.isFinite(y)
}

/** Resolve selection before a clip gesture starts. macOS reports its native
 * Control-click context gesture as button 0 + Control, so it must take the
 * same no-mutation path as a secondary button and leave final target ownership
 * to the later contextmenu event. Command-click remains additive selection. */
export function resolveClipPointerDownIntent(args: {
  button: number
  ctrlKey: boolean
  metaKey: boolean
  itemId: string
  selectedClipIds: string[]
  environment: TimelinePointerEnvironment
}): ClipPointerDownIntent {
  const isMac = /^Mac/i.test(args.environment.platform ?? '')
    || /\b(?:Macintosh|Mac OS X)\b/i.test(args.environment.userAgent ?? '')
  if (args.button !== 0 || (args.ctrlKey && isMac)) return { kind: 'ignore' }
  if (args.ctrlKey || args.metaKey) {
    return {
      kind: 'primary',
      selection: args.selectedClipIds.includes(args.itemId)
        ? args.selectedClipIds.filter((id) => id !== args.itemId)
        : [...args.selectedClipIds, args.itemId],
    }
  }
  return {
    kind: 'primary',
    selection: args.selectedClipIds.includes(args.itemId) ? null : [args.itemId],
  }
}

/** A context menu preserves a multi-selection only when its exact target is
 * already a member; otherwise it owns one exact clip target. */
export function resolveTimelineContextSelection(selectedClipIds: string[], itemId: string): string[] | null {
  return selectedClipIds.length > 1 && selectedClipIds.includes(itemId) ? null : [itemId]
}

/** Resolve the DOM ids into one authoritative target. A track header owns its
 * own commands; elsewhere a locked track wins over a contained gap/clip so an
 * edit can never route while locked. */
export function resolveTimelineContextTarget(args: {
  itemId: string | null
  laneItemId?: string | null
  gapId: string | null
  selectedClipIds?: string[]
  trackId: string | null
  headerTrackId?: string | null
  x: number
  y: number
  atMs: number
  items: LaidItem[]
  tracks: Track[]
}): TimelineContextTarget {
  // A DOM surface may identify at most one item. If an element claims a stale
  // or contradictory id, refuse rather than retargeting the nearest track.
  if (args.itemId && args.gapId) return { kind: 'none' }
  // The selected audio rubber band is a sibling overlay, not a child of the
  // clip DOM node. Admit its exact identity only while it is still selected.
  if (args.laneItemId && (args.gapId || (args.itemId && args.itemId !== args.laneItemId)
    || !args.selectedClipIds?.includes(args.laneItemId))) return { kind: 'none' }
  const itemId = args.gapId ?? args.itemId ?? args.laneItemId
  const item = itemId ? args.items.find((candidate) => candidate.id === itemId) ?? null : null
  if (itemId && !item) return { kind: 'none' }
  if (args.laneItemId && item?.kind !== 'audio') return { kind: 'none' }
  if (item && args.trackId && item.trackId !== args.trackId) return { kind: 'none' }
  if (!item && args.trackId && !args.tracks.some((candidate) => candidate.id === args.trackId)) return { kind: 'none' }
  if (args.headerTrackId) {
    if (args.headerTrackId !== args.trackId || !args.tracks.some((candidate) => candidate.id === args.headerTrackId)) return { kind: 'none' }
    return { kind: 'track', x: args.x, y: args.y, trackId: args.headerTrackId, atMs: args.atMs }
  }
  const trackId = item?.trackId ?? args.trackId
  const track = trackId ? args.tracks.find((candidate) => candidate.id === trackId) ?? null : null
  if (track?.locked) return { kind: 'locked', x: args.x, y: args.y, trackId: track.id, itemId: item?.kind === 'gap' ? null : item?.id ?? null, atMs: args.atMs }
  if (item?.kind === 'gap') return { kind: 'gap', x: args.x, y: args.y, itemId: item.id }
  if (item) return { kind: 'clip', itemId: item.id }
  return { kind: 'empty', x: args.x, y: args.y, atMs: args.atMs, trackId: track?.id ?? null }
}

/** Gap fill can only use the exact clipboard source still present on a
 * same-kind unlocked track. The engine computes the final fit; this state makes
 * its published 0.25–4× prerequisite visible before dispatch. */
export function gapFillState(gap: LaidItem, track: Track | null, source: LaidItem | null): SurfaceActionState {
  if (!track || track.locked) return disabled('track-locked')
  if (!source) return disabled('clipboard-empty')
  if ((source.kind !== 'video' && source.kind !== 'audio') || source.kind !== track.kind) {
    return disabled('kind-differs')
  }
  const sourceSpan = (source.srcOutMs ?? 0) - (source.srcInMs ?? 0)
  const factor = sourceSpan / gap.durMs
  if (!Number.isFinite(factor) || factor < SPEED_FACTOR_MIN || factor > SPEED_FACTOR_MAX) {
    return disabled('speed-range')
  }
  return enabled()
}

export function removeTrackState(track: Track | null, tracks: Track[]): SurfaceActionState {
  if (!track) return hidden('no-track')
  const baseVideo = tracks.find((candidate) => candidate.kind === 'video')?.id
  const baseAudio = tracks.find((candidate) => candidate.kind === 'audio')?.id
  return track.id === baseVideo || track.id === baseAudio
    ? disabled('base-track')
    : enabled()
}
