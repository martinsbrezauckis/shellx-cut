import type { Clip, Project, RecipeManifest } from '../../lib/client'
import { mediaBasename } from '../../lib/mediaPath'
import { imageAssetIds, layoutTrack, shortDur } from '../Timeline/layout'
import { trackPresentation } from '../Timeline/trackControlsModel'
import { trackDisplayName } from '../Timeline/trackNames'

export const RECIPE_ACTIONS_REQUIRING_PREVIEW = new Set([
  'transcript.remove_silences',
  'transcript.remove_fillers',
  'transcript.remove_retakes',
  'audio.cleanup_voice',
  'captions.generate',
  'edit.add_mask',
  'edit.trim_edges',
  'render.final',
  'render.bundle',
  'export.publish',
])

export function recipeNeedsPreview(recipe: Pick<RecipeManifest, 'stages'>): boolean {
  return recipe.stages.some((stage) => RECIPE_ACTIONS_REQUIRING_PREVIEW.has(stage.verb))
}

export interface TimelineClipOption {
  id: string
  label: string
}

/** Current timeline clips formatted as "<track> · <position> · <name>" using the timeline's own naming. */
export function timelineClipOptions(project: Project | null): TimelineClipOption[] {
  if (!project) return []
  const tracks = project.tracks ?? []
  const imageAssets = imageAssetIds(project)
  const out: TimelineClipOption[] = []
  for (const track of tracks) {
    const trackName = trackDisplayName(track, tracks, trackPresentation(track).camera)
    const rawById = new Map<string, Clip>()
    for (const clip of track.clips ?? []) {
      if ('id' in clip && typeof clip.id === 'string') rawById.set(clip.id, clip)
    }
    for (const item of layoutTrack(track, imageAssets)) {
      if (item.kind === 'gap') continue
      const raw = rawById.get(item.id)
      const titleText = raw && 'title_text' in raw && typeof raw.title_text === 'string' ? raw.title_text.trim() : ''
      const assetPath = item.asset ? project.assets?.[item.asset]?.path : undefined
      const name = assetPath ? mediaBasename(assetPath) : (titleText || item.label || item.id)
      out.push({ id: item.id, label: `${trackName} · ${shortDur(item.startMs)} · ${name}` })
    }
  }
  return out
}
