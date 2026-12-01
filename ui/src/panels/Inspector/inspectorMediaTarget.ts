import type { Project } from '../../lib/client'
import { layoutTrack, linkedSiblings } from '../Timeline/layout'
import { assetProbeKind, type InspectorMediaClip } from './model'

export type MediaClipKind = 'video' | 'audio' | 'image'

export type VolumeUnavailableReason =
  | { rule: 'inspector.no-sound' }
  | { rule: 'timeline.detach-audio-first' }
  | { rule: 'timeline.linked-doubled' }
  | { rule: 'track.locked'; trackId: string }

export interface ResolvedVolumeTarget {
  clip: InspectorMediaClip
  unavailable: VolumeUnavailableReason | null
}

/** Whether a clip's source asset is known to be a still image (no playback speed or audio). */
export function mediaClipKindOf(
  project: Project | null | undefined,
  trackKind: 'video' | 'audio',
  assetId: string,
): MediaClipKind {
  if (trackKind === 'audio') return 'audio'
  const asset = project?.assets?.[assetId]
  return asset && assetProbeKind(asset) === 'image' ? 'image' : 'video'
}

/** Resolve the audio clip a selected video/audio clip's Volume section edits, or the true reason it cannot. */
export function resolveVolumeTarget(
  project: Project | null | undefined,
  trackKind: 'video' | 'audio',
  trackId: string,
  clip: InspectorMediaClip,
): ResolvedVolumeTarget {
  if (trackKind === 'audio') return { clip, unavailable: null }
  const asset = project?.assets?.[clip.asset]
  const probe = asset?.probe as { kind?: string; has_audio?: boolean } | undefined
  if (probe?.kind === 'image' || probe?.has_audio === false) {
    return { clip, unavailable: { rule: 'inspector.no-sound' } }
  }
  const imageAssets = new Set<string>()
  for (const [id, entry] of Object.entries(project?.assets ?? {})) {
    if (assetProbeKind(entry) === 'image') imageAssets.add(id)
  }
  const tracks = project?.tracks ?? []
  const allItems = tracks.flatMap((t) => layoutTrack(t, imageAssets))
  const selfItem = allItems.find((it) => it.trackId === trackId && it.id === clip.id)
  const audioLinks = selfItem ? linkedSiblings(selfItem, allItems).filter((it) => it.kind === 'audio') : []
  if (audioLinks.length > 1) return { clip, unavailable: { rule: 'timeline.linked-doubled' } }
  if (audioLinks.length === 0) return { clip, unavailable: { rule: 'timeline.detach-audio-first' } }
  const link = audioLinks[0]
  const targetTrack = tracks.find((t) => t.id === link.trackId)
  const targetClip = (targetTrack?.clips ?? []).find((c): c is InspectorMediaClip => 'id' in c && c.id === link.id)
  if (!targetClip) return { clip, unavailable: { rule: 'timeline.detach-audio-first' } }
  if (targetTrack?.locked) {
    return { clip: targetClip, unavailable: { rule: 'track.locked', trackId: link.trackId } }
  }
  return { clip: targetClip, unavailable: null }
}
