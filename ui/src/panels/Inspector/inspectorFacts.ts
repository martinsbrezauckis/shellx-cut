// panels/Inspector/inspectorFacts — small pure facts the Inspector reads from the selection, kept out of
// index.tsx (which has a locked size ceiling). Each fact is a boolean or a plain name: the places that
// grey a control feed them into `useControl` / `AvailabilityGroup` (GREYING.md section 6).

import type { Project } from '../../lib/client'
import type { InspectorMediaClip } from './model'
import type { RampBlockers } from './SpeedSection'

/** What a clip carries that the engine refuses to combine with a speed ramp (known from the clip itself). */
export function rampBlockersOf(clip: InspectorMediaClip | undefined): RampBlockers {
  return {
    animation: !!clip?.animation,
    keyframes: (clip?.keyframes?.length ?? 0) > 0,
    matte: !!clip?.matte,
    redaction: !!clip?.mask,
    stabilization: !!clip?.stabilize,
  }
}

/** The clip plays at another speed than 1× or carries a speed ramp (its audio cannot be split off). */
export function isRetimed(clip: InspectorMediaClip | undefined): boolean {
  return !!clip && ((typeof clip.speed === 'number' && clip.speed !== 1) || !!clip.speed_ramp)
}

/** A file name for an asset id (never the id itself when the asset has a path). */
export function assetFileName(project: Project | null, assetId: string): string {
  const path = project?.assets?.[assetId]?.path
  return path ? path.split(/[\\/]/).pop() || assetId : assetId
}

const excerpt = (text: string, empty: string) => text.trim().slice(0, 40) || empty

/** The line under the heading: what is selected, by its name (a caption's words, a file name), never its id. */
export function inspectorScopeLabel(input: {
  project: Project | null
  caption?: { text: string }
  title?: { title_text: string }
  shape?: { shape_label?: string; shape_kind: string }
  media?: { trackKind: 'video' | 'audio'; asset: string }
}): string {
  const { project, caption, title, shape, media } = input
  if (caption) return `Caption · ${excerpt(caption.text, 'empty caption')}`
  if (title) return `Title · ${excerpt(title.title_text, 'untitled')}`
  if (shape) return `Shape · ${shape.shape_label?.trim() || shape.shape_kind}`
  if (media) return `${media.trackKind === 'audio' ? 'Audio' : 'Video'} clip · ${assetFileName(project, media.asset)}`
  return project ? `Project · ${project.name}` : 'No project'
}
