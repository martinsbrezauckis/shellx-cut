import { useEffect, type Dispatch, type RefObject, type SetStateAction } from 'react'
import type { Project } from '../../lib/client'
import { ASSET_DRAG_DROP, ASSET_DRAG_MOVE, type AssetDragDetail } from '../../lib/dnd'
import { assetHasAudio, placeLinkedAV, planTimelineAssetDrop, resolvePlacementTargets } from '../../lib/placement'
import { humanFailureMessage, publishUserActionMessage } from '../../lib/userActionFeedback'
import { laidToLinkedPlacementPosition, trackRows, type TrackRow } from './layout'
import type { TimelineGestureHudState } from './TimelineGestureHud'
import type { AssetDropState } from './TimelineOverlays'
import { SENTENCES, ruleSentence, unlockTrackStep } from './timelineSentences'

function assetDragDetailFrom(v: unknown): AssetDragDetail | null {
  if (!v || typeof v !== 'object') return null
  const { asset, kind, clientX, clientY, alt, shift } = v as AssetDragDetail
  if (typeof asset !== 'string' || typeof kind !== 'string' || typeof clientX !== 'number' || typeof clientY !== 'number') return null
  return { asset, kind, clientX, clientY, alt: alt === true, shift: shift === true }
}

interface TimelineAssetDropArgs {
  project: Project | null
  scrollRef: RefObject<HTMLDivElement | null>
  clientXToMs: (clientX: number) => number
  clientYToRow: (clientY: number) => TrackRow | null
  snapAsset: (atMs: number, durationMs: number, shift: boolean) => number
  setHud: Dispatch<SetStateAction<TimelineGestureHudState | null>>
  setAssetDnd: Dispatch<SetStateAction<AssetDropState | null>>
}

export function useTimelineAssetDrop({ project, scrollRef, clientXToMs, clientYToRow, snapAsset, setAssetDnd, setHud }: TimelineAssetDropArgs) {
  useEffect(() => {
    const resolve = (e: Event) => {
      const d = e instanceof CustomEvent ? assetDragDetailFrom(e.detail) : null
      const r = scrollRef.current?.getBoundingClientRect()
      if (!d || !r || d.clientX < r.left || d.clientX > r.right || d.clientY < r.top || d.clientY > r.bottom) return null
      const kind = d.kind === 'audio' ? 'audio' : d.kind === 'image' ? 'image' : 'video'
      const probe = project?.assets[d.asset]?.probe as { duration_ms?: number } | undefined
      const durationMs = kind === 'image' ? 3000 : probe?.duration_ms ?? 0
      const row = clientYToRow(d.clientY)
      const laidMs = snapAsset(clientXToMs(d.clientX), durationMs, !!d.shift)
      const hasAudio = assetHasAudio(project, d.asset)
      const request = { asset: d.asset, kind, at_ms: Math.round(laidMs),
        duration_ms: kind === 'image' ? durationMs : undefined,
        hasAudio, target: row, alt: d.alt }
      const previewPlan = planTimelineAssetDrop(request)
      const refuse = (error: string, unlockTrackId?: string) => ({
        error, unlockTrackId, hud: { x: d.clientX, y: d.clientY, label: error, tone: 'warn' as const, above: true },
      })
      if (!previewPlan) {
        if (row?.kind !== (kind === 'audio' ? 'audio' : 'video')) {
          return refuse(kind === 'audio' ? 'Drop audio on an audio track.' : 'Drop this on a video track.')
        }
        return refuse(ruleSentence('track.locked-target'), row.id)
      }
      const targets = resolvePlacementTargets(project, previewPlan)
      const locked = project?.tracks.find(t => t.locked && (t.id === targets.videoTrack || t.id === targets.audioTrack))
      if (locked) {
        const message = kind === 'video' && locked.kind === 'audio'
          ? 'Unlock the audio track to place the linked sound.' : ruleSentence('track.locked-target')
        return refuse(message, locked.id)
      }
      const createsLinkedTarget = kind === 'video' && hasAudio
        && (previewPlan.newVideoTrack || previewPlan.newAudioTrack || !targets.videoTrack || !targets.audioTrack)
      const position = project
        ? laidToLinkedPlacementPosition(project, laidMs, [targets.videoTrack, targets.audioTrack], createsLinkedTarget)
        : { ok: true as const, atMs: Math.round(laidMs) }
      if (!position.ok) return refuse(position.error)
      // A prior crossfade can shift the engine time. Build the history
      // rationale with that same coordinate, keeping the preview on screen time.
      const plan = position.atMs === request.at_ms ? previewPlan
        : planTimelineAssetDrop({ ...request, at_ms: position.atMs })
      if (!plan) return null
      const destination = trackRows(project).find(t => t.id === (kind === 'audio' ? targets.audioTrack : targets.videoTrack))
      return { plan: { ...plan, ...targets }, preview: { atMs: laidMs, durationMs, trackId: destination?.id ?? null,
        top: destination?.top ?? 0, height: destination?.height ?? 40, insert: !!d.alt } }
    }
    const onMove = (e: Event) => {
      const resolved = resolve(e)
      setAssetDnd(resolved && 'preview' in resolved ? resolved.preview : null)
      setHud(resolved && 'hud' in resolved ? resolved.hud : null)
    }
    const clearPreview = () => {
      setAssetDnd(null)
      setHud(null)
    }
    const onDrop = async (e: Event) => {
      const resolved = resolve(e)
      clearPreview()
      if (!resolved) return
      if ('error' in resolved) {
        publishUserActionMessage(resolved.error, resolved.unlockTrackId
          ? { source: 'app', step: unlockTrackStep(resolved.unlockTrackId) } : undefined)
        return
      }
      const result = await placeLinkedAV({ ...resolved.plan, project })
      if (!result.ok) publishUserActionMessage(humanFailureMessage(result.error, SENTENCES.mediaNotPlaced))
    }
    window.addEventListener('pointercancel', clearPreview)
    document.addEventListener(ASSET_DRAG_MOVE, onMove)
    document.addEventListener(ASSET_DRAG_DROP, onDrop)
    return () => {
      window.removeEventListener('pointercancel', clearPreview)
      document.removeEventListener(ASSET_DRAG_MOVE, onMove)
      document.removeEventListener(ASSET_DRAG_DROP, onDrop)
    }
  }, [clientXToMs, clientYToRow, project, scrollRef, snapAsset, setAssetDnd, setHud])
}
