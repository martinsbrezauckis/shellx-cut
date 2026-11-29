import { AvailabilityGroup, useControl } from '../../lib/availability'
import { Segmented } from '../../ds/controls'
import { Notice } from '../../ds/feedback'
import { recordingNotice } from './recordingUiModel'
import type { RecordingCadence } from './recordingCadence'
import {
  finalQualityLabel,
  OUTPUT_SIZES,
  QUALITY_PROFILES,
  type RecordingOutputSize,
  type RecordingQualityCapability,
  type RecordingQualityProfile,
  type RecordingQualityResolution,
} from './recordingQuality'
import { configLockConditions, type RecordLock } from './recordLock'

interface RecordingQualityControlProps {
  capability: RecordingQualityCapability
  outputSize: RecordingOutputSize
  profile: RecordingQualityProfile
  resolution: RecordingQualityResolution | null
  cadence: RecordingCadence | null
  /** Today's one busy flag of a page that passes no `lock` yet. */
  disabled?: boolean
  lock?: RecordLock | null
  /** Pause and resume is on: the page replaces this control with its sentence; kept for a page that still passes the reason. */
  unavailableReason?: string | null
  onOutputSizeChange: (value: RecordingOutputSize) => void
  onProfileChange: (value: RecordingQualityProfile) => void
}

/** Compact novice choices; the actual dimensions remain final-verifier facts. */
export function RecordingQualityControl(props: RecordingQualityControlProps) {
  // The page's own group (when it has one) answers first; this one keeps the control honest on its own.
  return (
    <AvailabilityGroup id="record-quality-lock" blocked="grey" conditions={configLockConditions(props.lock, (props.disabled ?? false) || Boolean(props.unavailableReason))} linePlace="end">
      <QualityChoices {...props} />
    </AvailabilityGroup>
  )
}

function QualityChoices({
  capability,
  outputSize,
  profile,
  resolution,
  cadence,
  disabled = false,
  lock,
  unavailableReason,
  onOutputSizeChange,
  onProfileChange,
}: RecordingQualityControlProps) {
  const sizes = OUTPUT_SIZES.filter((value) => capability.output_sizes.includes(value))
  const profiles = QUALITY_PROFILES.filter((value) => capability.profiles.includes(value))
  const config = configLockConditions(lock, disabled || Boolean(unavailableReason))
  const size = useControl('record-quality-size', config)
  const quality = useControl('record-quality-profile', config)
  return (
    <div className="rec__field rec__field--quality" data-cut-rec-quality-control>
      <span className="rec__label">Quality</span>
      <div className="rec__quality-controls">
        <Segmented
          label="Recording output size"
          variant="wrap"
          mode="toggle"
          size="sm"
          value={outputSize}
          onChange={(value) => onOutputSizeChange(value as RecordingOutputSize)}
          data-cut-rec-quality-size
          options={sizes.map((value) => ({
            value,
            label: value === 'source' ? 'Source' : value,
            availability: size,
            props: { 'data-cut-action': 'record-quality-size', 'data-cut-rec-quality-size': value },
          }))}
        />
        <Segmented
          label="Recording quality profile"
          variant="wrap"
          mode="toggle"
          size="sm"
          value={profile}
          onChange={(value) => onProfileChange(value as RecordingQualityProfile)}
          data-cut-rec-quality-profile
          options={profiles.map((value) => ({
            value,
            label: value === 'standard' ? 'Standard' : 'High',
            availability: quality,
            props: { 'data-cut-action': 'record-quality-profile', 'data-cut-rec-quality-profile': value },
          }))}
        />
        <Notice tone="neutral" live="off" className="rec__source-note" data-cut-rec-quality-summary>
          {recordingNotice(unavailableReason ?? (resolution ? finalQualityLabel(resolution, cadence) : 'Final dimensions are verified after recording.'), 'Quality settings are unavailable for this recording setup.')}
        </Notice>
      </div>
    </div>
  )
}
