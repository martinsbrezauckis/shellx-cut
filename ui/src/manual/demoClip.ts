import type { Project } from '../lib/client'

/**
 * The clip the Manual selects for entries whose control needs a selection: the first clip of the first video track,
 * which is the clip a person would click first. Returns null when the project has no clip on a video track.
 */
export function demoClipId(project: Pick<Project, 'tracks'> | null | undefined): string | null {
  for (const track of project?.tracks ?? []) {
    if (track.kind !== 'video') continue
    for (const clip of track.clips) if ('id' in clip && typeof clip.id === 'string') return clip.id
  }
  return null
}
