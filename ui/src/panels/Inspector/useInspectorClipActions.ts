import { useCallback, useEffect, useMemo, useState } from 'react'
import type { Project, TrackKind } from '../../lib/client'
import { runUserVerb } from '../../lib/userActionFeedback'
import { replacementCandidates } from './model'
import { checkedReplaceSourceArgs } from '../../lib/replaceSource'

export interface InspectorClipActionSelection {
  clip: {
    id: string
    asset: string
    src_in_ms: number
    src_out_ms: number
    speed?: number
    speed_ramp?: { points?: Array<{ at_ms: number; factor: number }>; segments?: number; timebase_fps?: number | null } | null
  }
  trackKind: TrackKind
}

interface InspectorClipActionsArgs {
  project: Project | null
  sel: InspectorClipActionSelection | null
}

export function useInspectorClipActions({ project, sel }: InspectorClipActionsArgs) {
  const replaceOptions = useMemo(
    () => replacementCandidates(project, sel?.clip.asset ?? '', sel?.trackKind ?? 'caption'),
    [project, sel],
  )
  const [replaceAssetId, setReplaceAssetId] = useState('')
  const [clipActionNote, setClipActionNote] = useState<string | null>(null)

  useEffect(() => {
    setReplaceAssetId((current) => {
      if (current && replaceOptions.some((asset) => asset.id === current)) return current
      return replaceOptions[0]?.id ?? ''
    })
  }, [replaceOptions])

  // A refusal is shown by runUserVerb as a sentence; only a success leaves a note here.
  const runReplaceSource = useCallback(async () => {
    if (!sel || !replaceAssetId) return
    setClipActionNote(null)
    const label = replaceOptions.find((asset) => asset.id === replaceAssetId)?.label ?? 'the chosen clip'
    const args = await checkedReplaceSourceArgs(sel.clip, replaceAssetId, project?.assets?.[replaceAssetId])
    const r = await runUserVerb('edit.replace', {
      ...args,
      expected_project_origin_sha256: project?.project_identity?.origin_path_sha256,
      rationale: `inspector: replace ${sel.clip.id} source with ${replaceAssetId}`,
    }, 'The source could not be replaced. Try again.')
    if (r?.ok) {
      setClipActionNote(`Source replaced with ${label}.${args.link_audio === false ? ' Any separate audio was kept.' : ''}`)
      if (sel.trackKind === 'video') document.dispatchEvent(new CustomEvent('cut:show-composed'))
      setTimeout(() => setClipActionNote(null), 6000)
    }
  }, [sel, replaceAssetId, replaceOptions, project])

  const runDetachAudio = useCallback(async () => {
    if (!sel || sel.trackKind !== 'video') return
    setClipActionNote(null)
    const r = await runUserVerb('edit.detach_audio', {
      clip: sel.clip.id,
      rationale: `inspector: detach audio from ${sel.clip.id}`,
    }, 'The audio could not be detached. Try again.')
    if (r?.ok) {
      const result = r.result as { detached?: boolean } | undefined
      setClipActionNote(result?.detached ? 'Audio moved to a new audio track.' : 'The audio is already on its own track.')
      setTimeout(() => setClipActionNote(null), 6000)
    }
  }, [sel])

  return {
    replaceOptions,
    replaceAssetId,
    clipActionNote,
    setReplaceAssetId,
    runReplaceSource,
    runDetachAudio,
  }
}
