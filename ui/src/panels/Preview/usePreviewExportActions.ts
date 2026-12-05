import { useCallback, useMemo, useState, type Dispatch, type SetStateAction } from 'react'
import { callVerb, exportUrl, type Project } from '../../lib/client'
import { messageWithNextStep } from '../../lib/jobFailureText'
import { availabilitySentence } from '../../lib/availability'
import { sectionRangeOf } from './previewSection'
import type { PreviewExactReviewState } from './PreviewExactReview'
import type { Rate } from './PreviewTransport'

interface PreviewExportActionsArgs {
  project: Project | null
  playheadMs: number
  selectedClipIds?: string[]
  exportRange?: [number, number] | null
  setRate: Dispatch<SetStateAction<Rate>>
}

export function usePreviewExportActions({
  project,
  playheadMs,
  selectedClipIds,
  exportRange,
  setRate,
}: PreviewExportActionsArgs) {
  const [snapBusy, setSnapBusy] = useState(false)
  const [snapNote, setSnapNote] = useState<string | null>(null)
  const [exact, setExact] = useState<PreviewExactReviewState | null>(null)
  const [exactBusy, setExactBusy] = useState(false)
  const [exactNote, setExactNote] = useState<string | null>(null)
  const [saveBusy, setSaveBusy] = useState(false)

  const snapFrame = useCallback(async () => {
    if (snapBusy) return
    setSnapBusy(true)
    setSnapNote(null)
    const r = await callVerb('export.frame', {
      at_ms: Math.max(0, Math.round(playheadMs)),
      expected_project_origin_sha256: project?.project_identity?.origin_path_sha256,
    })
    setSnapBusy(false)
    setSnapNote(r.ok ? 'Frame saved to Assets.' : messageWithNextStep(r.error, 'The frame could not be saved. Try again.'))
    setTimeout(() => setSnapNote(null), 3500)
  }, [snapBusy, playheadMs, project])

  const sectionRange = useCallback(
    () => sectionRangeOf(project, selectedClipIds, exportRange),
    [project, selectedClipIds, exportRange],
  )
  // The same fact the verb uses: the Render selection button is greyed without it.
  const hasSection = useMemo(() => sectionRange() !== null, [sectionRange])

  const renderSection = useCallback(async () => {
    if (exactBusy || !project) return
    const range = sectionRange()
    if (!range) {
      setExactNote(availabilitySentence('preview.no-section'))
      return
    }
    setRate(0)
    setExactBusy(true)
    setExactNote(null)
    const projectOrigin = project.project_identity?.origin_path_sha256
    const r = await callVerb('export.range', {
      range_ms: range, to_asset: false, expected_project_origin_sha256: projectOrigin,
    })
    setExactBusy(false)
    const path = (r.result as { path?: string } | undefined)?.path
    if (r.ok && path) setExact({ url: exportUrl(path), path, rangeMs: range, projectOrigin })
    else setExactNote(messageWithNextStep(r.error, 'The range could not be rendered. Try again.'))
  }, [exactBusy, project, sectionRange, setRate])

  const saveSection = useCallback(async () => {
    if (!exact || saveBusy) return
    setSaveBusy(true)
    const r = await callVerb('media.import', {
      path: exact.path, rationale: 'save rendered section as a clip',
      expected_project_origin_sha256: exact.projectOrigin,
    })
    setSaveBusy(false)
    setExactNote(r.ok ? 'Saved to Assets.' : messageWithNextStep(r.error, 'The section could not be saved. Try again.'))
  }, [exact, saveBusy])

  const closeExactReview = useCallback(() => {
    setExact(null)
    setExactNote(null)
  }, [])

  return {
    exact,
    exactBusy,
    exactNote,
    hasSection,
    saveBusy,
    snapBusy,
    snapNote,
    closeExactReview,
    renderSection,
    saveSection,
    snapFrame,
  }
}
