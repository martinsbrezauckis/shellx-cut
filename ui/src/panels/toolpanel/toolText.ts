// panels/toolpanel/toolText — the words and lookups the six tool panels (Color, Kinetic captions, Layer,
// Remove background, Shape, Title) share, so that one failure reads the same everywhere and a clip is named by its
// file name, never by an id (ruling: failure words never show a code or an id).
import { callVerb, type Project } from '../../lib/client'
import { mediaBasename } from '../../lib/mediaPath'

/** What a person reads when the editor did not answer. */
export const NO_ANSWER = 'Cut did not answer. Try again in a moment.'

/** What a person reads when an action failed: the thing, then the next step. */
export function failureSentence(what: string): string {
  return `The ${what} could not be applied. Try again.`
}

/** The clip the tool panels work on: a clip with media on a VIDEO track (a still image counts; an audio or title clip does not). */
export interface VideoClipPlace {
  found: boolean
  clipId: string | null
  trackId: string | null
  locked: boolean
  /** The clip's file name, for the one line that says whose settings these are. */
  fileName: string | null
}

const NOT_FOUND: VideoClipPlace = { found: false, clipId: null, trackId: null, locked: false, fileName: null }

export function findVideoClip(project: Project | null, clipId: string | null): VideoClipPlace {
  if (!project || !clipId) return NOT_FOUND
  for (const track of project.tracks) {
    if (track.kind !== 'video') continue
    for (const clip of track.clips) {
      if ('asset' in clip && clip.id === clipId) {
        const path = project.assets?.[clip.asset]?.path
        return { found: true, clipId, trackId: track.id, locked: !!track.locked, fileName: path ? mediaBasename(path) : null }
      }
    }
  }
  return NOT_FOUND
}

/** [Unlock track] of the rule `track.locked`: the same edit the timeline's lock button makes. */
export async function unlockTrack(trackId: string | null): Promise<void> {
  if (!trackId) return
  await callVerb('edit.track_lock', { track: trackId, on: false, rationale: 'user: unlock track from a tool panel' })
}
