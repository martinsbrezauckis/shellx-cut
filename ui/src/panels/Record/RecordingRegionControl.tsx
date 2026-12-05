import { Button } from '../../ds/controls'
import { Notice } from '../../ds/feedback'
import { useControl } from '../../lib/availability'
import { configLockConditions, type RecordLock } from './recordLock'
import { recordingRegionSummary } from './recordingRegionSelection'
import type { RecordingRegionCapability, RecordingRegionRect } from './recordingRegionSelection'
import './regionPicker.css'

export interface RecordingRegionControlState {
  capability: RecordingRegionCapability
  selection: { displayLabel: string; rect: RecordingRegionRect } | null
  activeArea: { displayLabel: string; rect: RecordingRegionRect } | null
  confirmed: boolean
  busy: boolean
  reviewOpen: boolean
  refusal: string | null
  expiresIn: number
  choose: () => void | Promise<unknown>
}
export function RecordingRegionControl({ region, lock, paused = false }: { region: RecordingRegionControlState; lock: RecordLock | null; paused?: boolean }) {
  const choose = useControl('record-region-choose', { ...configLockConditions(lock), 'operation.running': region.busy, 'record.region-unsupported': !region.capability.available })
  const change = useControl('record-region-change', { ...configLockConditions(lock), 'operation.running': region.busy })
  const area = region.selection && region.confirmed ? region.selection : lock === 'recording' ? region.activeArea : null
  return (
    <div className="rec-region-control" data-cut-rec-region-control
      data-cut-rec-region-availability={region.capability.available ? 'available' : 'unavailable'}
      data-cut-rec-region-state={region.busy ? 'choosing' : region.reviewOpen ? 'review' : region.confirmed ? 'selected' : 'none'}>
      {area ? <>
        <div className="rec-region-control__facts">
          <strong data-cut-rec-region-summary data-cut-rec-region-label={area.displayLabel}
            data-cut-rec-region-width={area.rect.width} data-cut-rec-region-height={area.rect.height}>{recordingRegionSummary(area)}</strong>
          {lock === 'recording' ? <span>This area stays fixed until Stop.</span> : <span data-cut-rec-region-expiry>{paused ? 'Resume' : 'Start'} within {region.expiresIn}s, or choose the area again.</span>}
        </div>
        <Button size="sm" variant="quiet" data-cut-action="record-region-change" availability={change} busy={region.busy} onClick={region.choose}>Change area</Button>
      </> : <>
        <Button size="sm" variant="secondary" data-cut-action="record-region-choose" availability={choose} busy={region.busy} onClick={region.choose}>Choose area</Button>
        {!region.busy && !region.refusal && <span>Drag or use the keyboard in the desktop picker.</span>}
      </>}
      {region.refusal && <Notice tone="warning" className="rec-region-control__refusal" data-cut-rec-region-refusal data-cut-rec-region-expiry>{region.refusal}</Notice>}
    </div>
  )
}
