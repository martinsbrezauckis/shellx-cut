// clipMenuFacts.ts: the facts the timeline context menus ask, as PURE functions.
//
// A menu item that cannot run now gets one grey rule (ui/src/lib/availability/grey/*.ts). The question "which
// rule holds, if any" lives here, away from React, so one unit test per answer needs no rendering and every
// route (menu, shortcut, agent) can read the same fact. A function returns a rule id or null; null means
// "nothing known blocks it" (an unknown fact never greys: GREYING.md P6).
import type { Project, Track } from '../../lib/client'
import { linkedSiblings, type LaidItem, type SourceFrameMatch } from './layout'
import type { SurfaceActionState } from './TimelineSurfaceMenuModel'

/** The click lands on the clip's body (not on the shared edge where a trim handle overhangs a neighbour). */
export function clickInside(item: LaidItem, atMs: number): boolean {
  return atMs > item.startMs && atMs < item.startMs + item.durMs
}

/** Split here cuts at the click point, else at the playhead (useTimelineClipActions.splitItemAt): grey only when neither is inside. */
export function splitPointRule(item: LaidItem, atMs: number, playheadMs: number): string | null {
  return clickInside(item, atMs) || clickInside(item, playheadMs) ? null : 'timeline.click-outside-clip'
}

/** Trim start / end to here needs the click point itself. */
export function trimPointRule(item: LaidItem, atMs: number): string | null {
  return clickInside(item, atMs) ? null : 'timeline.click-outside-clip'
}

function rawClip(project: Project | null, item: LaidItem): Record<string, unknown> | null {
  const track = project?.tracks.find((candidate) => candidate.id === item.trackId)
  const clip = track?.clips.find((candidate) => 'id' in candidate && candidate.id === item.id)
  return (clip as unknown as Record<string, unknown> | undefined) ?? null
}

/** The clip has a variable speed ramp (edit.speed refuses one). */
export function hasSpeedRamp(project: Project | null, item: LaidItem): boolean {
  return rawClip(project, item)?.speed_ramp != null
}

/** One speed for the clip cannot be set while a ramp exists (common rule `clip.speed-ramp`). */
export function speedRampRule(project: Project | null, item: LaidItem): string | null {
  return hasSpeedRamp(project, item) ? 'clip.speed-ramp' : null
}

/**
 * The exact linked audio of a video clip travels with it in Remove, Cut, Duplicate, Split and Trim. When that
 * partner sits on a locked track, or two candidates match, the action would be refused: the menu knows both
 * when it opens and they cannot change while it is open, so the rows grey.
 */
export function linkedPartnerRule(item: LaidItem, allItems: LaidItem[], tracks: readonly Track[]): string | null {
  if (item.kind !== 'video') return null
  const partners = linkedSiblings(item, allItems)
  if (partners.length > 1) return 'timeline.linked-doubled'
  const partner = partners[0]
  if (partner && tracks.some((track) => track.id === partner.trackId && track.locked)) return 'track.locked'
  return null
}

/** Which rule greys Match Frame. `offline` is the source file being offline (known from the offline-media context). */
export function matchFrameRule(match: SourceFrameMatch | null, offline: boolean, changed = false): string | null {
  if (!match) return null
  if (match.source) return offline ? 'source.offline' : changed ? 'source.changed' : null
  switch (match.code) {
    case 'playhead-off':
    case 'none-at-playhead':
    case 'not-video-source':
      return 'timeline.match-playhead-off'
    case 'speed-ramp':
      return 'timeline.match-speed-ramp'
    case 'unregistered':
      return 'timeline.source-unregistered'
    default:
      return 'timeline.match-none'
  }
}

/** Reveal in Project / Library need a source that is still registered in the project. */
export function revealRule(sourceAssetId: string | null): string | null {
  return sourceAssetId ? null : 'timeline.source-unregistered'
}

/** Reveal Source File also needs the file to be online. */
export function revealFileRule(sourceAssetId: string | null, offline: boolean): string | null {
  return revealRule(sourceAssetId) ?? (offline ? 'source.offline' : null)
}

/** Replace with... and Fit to fill need other compatible media in the project. */
export function otherSourceRule(otherSourceCount: number): string | null {
  return otherSourceCount > 0 ? null : 'timeline.no-other-source'
}

/** The rule of "a clip of this kind does not go on a track of that kind". */
export function kindMismatchRule(copiedKind: 'video' | 'audio', trackKind: string): string | null {
  if (copiedKind === trackKind) return null
  return copiedKind === 'video' ? 'timeline.copy-needs-video-track' : 'timeline.copy-needs-audio-track'
}

/** Paste copied clip here: nothing copied, then the kind of the lane. A locked lane never reaches this menu. */
export function pasteRule(track: Track | null, hasClipboard: boolean, clipboardKind: 'video' | 'audio' | null): string | null {
  if (!hasClipboard || !clipboardKind) return 'timeline.clipboard-empty'
  if (!track) return null
  return kindMismatchRule(clipboardKind, track.kind)
}

/** Fit copied clip to gap: the model's code mapped to its rule. */
export function gapFitRule(state: SurfaceActionState, copiedKind: 'video' | 'audio' | null): string | null {
  switch (state.code) {
    case null:
      return null
    case 'clipboard-empty':
      return 'timeline.clipboard-empty'
    case 'speed-range':
      return 'timeline.fit-speed-range'
    case 'kind-differs':
      return copiedKind === 'audio' ? 'timeline.copy-needs-audio-track' : 'timeline.copy-needs-video-track'
    case 'track-locked':
      return 'track.locked'
    default:
      return null
  }
}

/** Set export in needs 50 ms of timeline after the point, Set export out 50 ms before it. */
export function rangeInRule(atMs: number, durationMs: number): string | null {
  return durationMs - atMs >= 50 ? null : 'timeline.range-in-late'
}
export function rangeOutRule(atMs: number): string | null {
  return atMs >= 50 ? null : 'timeline.range-out-early'
}

/** The clips an action of the menu acts on: the whole selection when the clicked clip is in it, else the clicked clip. */
export function menuTargets(itemId: string, selectedClipIds: readonly string[], allItems: LaidItem[], accepts: (item: LaidItem) => boolean = () => true): LaidItem[] {
  const ids = selectedClipIds.includes(itemId) ? selectedClipIds : [itemId]
  return allItems.filter((item) => ids.includes(item.id) && accepts(item))
}

/** Nest selection is about the selection: not drawn for one clip, greyed when the clips are not a contiguous run on one track. */
export function nestRule(selectedMediaCount: number, contiguous: boolean): { drawn: boolean; rule: string | null } {
  if (selectedMediaCount < 2) return { drawn: false, rule: null }
  return { drawn: true, rule: contiguous ? null : 'timeline.nest-needs-run' }
}

/** The conditions of one control from the rule ids that hold (written order decides which shows): `useControl(id, conditionsOf(a, b))`. */
export function conditionsOf(...rules: Array<string | null | undefined | false>): Record<string, boolean> {
  const out: Record<string, boolean> = {}
  for (const rule of rules) if (rule) out[rule] = true
  return out
}

/** The first rule that holds across several targets (a multi-selection): one reason at a time. */
export function firstRule(rules: Array<string | null>): string | null {
  return rules.find((rule) => rule !== null) ?? null
}
