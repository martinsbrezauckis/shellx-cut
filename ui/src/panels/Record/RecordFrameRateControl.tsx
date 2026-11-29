import { useRef } from 'react'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { Button, Segmented } from '../../ds/controls'
import { Disclosure } from '../../ds/containers'
import { NumberField } from '../../ds/inputs'
import {
  parseRecordingFrameRate,
  recordingFrameRateDraftError,
  recordingFrameRateReason,
  RECORDING_FRAME_RATE_MAX,
  RECORDING_FRAME_RATE_MIN,
  RECORDING_FRAME_RATE_PRESETS,
} from './recordingFrameRate'
import { configLockConditions, type RecordLock } from './recordLock'

interface RecordFrameRateControlProps {
  value: number
  customValue: string
  /** Today's one busy flag of a page that passes no `lock` yet. */
  disabled?: boolean
  lock?: RecordLock | null
  onValueChange: (value: number) => void
  onCustomValueChange: (value: string) => void
}

function frameRateLabel(value: number): string {
  return String(value)
}

export function RecordFrameRateControl(props: RecordFrameRateControlProps) {
  // The page's own group (when it has one) answers first; this one keeps the control honest on its own.
  return (
    <AvailabilityGroup id="record-fps-lock" blocked="grey" conditions={configLockConditions(props.lock, props.disabled ?? false)} linePlace="end">
      <FrameRateChoices {...props} />
    </AvailabilityGroup>
  )
}

function FrameRateChoices({
  value,
  customValue,
  disabled = false,
  lock,
  onValueChange,
  onCustomValueChange,
}: RecordFrameRateControlProps) {
  const field = useRef<HTMLInputElement | null>(null)
  const customError = customValue.trim() ? recordingFrameRateReason(customValue) : null
  const draftError = recordingFrameRateDraftError(customValue, value)
  const config = configLockConditions(lock, disabled)
  const preset = useControl('record-fps-preset', config)
  const custom = useControl('rec-fps-custom-input', config)
  // An empty box greys Apply with the common sentence; a wrong number does not: Apply points to the box, whose error is on screen.
  const apply = useControl('rec-fps-apply', { ...config, 'field.required-missing': !customValue.trim() })

  const choosePreset = (frameRate: number) => {
    onCustomValueChange('')
    onValueChange(frameRate)
  }

  const applyCustomValue = () => {
    const parsed = parseRecordingFrameRate(customValue)
    if (parsed !== null) onValueChange(parsed)
    else field.current?.focus()
  }

  return (
    <div className="rec__field rec__field--fps" data-cut-rec-fps-control>
      <span className="rec__label">Frame rate</span>
      <Segmented
        label="Common recording frame rates"
        variant="wrap"
        mode="toggle"
        size="sm"
        value={String(value)}
        onChange={(next) => choosePreset(Number(next))}
        options={RECORDING_FRAME_RATE_PRESETS.map((frameRate) => ({
          value: String(frameRate),
          label: String(frameRate),
          availability: preset,
          props: { 'data-cut-action': 'record-fps-preset', 'data-cut-rec-fps': String(frameRate), 'aria-label': `${frameRate} FPS` },
        }))}
      />
      <Disclosure
        variant="details"
        title="Advanced frame rate"
        keepMounted
        data-cut-action="record-fps-advanced-toggle"
        containerProps={{ 'data-cut-rec-fps-advanced': '' }}
      >
        <div className="rec__fps-advanced-body" data-cut-rec-fps-custom>
          <NumberField
            ref={field}
            label="Custom"
            unit="FPS"
            placeholder="FPS"
            min={RECORDING_FRAME_RATE_MIN}
            max={RECORDING_FRAME_RATE_MAX}
            step={1}
            outOfRange="reject"
            value={customValue.trim() !== '' && Number.isFinite(Number(customValue)) ? Number(customValue) : null}
            invalid={Boolean(customError)}
            availability={custom}
            data-cut-action="rec-fps-custom-input"
            data-cut-rec-fps-custom-input
            aria-label="Custom recording frame rate in FPS"
            aria-describedby="cut-rec-fps-status"
            onDraftChange={onCustomValueChange}
            onCommit={(next) => onValueChange(next)}
          />
          <Button size="sm" data-cut-action="rec-fps-apply" data-cut-rec-fps-apply availability={apply} onClick={applyCustomValue}>Apply frame rate</Button>
        </div>
      </Disclosure>
      <p
        id="cut-rec-fps-status"
        className={`rec__fps-status${customError ? ' rec__fps-status--error' : ''}`}
        data-cut-rec-fps-current={frameRateLabel(value)}
        data-cut-rec-fps-error={customError ? 'true' : 'false'}
        role={customError ? 'alert' : 'status'}
      >
        {customError
          ? `${customError} Requested ${frameRateLabel(value)} FPS remains selected.`
          : draftError
            ? `${customValue.trim()} FPS entered. ${draftError} Requested ${frameRateLabel(value)} FPS remains selected.`
          : `Requested ${frameRateLabel(value)} FPS. Custom accepts whole numbers ${RECORDING_FRAME_RATE_MIN}–${RECORDING_FRAME_RATE_MAX} after Apply.`}
      </p>
    </div>
  )
}
