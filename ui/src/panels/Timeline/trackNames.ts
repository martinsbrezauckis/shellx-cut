import type { Track } from '../../lib/client'

/** The short name a track header shows, and the one every sentence about a track uses
 * ("Unlock track V2 first"): the name the project stores wins; otherwise the kind letter and
 * the number in track order among tracks of that kind (V1, V2, A1, A2, C1), as the large
 * editors label their headers. A recorded camera track is "Camera". The id stays in the
 * data-cut-* attributes and in the tooltip. One function, so the header, the menus and the
 * refusals read the same. */
export function trackDisplayName(track: Pick<Track, 'id' | 'kind' | 'name'>, tracks: readonly Pick<Track, 'id' | 'kind'>[], camera = false): string {
  const stored = track.name?.trim()
  if (stored) return stored
  if (camera) return 'Camera'
  const letter = track.kind === 'video' ? 'V' : track.kind === 'audio' ? 'A' : 'C'
  const sameKind = tracks.filter((candidate) => candidate.kind === track.kind)
  const index = sameKind.findIndex((candidate) => candidate.id === track.id)
  return `${letter}${index >= 0 ? index + 1 : sameKind.length + 1}`
}
