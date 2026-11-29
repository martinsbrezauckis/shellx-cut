// panels/Preview/previewSection — the range "Render selection" can use.
//
// One rule for both the button's enable and the verb: a dragged export range of at
// least 100 ms, else the span of the selected VIDEO or AUDIO clips. Captions, titles
// and an old selection (ids no longer in the project) have no span, so they do not
// make a section: the button stays greyed with `preview.no-section` instead of being
// enabled and then refusing.

import type { Project } from '../../lib/client'
import { layoutTrack } from '../Timeline/layout'

/** Shortest dragged range that counts as a section. */
export const MIN_SECTION_MS = 100

export function sectionRangeOf(
  project: Project | null,
  selectedClipIds: readonly string[] | undefined,
  exportRange: readonly [number, number] | null | undefined,
): [number, number] | null {
  if (exportRange && exportRange[1] - exportRange[0] >= MIN_SECTION_MS) {
    return [Math.round(exportRange[0]), Math.round(exportRange[1])]
  }
  const selected = selectedClipIds ?? []
  if (!project || !selected.length) return null
  const items = project.tracks
    .flatMap((track) => layoutTrack(track))
    .filter((item) => selected.includes(item.id) && (item.kind === 'video' || item.kind === 'audio'))
  if (!items.length) return null
  const start = Math.min(...items.map((item) => item.startMs))
  const end = Math.max(...items.map((item) => item.startMs + item.durMs))
  return end > start ? [Math.round(start), Math.round(end)] : null
}
