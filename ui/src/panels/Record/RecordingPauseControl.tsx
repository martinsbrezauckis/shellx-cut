import { Availability, useControl, type ControlAnswer } from '../../lib/availability'
import { Button, Switch } from '../../ds/controls'
import { Notice } from '../../ds/feedback'
import type { RecordingPauseCapability, RecordingPauseState } from './recordingPause'
import { configLockConditions, type RecordLock } from './recordLock'

interface RecordingPauseControlProps {
  /** Setup exposes admission; live mode renders the acknowledged action only. */
  mode?: 'setup' | 'live'
  capability: RecordingPauseCapability
  enabled: boolean
  state: RecordingPauseState
  message: string
  /** Today's one busy flag of a page that passes no `lock` yet. */
  disabled?: boolean
  lock?: RecordLock | null
  /** Live strip: the page's answer when the button cannot run for a moment (a greyed button with its reason). */
  availability?: ControlAnswer
  onEnabled: (enabled: boolean) => void
  onControl: () => void
}

function PauseResumeButton({
  state, compact, availability, onControl,
}: {
  state: RecordingPauseState
  compact: boolean
  availability?: ControlAnswer
  onControl: () => void
}) {
  const switching = state === 'pausing' || state === 'resuming'
  const isPaused = state === 'paused' || state === 'resuming'
  const unknown = state === 'unknown'
  const stateAvailability = useControl('record-pause-resume', { 'record.pause-checking': switching, 'record.pause-unknown': unknown })
  const action = isPaused ? 'Resume' : 'Pause'
  // Its own work (Pausing, Resuming) is the button's busy state: a second press is ignored while it runs.
  return (
    <Button
      className="rec-pause__action"
      data-cut-action="record-pause-resume"
      busy={switching}
      availability={switching || unknown ? stateAvailability : availability}
      icon={switching || unknown ? undefined : <span aria-hidden="true">{isPaused ? '▶' : 'Ⅱ'}</span>}
      onClick={onControl}
    >
      {unknown ? 'Pause / Resume' : switching ? (state === 'pausing' ? 'Pausing…' : 'Resuming…') : `${action}${compact ? '' : ' recording'}`}
    </Button>
  )
}

/** One novice opt-in plus one live Pause/Resume action, both capability-gated. */
export function RecordingPauseControl({
  mode = 'setup',
  capability,
  enabled,
  state,
  message,
  disabled = false,
  lock,
  availability,
  onEnabled,
  onControl,
}: RecordingPauseControlProps) {
  const switching = state === 'pausing' || state === 'resuming'
  const recording = state === 'recording' || state === 'paused' || state === 'unknown' || switching
  if (mode === 'live') {
    if (!recording) return null
    return (
      <div className="rec-pause rec-pause--live-only" data-cut-rec-pause-state={state}>
        <span className="rec-pause__live-status" data-cut-rec-pause-status role="status">{message}</span>
        <Availability rule="record.pause"><PauseResumeButton state={state} compact availability={availability} onControl={onControl} /></Availability>
      </div>
    )
  }

  return <PauseSetup capability={capability} enabled={enabled} recording={recording} disabled={disabled} lock={lock} onEnabled={onEnabled} />
}

/** The setup row only: its answer is held in the registry only while it is drawn. */
function PauseSetup({ capability, enabled, recording, disabled, lock, onEnabled }: {
  capability: RecordingPauseCapability
  enabled: boolean
  recording: boolean
  disabled: boolean
  lock?: RecordLock | null
  onEnabled: (enabled: boolean) => void
}) {
  const enable = useControl('record-pause-enable', {
    ...configLockConditions(lock, disabled || recording),
    'record.pause-unsupported': !capability.supported,
  })
  return (
    <Availability rule="record.pause">
    <div className="rec-pause" data-cut-rec-pause-supported={capability.supported ? 'true' : 'false'}>
      <div data-cut-rec-pause-enable>
        <Switch
          label="Pause and resume this recording"
          hint="Turning this on switches off the camera, the video timer, quality choices, keystrokes and Window recording."
          data-cut-action="record-pause-enable"
          checked={enabled}
          availability={enable}
          onChange={(event) => onEnabled(event.target.checked)}
        />
      </div>
      <Notice tone="neutral" live="off" className="rec__source-note" data-cut-rec-pause-detail>{capability.detail}</Notice>
      {enabled && !recording && (
        <Notice tone="warning" live="off" className="rec__source-note" data-cut-rec-pause-constraints>
          Uses one exact display at a whole-number frame rate.
        </Notice>
      )}
    </div>
    </Availability>
  )
}
