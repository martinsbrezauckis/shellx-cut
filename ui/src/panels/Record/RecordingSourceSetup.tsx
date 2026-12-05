import {
  RecordingSourceControl,
  type MonitorInfo,
  type WindowInfo,
} from './RecordingSourceControl'
import type { RecordingSourceKind } from './regionPickerModel'
import type { RecordingRegionCapability } from './recordingRegionSelection'
import type { RecordLock } from './recordLock'

export interface RecordingSourceSetupSelection {
  readonly sourceKind: RecordingSourceKind
  readonly monitors: readonly MonitorInfo[]
  readonly monitorIdx: number | null
  readonly windows: readonly WindowInfo[]
  readonly windowTargetId: string | null
  readonly selectedWindowMissing: boolean
  readonly portalChoiceKind?: 'display' | 'window' | null
}

interface RecordingSourceSetupProps {
  readonly selection: RecordingSourceSetupSelection
  readonly lock: RecordLock | null
  readonly pauseEnabled: boolean
  readonly onRefreshStatus?: () => void
  readonly windowCaptureSupported: boolean
  readonly regionCapability: RecordingRegionCapability
  readonly onRefresh: () => void | Promise<unknown>
  readonly onSourceKindChange: (source: RecordingSourceKind) => void
  readonly onMonitorChange: (index: number) => void
  readonly onWindowChange: (id: string | null) => void
}

/** The one Screen and sound source selector. Preview starts in the Studio image. */
export function RecordingSourceSetup({
  selection, lock, pauseEnabled, onRefreshStatus, windowCaptureSupported, regionCapability, onRefresh, onSourceKindChange,
  onMonitorChange, onWindowChange,
}: RecordingSourceSetupProps) {
  return (
    <div className="rec__field rec__field--source">
      <span className="rec__label">Source</span>
      <RecordingSourceControl
        {...selection}
        lock={lock}
        pauseOn={pauseEnabled}
        onRefreshStatus={onRefreshStatus}
        allowWindow={windowCaptureSupported}
        windowCaptureSupported={windowCaptureSupported}
        regionCapability={regionCapability}
        onRefresh={onRefresh}
        onSourceKindChange={onSourceKindChange}
        onMonitorChange={onMonitorChange}
        onWindowChange={onWindowChange}
      />
    </div>
  )
}
