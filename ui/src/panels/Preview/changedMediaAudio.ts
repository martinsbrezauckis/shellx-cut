import type { Project } from '../../lib/client'
import { layoutTrack } from '../Timeline/layout'

/** A changed source anywhere in the edit invalidates the cached full-timeline audio mix. */
export function changedTimelineMedia(project: Project | null, changed: ReadonlySet<string>): boolean {
  return !!project && changed.size > 0 && project.tracks.some((track) => track.clips.some((clip) => (
    'asset' in clip && typeof clip.asset === 'string' && changed.has(clip.asset)
  )))
}

/** When the current sound track is changed, the stage must show recovery too. */
export function activeChangedAudioAsset(project: Project | null, atMs: number, changed: ReadonlySet<string>): string | null {
  if (!project || changed.size === 0) return null
  for (const track of project.tracks) {
    if (track.kind !== 'audio' || track.muted === true) continue
    const item = layoutTrack(track).find((clip) => clip.asset && changed.has(clip.asset)
      && clip.startMs <= atMs && atMs < clip.startMs + clip.durMs)
    if (item?.asset) return item.asset
  }
  return null
}
