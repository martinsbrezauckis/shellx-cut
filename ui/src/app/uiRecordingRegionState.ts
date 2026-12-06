import { safeSystemTextOrNull } from '../lib/safeSystemText'

export interface UiRecordingRegionState {
  available: boolean
  state: 'none' | 'choosing' | 'review' | 'selected' | 'recording'
  display_label: string | null
  width: number | null
  height: number | null
  refusal: string | null
}

/** Read only presentation facts; tickets and native identities never enter ui.state. */
export function readUiRecordingRegionState(documentRef: Pick<Document, 'querySelector'>): UiRecordingRegionState | null {
  const record = documentRef.querySelector<HTMLElement>('[data-cut-panel="record"]')
  if (!record) return null
  const control = documentRef.querySelector<HTMLElement>('[data-cut-rec-region-control]')
  const summary = documentRef.querySelector<HTMLElement>('[data-cut-rec-region-summary]')
    ?? documentRef.querySelector<HTMLElement>('[data-cut-rec-region-selection-summary]')
  const refusal = documentRef.querySelector<HTMLElement>('[data-cut-rec-region-refusal]')
    ?? documentRef.querySelector<HTMLElement>('[data-cut-rec-region-unavailable]')
  const state = control?.dataset.cutRecRegionState
  const positive = (text: string | undefined) => text && /^\d+$/.test(text) && Number.isSafeInteger(Number(text)) && Number(text) > 0 ? Number(text) : null
  return {
    available: record.dataset.cutRecRegionAvailable === 'true',
    state: record.dataset.cutRecRegionRecording === 'true' ? 'recording'
      : state === 'choosing' || state === 'review' || state === 'selected' ? state : 'none',
    display_label: safeSystemTextOrNull(summary?.dataset.cutRecRegionLabel, 80),
    width: positive(summary?.dataset.cutRecRegionWidth), height: positive(summary?.dataset.cutRecRegionHeight),
    refusal: safeSystemTextOrNull(refusal?.textContent),
  }
}
