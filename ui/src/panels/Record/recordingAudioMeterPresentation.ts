import { recordCardLabel, recordingNotice } from './recordingUiModel'
import type { ScreenRecordAudioMeter, ScreenRecordAudioMeterState } from '../../lib/clientResults'

export interface RecordingAudioMeterPresentation {
  selector: string
  label: string
  state: ScreenRecordAudioMeterState
  detail: string
  levelText: string | null
  fillPercent: number
  /** The level on the shared Meter's scale (dBFS, -60 to 0); null when the reading is not current. */
  levelDbfs: number | null
  live: boolean
  clipping: boolean
}

const DBFS_FLOOR = -60

function finiteDbfs(value: number | null): number | null {
  if (value === null || !Number.isFinite(value)) return null
  return Math.max(DBFS_FLOOR, Math.min(0, value))
}

function stateDetail(state: ScreenRecordAudioMeterState, detail?: string): string {
  if (detail) return recordingNotice(detail, stateDetail(state))
  switch (state) {
    case 'not_requested': return 'Not enabled for this recording.'
    case 'awaiting_samples': return 'Waiting for sound.'
    case 'stale': return 'The sound level has not updated. Check your audio source.'
    case 'device_lost': return 'The audio device stopped sending sound. Check its connection.'
    case 'stopped': return 'Audio delivery has stopped for this recording.'
    case 'unavailable': return 'Sound levels are unavailable for this recording.'
    case 'live': return 'Receiving sound.'
  }
}

/**
 * Maps only current server snapshots to a compact meter. A stale, terminal, or
 * malformed reading always becomes a zero-fill non-live presentation.
 */
export function recordingAudioMeterPresentation(
  source: 'microphone' | 'system_audio',
  meter: ScreenRecordAudioMeter,
): RecordingAudioMeterPresentation {
  const rmsDbfs = finiteDbfs(meter.rms_dbfs)
  const live = meter.state === 'live' && !meter.stale && rmsDbfs !== null
  const state = live ? 'live' : meter.state === 'live' ? 'stale' : meter.state
  // Fresh packets can carry silence. Use the same peak floor as Test computer sound.
  const quiet = live && source === 'system_audio' && meter.peak_dbfs !== null && Number.isFinite(meter.peak_dbfs)
    && meter.peak_dbfs < DBFS_FLOOR
  const fillPercent = live ? Math.round(((rmsDbfs - DBFS_FLOOR) / -DBFS_FLOOR) * 100) : 0
  return {
    selector: source === 'system_audio' ? 'system audio' : 'microphone',
    label: recordCardLabel(source),
    state,
    detail: quiet ? 'Silent or very quiet right now.' : stateDetail(state, meter.detail),
    levelText: quiet ? `< ${DBFS_FLOOR} dBFS` : live ? `${Math.round(rmsDbfs)} dBFS` : null,
    fillPercent,
    levelDbfs: live ? rmsDbfs : null,
    live,
    clipping: live && meter.clipping,
  }
}
