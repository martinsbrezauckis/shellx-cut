// Key routes of the timeline that were long enough to leave index.tsx (its size is locked).
// Each says why in words when it cannot act (never a silent key); see timelineSentences.ts.

import { runLinkedTrim } from './linkedTrimFeedback'
import { useEffect, type RefObject } from 'react'
import { runUserVerb } from '../../lib/userActionFeedback'
import { resolveClipPointerDownIntent } from './TimelineSurfaceMenuModel'
import { SENTENCES, clipPhraseById, couldNotBe, ruleSentence, type ClipNames } from './timelineSentences'
import { refuseInWords } from './useLockedClipAttempt'
import type { LaidItem, TrackRow } from './layout'

/** The toolbar buttons (wp12a's file) a key asks first, so the key says the button's reason.
 * The ids are wp12a's (TimelineToolbar.tsx: useControl('zoom-out' | 'zoom-in' | 'ripple-del' | 'lift-del')). A key
 * whose button is not drawn or is ready falls through to its own behaviour. */
export const TOOLBAR_KEY_IDS = { rippleDel: 'ripple-del', liftDel: 'lift-del', zoomIn: 'zoom-in', zoomOut: 'zoom-out' } as const

/** Mark in (I) / Mark out (O): the export range starts or ends at the playhead. With no room left
 * for a range (under 50 ms) the key says so with the same sentence as the context menu's rows. */
export function markRangeKey(
  kind: 'in' | 'out',
  c: { playheadMs: number; durationMs: number; exportRange: [number, number] | null | undefined; onExportRange: (range: [number, number] | null) => void },
): void {
  const at = Math.round(c.playheadMs)
  const cur = c.exportRange
  const end = Math.round(c.durationMs)
  const range: [number, number] = kind === 'in' ? [at, cur && cur[1] > at ? cur[1] : end] : [cur && cur[0] < at ? cur[0] : 0, at]
  if (range[1] - range[0] < 50) { refuseInWords(ruleSentence(kind === 'in' ? 'timeline.range-in-late' : 'timeline.range-out-early')); return }
  c.onExportRange(range)
}

interface KeyConfig {
  selectedClipIds: string[]
  allItems: LaidItem[]
  fps: number
  names?: ClipNames
  playheadMs: number
  onSeek: (atMs: number) => void
  onSelect: (clipIds: string[]) => void
}

/** Enter on a focused clip (ClipView dispatches `cut:clip-key-select`): the same selection
 * rule as a click (Ctrl/Cmd adds or removes). Space is not bound: it stays Play. */
export function useClipKeySelect(scrollRef: RefObject<HTMLDivElement | null>, cfg: { current: KeyConfig }): void {
  useEffect(() => {
    const el = scrollRef.current
    if (!el) return
    const onKeySelect = (e: Event) => {
      const d = (e as CustomEvent<{ id?: string; ctrlKey?: boolean; metaKey?: boolean }>).detail
      if (!d?.id) return
      const c = cfg.current
      const intent = resolveClipPointerDownIntent({
        button: 0, ctrlKey: !!d.ctrlKey, metaKey: !!d.metaKey, itemId: d.id, selectedClipIds: c.selectedClipIds, environment: navigator,
      })
      if (intent.kind === 'primary' && intent.selection) c.onSelect(intent.selection)
    }
    el.addEventListener('cut:clip-key-select', onKeySelect)
    return () => el.removeEventListener('cut:clip-key-select', onKeySelect)
  }, [scrollRef, cfg])
}

/** `[` and `]`: move the playhead to the previous or next marker, or say there is none. */
export function jumpToMarker(direction: 'prev' | 'next', c: KeyConfig): void {
  const none = direction === 'prev' ? SENTENCES.noEarlierMarker : SENTENCES.noLaterMarker
  void runUserVerb('edit.seek_marker', { from_ms: Math.round(c.playheadMs), direction }, none).then((r) => {
    if (!r?.ok) return
    const at = (r.result as { marker?: { at_ms?: number } | null })?.marker?.at_ms
    if (typeof at === 'number') c.onSeek(at)
    else refuseInWords(none)
  })
}

/** Alt+Left / Alt+Right: slip the one selected clip by a frame (Shift: ten). Returns the
 * word of a refusal through `onLocked` when its track is locked. */
export function slipSelectedByKey(e: KeyboardEvent, c: KeyConfig, isLocked: (trackId: string) => boolean, onLocked: (trackId: string) => void): void {
  e.preventDefault()
  const only = c.selectedClipIds.length === 1 ? c.allItems.find((i) => i.id === c.selectedClipIds[0]) : undefined
  if (!only) { refuseInWords(SENTENCES.selectOneToSlip); return }
  if (isLocked(only.trackId)) { onLocked(only.trackId); return }
  const frame = Math.max(1, Math.round(1000 / (c.fps || 30)))
  const frames = (e.shiftKey ? 10 : 1) * (e.key === 'ArrowRight' ? 1 : -1)
  void runLinkedTrim('edit.slip', {
    linked: true,
    clip: only.id,
    by_ms: frames * frame,
    rationale: `user slip ${only.id} ${frames > 0 ? '+' : ''}${frames}f (Alt+arrow)`,
  }, couldNotBe(clipPhraseById(only.id, c.allItems, c.names), 'slipped'))
}

/** Track ids to name in the toolbar's Delete reason: the unique locked tracks of the selection, but ONLY when every
 * selected clip is on a locked track (a mixed selection deletes the unlocked clips and says the rest were left). */
export function lockedSelectionTracks(items: readonly LaidItem[], selectedIds: readonly string[], rows: readonly TrackRow[]): string[] {
  const picked = items.filter((i) => selectedIds.includes(i.id) && i.kind !== 'gap')
  const locked = (trackId: string) => rows.some((r) => r.id === trackId && r.locked)
  return picked.length > 0 && picked.every((i) => locked(i.trackId)) ? [...new Set(picked.map((i) => i.trackId))] : []
}
