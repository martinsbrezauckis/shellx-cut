import { useState } from 'react'
import { Button } from '../../ds/controls'
import { Dialog } from '../../ds/overlays'
import { TextField } from '../../ds/inputs'
import { Notice } from '../../ds/feedback'
import { useControl } from '../../lib/availability'
import { regionRectError, recordingRegionSummary, type RecordingRegionRect, type RecordingRegionSelection } from './recordingRegionSelection'
import type { RecordingSourcePreviewPresentation } from './recordingNativeSourcePreview'
import './regionPicker.css'

const FIELDS = ['left', 'top', 'width', 'height'] as const
const LABELS = { left: 'Left', top: 'Top', width: 'Width', height: 'Height' }
export interface RegionPickerOverlayProps {
  selection: RecordingRegionSelection
  preview: RecordingSourcePreviewPresentation
  previewError: string | null
  busy: boolean
  expiresIn: number
  onCancel: () => void
  onConfirm: () => void
  onAdjust: (rect: RecordingRegionRect) => void
}

/** Review real cropped pixels from the native owner, never a drawn desktop substitute. */
export function RegionPickerOverlay({ selection, preview, previewError, busy, expiresIn, onCancel, onConfirm, onAdjust }: RegionPickerOverlayProps) {
  const [draft, setDraft] = useState(() => Object.fromEntries(FIELDS.map(key => [key, String(selection.rect[key])])) as Record<typeof FIELDS[number], string>)
  const [error, setError] = useState<string | null>(null)
  const rect = Object.fromEntries(FIELDS.map(key => [key, Number(draft[key])])) as unknown as RecordingRegionRect
  const dirty = FIELDS.some(key => draft[key] !== String(selection.rect[key]))
  const use = useControl('record-region-use', { 'operation.running': busy, 'record.region-unapplied': dirty, 'record.region-preview-pending': !preview.frameUrl || Boolean(previewError) })
  const apply = useControl('record-region-apply', { 'operation.running': busy })
  const adjust = () => {
    const invalidText = FIELDS.find(key => !/^\d+$/.test(draft[key]))
    const problem = invalidText ? 'Use even whole pixels for position and size.' : regionRectError(rect, selection.pixelWidth, selection.pixelHeight)
    if (problem) {
      setError(problem)
      const field = invalidText ?? FIELDS.find(key => !Number.isSafeInteger(rect[key]) || rect[key] % 2 !== 0 || rect[key] < (key === 'width' || key === 'height' ? 32 : 0)) ?? 'width'
      document.querySelector<HTMLInputElement>(`[data-cut-rec-region-field="${field}"]`)?.focus()
      return
    }
    setError(null); onAdjust(rect)
  }
  return (
    <Dialog size="lg" title="Review the recording area" className="rec-region" data-cut-rec-region-picker
      data-cut-rec-region-state="selected" onClose={onCancel} closeProps={{ 'data-cut-action': 'record-region-cancel' }}
      footer={<>
        <Button variant="quiet" data-cut-action="record-region-cancel-footer" onClick={onCancel}>Cancel</Button>
        <Button variant="primary" data-cut-action="record-region-use" availability={use} onClick={onConfirm}>Use area</Button>
      </>}
    >
      <p className="rec-region__summary" data-cut-rec-region-selection-summary data-cut-rec-region-label={selection.displayLabel}
        data-cut-rec-region-width={selection.rect.width} data-cut-rec-region-height={selection.rect.height}>{recordingRegionSummary(selection)}</p>
      <div className="rec-region__preview" data-cut-rec-region-preview>
        {preview.frameUrl
          ? <img src={preview.frameUrl} alt="Live preview of only the selected recording area" data-cut-rec-region-preview-frame />
          : <p role="status">{previewError ? 'The area preview could not start. Check screen-recording permission and choose the area again.' : preview.detail}</p>}
      </div>
      <p className="rec-region__guidance">Only this fixed part of the display will be saved. It will not follow a window.</p>
      <div className="rec-region__fields">
        {FIELDS.map(key => <TextField key={key} label={`${LABELS[key]} (px)`} inputMode="numeric" value={draft[key]}
          data-cut-rec-region-field={key} invalid={Boolean(error)} aria-describedby={error ? 'cut-region-edit-error' : undefined}
          onChange={event => { setDraft(current => ({ ...current, [key]: event.target.value })); setError(null) }} />)}
      </div>
      <div className="rec-region__adjust">
        <Button size="sm" variant="secondary" data-cut-action="record-region-apply" availability={apply} onClick={adjust}>Apply position and size</Button>
        <span>Even pixels · at least 32 × 32 · one display</span>
      </div>
      {error && <Notice tone="error" id="cut-region-edit-error" data-cut-rec-region-edit-error>{error}</Notice>}
      <p className="rec-region__guidance" data-cut-rec-region-review-expiry>Choose again in {expiresIn}s if you have not started.</p>
    </Dialog>
  )
}
