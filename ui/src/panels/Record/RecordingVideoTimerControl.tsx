import { Availability, AvailabilityGroup, availabilitySentence, useControl } from '../../lib/availability'
import type { GreyConditions } from '../../lib/availability'
import { useEffect, useState } from 'react'
import { Button, Segmented } from '../../ds/controls'
import { TextField } from '../../ds/inputs'
import { Notice } from '../../ds/feedback'
import {
  RECORDING_TIMER_PRESET_MINUTES,
  recordingSceneTimerLabel,
  recordingTimerClock,
  recordingTimerDraft,
  type RecordingSceneTimer,
  type RecordingSceneTimerAction,
  type RecordingSceneTimerKind,
} from './recordingScenes'
import { recordingNotice } from './recordingUiModel'
import type { RecordingSceneTimerStatus } from './useRecordingScenes'
import { liveLockConditions, type RecordLock } from './recordLock'

interface RecordingVideoTimerControlProps {
  timer: RecordingSceneTimer
  status: RecordingSceneTimerStatus
  recording: boolean
  /** Today's one busy flag of a page that passes no `lock` yet. */
  disabled?: boolean
  lock?: RecordLock | null
  /** Pause and resume is on for the next recording: the page's group replaces this tab first; this one keeps it honest on its own. */
  pauseOn?: boolean
  onTurnOffPause?: () => void
  /** Legacy: a page that still passes the Pause reason as a string means `pauseOn`. */
  unavailableReason?: string | null
  liveSupported: boolean
  onTimerChange: (timer: RecordingSceneTimer) => void
  onTimerControl: (action: RecordingSceneTimerAction) => void
}

/** The live buttons with no state of their own. One literal id each: the check and the coverage audit read them as text. */
function ResetTimerButton({ conditions, run }: { conditions: GreyConditions; run: () => void }) {
  const answer = useControl('record-video-timer-reset', conditions)
  return <Button size="sm" data-cut-action="record-video-timer-reset" data-cut-rec-video-timer-action="reset" availability={answer} onClick={run}>Reset</Button>
}
function RestartTimerButton({ conditions, run }: { conditions: GreyConditions; run: () => void }) {
  const answer = useControl('record-video-timer-restart', conditions)
  return <Button size="sm" data-cut-action="record-video-timer-restart" data-cut-rec-video-timer-action="restart" availability={answer} onClick={run}>Restart</Button>
}
function EndTimerButton({ conditions, run }: { conditions: GreyConditions; run: () => void }) {
  const answer = useControl('record-video-timer-end', conditions)
  return <Button size="sm" data-cut-action="record-video-timer-end" data-cut-rec-video-timer-action="end" availability={answer} onClick={run}>End timer</Button>
}

/** Pause and Resume are ONE button that flips (the capture's own Pause works that way); both ids stay as literals. */
function PauseResumeTimerButton({ paused, conditions, run }: { paused: boolean; conditions: GreyConditions; run: (action: 'pause' | 'resume') => void }) {
  return paused
    ? <ResumeTimerButton conditions={conditions} run={() => run('resume')} />
    : <PauseTimerButton conditions={conditions} run={() => run('pause')} />
}
function PauseTimerButton({ conditions, run }: { conditions: GreyConditions; run: () => void }) {
  const answer = useControl('record-video-timer-pause', conditions)
  return <Button size="sm" data-cut-action="record-video-timer-pause" data-cut-rec-video-timer-action="pause" availability={answer} onClick={run}>Pause timer</Button>
}
function ResumeTimerButton({ conditions, run }: { conditions: GreyConditions; run: () => void }) {
  const answer = useControl('record-video-timer-resume', conditions)
  return <Button size="sm" data-cut-action="record-video-timer-resume" data-cut-rec-video-timer-action="resume" availability={answer} onClick={run}>Resume timer</Button>
}

/** Mode, presets, duration and Apply: drawn only while no recording runs. */
function TimerSetup({ timer, live, onTimerChange }: { timer: RecordingSceneTimer; live: GreyConditions; onTimerChange: (timer: RecordingSceneTimer) => void }) {
  const [draftKind, setDraftKind] = useState<RecordingSceneTimerKind>(timer.kind)
  const [draftClock, setDraftClock] = useState(timer.kind === 'countdown' ? recordingTimerClock(timer.duration_ms) : '05:00')
  const [draftError, setDraftError] = useState<string | null>(null)
  const mode = useControl('record-video-timer-mode', live)
  const preset = useControl('record-video-timer-preset', live)
  const clock = useControl('rec-video-timer-clock', live)
  const applyAnswer = useControl('rec-video-timer-apply', live)

  useEffect(() => {
    setDraftKind(timer.kind)
    if (timer.kind === 'countdown') setDraftClock(recordingTimerClock(timer.duration_ms))
    setDraftError(null)
  }, [timer])

  const apply = () => {
    const result = recordingTimerDraft(draftKind, draftClock)
    if (result.error || !result.timer) {
      setDraftError(result.error)
      return
    }
    setDraftError(null)
    onTimerChange(result.timer)
  }

  return (
    <>
      <Segmented
        label="Video timer mode"
        variant="wrap"
        mode="toggle"
        size="sm"
        value={draftKind}
        onChange={(kind) => { setDraftKind(kind as RecordingSceneTimerKind); setDraftError(null) }}
        options={(['off', 'elapsed', 'countdown'] as const).map((kind) => ({
          value: kind,
          label: kind === 'off' ? 'Off' : kind === 'elapsed' ? 'Count up' : 'Count down',
          availability: mode,
          props: { 'data-cut-action': 'record-video-timer-mode', 'data-cut-rec-video-timer-mode': kind },
        }))}
      />
      <Notice tone="neutral" live="off" className="rec-settings-tabs__note" data-cut-rec-video-timer-current>Active on-video timer: {recordingSceneTimerLabel(timer)}</Notice>
      {draftKind === 'countdown' && (
        <div className="rec-video-timer__duration">
          <span className="rec-studio-controls__label">Count down duration</span>
          <Segmented
            label="Suggested countdown durations"
            variant="wrap"
            mode="toggle"
            size="sm"
            value={RECORDING_TIMER_PRESET_MINUTES.map((minutes) => String(minutes)).find((minutes) => draftClock === recordingTimerClock(Number(minutes) * 60_000)) ?? null}
            onChange={(minutes) => { setDraftClock(recordingTimerClock(Number(minutes) * 60_000)); setDraftError(null) }}
            options={RECORDING_TIMER_PRESET_MINUTES.map((minutes) => ({
              value: String(minutes),
              label: `${minutes} min`,
              availability: preset,
              props: { 'data-cut-action': 'record-video-timer-preset', 'data-cut-rec-video-timer-preset': String(minutes) },
            }))}
          />
          <TextField
            label="Duration · MM:SS or HH:MM:SS"
            inputMode="numeric"
            autoComplete="off"
            spellCheck={false}
            maxLength={8}
            value={draftClock}
            placeholder="05:00"
            invalid={Boolean(draftError)}
            availability={clock}
            data-cut-action="rec-video-timer-clock"
            data-cut-rec-video-timer-clock
            onChange={(event) => { setDraftClock(event.target.value); setDraftError(null) }}
            onKeyDown={(event) => { if (event.key === 'Enter') { event.preventDefault(); apply() } }}
          />
        </div>
      )}
      <Button size="sm" className="rec-video-timer__apply" data-cut-action="rec-video-timer-apply" data-cut-rec-video-timer-apply availability={applyAnswer} onClick={apply}>Apply timer</Button>
      <Notice tone={draftError ? 'error' : 'neutral'} live={draftError ? 'assertive' : 'off'} className="rec-settings-tabs__note" data-cut-rec-video-timer-draft={draftError ? 'invalid' : 'pending'}>
        {draftError ?? 'Changes take effect for the next recording after Apply or Enter.'}
      </Notice>
    </>
  )
}

/** The live buttons: drawn only while a recording runs and the timer can change. */
function TimerLive({ timer, status, live, onTimerControl }: {
  timer: RecordingSceneTimer
  status: RecordingSceneTimerStatus
  live: GreyConditions
  onTimerControl: (action: RecordingSceneTimerAction) => void
}) {
  // A recorder answer under a second is not greyed: a second press is ignored while it runs.
  const send = (action: RecordingSceneTimerAction) => { if (status.state !== 'switching') onTimerControl(action) }
  const ended = status.state === 'ended'
  const paused = status.state === 'paused'
  const hasTimer = timer.kind !== 'off'
  const stoppable = { ...live, 'record.timer-ended': ended }
  return (
    <>
      <span className="rec-studio-controls__label">While recording · video timer only</span>
      <AvailabilityGroup id="record-timer-live" blocked="replace" conditions={{ 'record.timer-off-live': !hasTimer }}>
        <div className="rec-video-timer__actions" data-cut-action="record-live-timer-actions" role="group" aria-label="Live video timer">
          <PauseResumeTimerButton paused={paused} conditions={stoppable} run={send} />
          <ResetTimerButton conditions={live} run={() => send('reset')} />
          <RestartTimerButton conditions={live} run={() => send('restart')} />
          <EndTimerButton conditions={stoppable} run={() => send('end')} />
        </div>
      </AvailabilityGroup>
    </>
  )
}

/** Video overlay timing is separate from the capture length and capture Pause. */
export function RecordingVideoTimerControl({
  timer,
  status,
  recording,
  disabled = false,
  lock,
  pauseOn,
  onTurnOffPause,
  unavailableReason,
  liveSupported,
  onTimerChange,
  onTimerControl,
}: RecordingVideoTimerControlProps) {
  const live = liveLockConditions(lock, disabled)
  const pausing = pauseOn ?? Boolean(unavailableReason)
  return (
    <div className="rec-video-timer" data-cut-rec-video-timer={timer.kind}>
      <Availability rule="record.live-timer" replacement={<Notice tone="neutral" live="off" className="rec-settings-tabs__note">{availabilitySentence('record.live-timer')}</Notice>}>
      <AvailabilityGroup id="record-timer-mode" blocked="replace" conditions={{ 'record.pause-on': pausing }} onNext={onTurnOffPause}>
      {!recording ? (
        <AvailabilityGroup id="record-timer-setup" blocked="grey" conditions={live} linePlace="end">
          <TimerSetup timer={timer} live={live} onTimerChange={onTimerChange} />
        </AvailabilityGroup>
      ) : (
        <AvailabilityGroup id="record-timer-fixed" blocked="replace" conditions={{ 'record.timer-fixed': !liveSupported }}>
          <TimerLive timer={timer} status={status} live={live} onTimerControl={onTimerControl} />
        </AvailabilityGroup>
      )}
      </AvailabilityGroup>
      </Availability>
      <Notice tone="neutral" className="rec-settings-tabs__note" data-cut-rec-video-timer-state={status.state}>{recordingNotice(status.message, 'The timer change was not saved. Try again.')}</Notice>
      <Notice tone="neutral" live="off" className="rec-settings-tabs__note">Reaching zero does not stop recording. Capture length and the start countdown are separate settings.</Notice>
    </div>
  )
}
