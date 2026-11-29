import { AvailabilityGroup, useControl } from '../../lib/availability'
import { Segmented } from '../../ds/controls'
import { Notice } from '../../ds/feedback'
import {
  RECORDING_COUNTDOWN_CHOICES,
  type RecordingCountdownSeconds,
} from './recordingCountdown'
import { configLockConditions, type RecordLock } from './recordLock'

interface RecordingCountdownControlProps {
  value: RecordingCountdownSeconds
  /** Today's one busy flag of a page that passes no `lock` yet. */
  disabled?: boolean
  lock?: RecordLock | null
  onValueChange: (seconds: RecordingCountdownSeconds) => void
}

/** A small preflight choice, deliberately kept in the existing setup scan path. */
export function RecordingCountdownControl(props: RecordingCountdownControlProps) {
  // The page's own group (when it has one) answers first; this one keeps the control honest on its own.
  return (
    <AvailabilityGroup id="record-countdown-lock" blocked="grey" conditions={configLockConditions(props.lock, props.disabled ?? false)} linePlace="end">
      <CountdownChoices {...props} />
    </AvailabilityGroup>
  )
}

function CountdownChoices({ value, disabled = false, lock, onValueChange }: RecordingCountdownControlProps) {
  const choice = useControl('record-countdown-choice', configLockConditions(lock, disabled))
  return (
    <div className="rec__field rec__field--countdown" data-cut-rec-countdown-control>
      <span className="rec__label">Countdown</span>
      <Segmented
        label="Recording countdown"
        variant="wrap"
        mode="toggle"
        size="sm"
        value={String(value)}
        onChange={(next) => onValueChange(Number(next) as RecordingCountdownSeconds)}
        options={RECORDING_COUNTDOWN_CHOICES.map((seconds) => ({
          value: String(seconds),
          label: seconds === 0 ? 'Off' : `${seconds}s`,
          availability: choice,
          props: { 'data-cut-action': 'record-countdown-choice', 'data-cut-rec-countdown': seconds === 0 ? 'off' : String(seconds) },
        }))}
      />
      <Notice tone="neutral" live="off" className="rec__source-note" data-cut-rec-countdown-note>
        Starts after the count so you can switch to the app you want to record.
      </Notice>
    </div>
  )
}
