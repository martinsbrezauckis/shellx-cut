import { usesNativeDevicePoll } from './recordDoctorRead'
import { recordingNotice } from './recordingUiModel'
import { Availability, AvailabilityGroup, useControl } from '../../lib/availability'
import type { GreyConditions } from '../../lib/availability'
import { Button, Switch } from '../../ds/controls'
import { Meter, Notice } from '../../ds/feedback'
import { Select } from '../../ds/inputs'
import { configLockConditions, soundLockConditions, type RecordLock } from './recordLock'
import { useCallback, useEffect, useRef, useState } from 'react'
import { callVerb } from '../../lib/client'
import { openPermissionSettings, type PermissionSettingsReply } from '../../lib/tauri'
import { microphoneProblemText, type MicrophoneProblem } from '../../app/microphoneMessages'

interface MicWarm {
  live: boolean
  peak_dbfs?: number
  supported: boolean
  selection_unavailable?: boolean
  skipped?: 'recording'
  message?: string
}

interface PublicMicrophone { token: string; label: string }
type MicrophoneBlocked = MicrophoneProblem
interface MicrophoneSelection {
  mode: 'system_default' | 'selected'
  label?: string
  status: 'ready' | 'unavailable' | 'system_default_only' | 'recovered_corruption'
}

interface Props {
  audio: boolean
  /** Today's one busy flag of a page that passes no `lock` yet. */
  disabled?: boolean
  /** Why the settings cannot change now (from the page, `recordLockOf`). */
  lock?: RecordLock | null
  pausedChoice?: { value?: string; onChange: (value: string) => void }
  onStopRecording?: () => void
  /** Opens the system's microphone privacy page (default: the shell's own route; a test passes its own). */
  onOpenPrivacySettings?: () => Promise<PermissionSettingsReply>
  /** The system-audio test runs: the microphone input and this test wait for it. */
  otherTestRunning?: boolean
  polledBlock?: MicrophoneBlocked | null
  /** Browser devicechange is allowed to refresh only in this phase. */
  idle: boolean
  /** Explicit Refresh sources also refreshes this independent doctor read. */
  refreshSequence: number
  onAudioChange: (audio: boolean) => void
  onTestingChange: (testing: boolean) => void
}

type TestState =
  | { kind: 'idle' }
  | { kind: 'testing' }
  | { kind: 'result'; result: MicWarm }
  | { kind: 'error'; detail: string }

function statusFor(state: TestState): string {
  if (state.kind === 'testing') return 'Listening for your voice for a moment…'
  if (state.kind === 'error') return state.detail
  if (state.kind !== 'result') return 'Test opens the selected input or OS System Default briefly. No audio is saved.'
  const { result } = state
  if (!result.supported) return 'This recorder build has no microphone input backend.'
  if (result.selection_unavailable) return 'Selected microphone is unavailable. Choose another microphone or System Default.'
  if (result.skipped === 'recording') return 'Microphone test is unavailable while recording.'
  if (!result.live) return result.message ?? 'No microphone signal arrived. Check access, your OS input, then test again.'
  return typeof result.peak_dbfs === 'number'
    ? `Ready — peak ${result.peak_dbfs} dBFS.`
    : 'Ready — no measurable signal yet.'
}

/** Each answer is read where its control is drawn, inside the microphone group, so a greyed group greys it. */
function MicSwitch({ config, audio, onAudioChange }: { config: GreyConditions; audio: boolean; onAudioChange: (audio: boolean) => void }) {
  const toggle = useControl('rec-audio-toggle-input', config)
  return (
    <Switch
      label="Capture microphone audio"
      data-cut-rec-audio-toggle-input
      data-cut-action="rec-audio-toggle-input"
      checked={audio}
      availability={toggle}
      onChange={(event) => onAudioChange(event.target.checked)}
    />
  )
}

function MicTestButton({ sound, testing, onTest }: { sound: GreyConditions; testing: boolean; onTest: () => void }) {
  const test = useControl('record-mic-test', sound)
  return (
    <Button size="sm" data-cut-action="record-mic-test" busy={testing} availability={test} onClick={onTest}>
      {testing ? 'Testing…' : 'Test microphone'}
    </Button>
  )
}

function MicChoice({ sound, selection, microphones, onChoose, draftValue }: {
  sound: GreyConditions
  selection: MicrophoneSelection
  microphones: PublicMicrophone[]
  onChoose: (value: string) => void
  draftValue?: string
}) {
  const choice = useControl('record-microphone-choice', sound)
  return (
    <div className="rec__mic-input-device">
      <Select
        label="Input"
        inline
        size="sm"
        fit="widest"
        value={draftValue ?? (selection.mode === 'selected' ? '__selected__' : 'system_default')}
        options={[
          { value: 'system_default', label: 'System Default' },
          ...(selection.mode === 'selected' ? [{ value: '__selected__', label: selection.label ?? 'Selected microphone unavailable' }] : []),
          ...microphones.map((microphone) => ({ value: microphone.token, label: microphone.label })),
        ]}
        availability={choice}
        data-cut-rec-mic-selection={selection.mode}
        data-cut-action="record-microphone-choice"
        onChange={(value) => { if (value !== '__selected__') onChoose(value) }}
      />
    </div>
  )
}

/** Public Record control: tokens + sanitized labels only, never native identity. */
export function MicInputControl({ audio, disabled = false, lock, pausedChoice, onStopRecording, onOpenPrivacySettings = () => openPermissionSettings('microphone'), otherTestRunning = false, polledBlock, idle, refreshSequence, onAudioChange, onTestingChange }: Props) {
  const [state, setState] = useState<TestState>({ kind: 'idle' })
  const [microphones, setMicrophones] = useState<PublicMicrophone[]>([])
  const [selection, setSelection] = useState<MicrophoneSelection>({ mode: 'system_default', status: 'ready' })
  const [selectionBlock, setBlocked] = useState<MicrophoneBlocked | null>(null)
  const blocked = idle && polledBlock !== undefined ? polledBlock : selectionBlock
  const [privacyLine, setPrivacyLine] = useState<string | null>(null)
  const requestId = useRef(0)
  const previousAudio = useRef(audio)

  const refreshSelection = useCallback(async () => {
    // The microphone list needs no screen read or capture check.
    const response = await callVerb('screen_record.doctor', { mode: 'microphone' })
    if (!response.ok || !response.result) return
    const result = response.result as {
      microphones?: PublicMicrophone[]
      microphone_selection?: MicrophoneSelection
      microphone_blocked?: MicrophoneBlocked | null
    }
    setBlocked(result.microphone_blocked ?? null)
    setMicrophones(result.microphones ?? [])
    setSelection(result.microphone_selection ?? { mode: 'system_default', status: 'ready' })
  }, [])

  useEffect(() => { void refreshSelection() }, [refreshSelection, refreshSequence])
  useEffect(() => () => {
    requestId.current += 1
    onTestingChange(false)
  }, [onTestingChange])

  const testMicrophone = useCallback(async () => {
    const id = ++requestId.current
    setState({ kind: 'testing' })
    onTestingChange(true)
    try {
      const response = await callVerb('screen_record.doctor', { mode: 'microphone', warm_mic: true })
      if (id !== requestId.current) return
      const result = response.ok && response.result
        ? (response.result as { mic_warm?: MicWarm }).mic_warm
        : undefined
      if (!result) {
        setState({ kind: 'error', detail: response.error?.suggested_action ?? response.error?.message ?? 'Microphone test did not complete.' })
        return
      }
      // A missing microphone permission explains a silent test in plain words.
      const blocked = (response.result as { microphone_blocked?: { message?: string; suggested_action?: string } | null } | undefined)?.microphone_blocked
      if (!result.live && blocked?.suggested_action) {
        setState({ kind: 'error', detail: `${blocked.message ?? 'Microphone permission is needed'}. ${blocked.suggested_action}` })
        return
      }
      setState({ kind: 'result', result })
      await refreshSelection()
    } catch {
      if (id === requestId.current) setState({ kind: 'error', detail: 'Cut could not reach the microphone test. Check your microphone connection and try again.' })
    } finally {
      if (id === requestId.current) onTestingChange(false)
    }
  }, [onTestingChange, refreshSelection])

  // Initial enabled mount stays cold. Turning microphone capture back on is a
  // real user action and therefore gets one bounded test; Start opens capture.
  useEffect(() => {
    const turnedOn = audio && !previousAudio.current
    previousAudio.current = audio
    if (!audio) {
      requestId.current += 1
      setState({ kind: 'idle' })
      onTestingChange(false)
    } else if (turnedOn && !pausedChoice) {
      void testMicrophone()
    }
  }, [audio, onTestingChange, pausedChoice, testMicrophone])

  useEffect(() => {
    if (usesNativeDevicePoll()) return
    if (!idle || !navigator.mediaDevices?.addEventListener) return
    const refresh = () => { void refreshSelection() }
    navigator.mediaDevices.addEventListener('devicechange', refresh)
    return () => navigator.mediaDevices.removeEventListener('devicechange', refresh)
  }, [idle, refreshSelection])

  const changeSelection = useCallback(async (value: string) => {
    const args = value === 'system_default'
      ? { mode: 'system_default' as const }
      : { mode: 'selected' as const, microphone_token: value }
    const response = await callVerb('screen_record.microphone_selection', args)
    if (!response.ok) setState({ kind: 'error', detail: response.error?.suggested_action ?? response.error?.message ?? 'Could not select microphone.' })
    await refreshSelection()
  }, [refreshSelection])

  const result = state.kind === 'result' ? state.result : undefined
  const peak = result?.peak_dbfs
  const blockedNote = state.kind === 'idle' ? microphoneProblemText(blocked) : null
  const statusKind = selection.status === 'unavailable'
    ? 'unavailable'
    : blockedNote ? 'blocked'
    : state.kind === 'testing' ? 'testing'
      : state.kind === 'error' ? 'error'
        : result?.live && typeof peak === 'number' ? peak > -60 ? 'signal' : 'quiet'
          : result?.supported === false ? 'unavailable' : 'idle'

  const testing = state.kind === 'testing'
  // A missing microphone permission: the step that opens the system's privacy page, at the sentence that names the problem.
  const permissionMissing = Boolean(blocked && /denied|restricted/.test(blocked.reason ?? ''))
  const openPrivacy = async () => {
    const reply = await onOpenPrivacySettings()
    // 'opened' means the system accepted the request, not that anything changed: the readiness is read again as after any change.
    setPrivacyLine(reply.status === 'opened'
      ? 'The privacy settings are open. Allow ShellX Cut to use the microphone, then test again.'
      : `${reply.cause} ${reply.suggested_action}`)
    await refreshSelection()
  }
  // Today's flag also covers this control's own test: that is the button's busy state, not a reason to grey.
  const legacyBusy = disabled && !testing
  const config = configLockConditions(lock, legacyBusy)
  const sound = soundLockConditions(lock, otherTestRunning, legacyBusy)
  const testConditions = pausedChoice ? soundLockConditions('recording', otherTestRunning) : sound

  return (
    <div className="rec__mic-input" data-cut-rec-mic-input={statusKind}>
      <AvailabilityGroup id="record-mic" blocked="grey" conditions={config} onNext={lock === 'recording' ? onStopRecording : undefined} linePlace="end">
      <div data-cut-rec-audio-toggle>
        <MicSwitch config={config} audio={audio} onAudioChange={onAudioChange} />
      </div>
      {audio && (
        <div className="rec__mic-input-detail">
          <div className="rec__mic-input-head">
            <MicTestButton sound={testConditions} testing={testing} onTest={() => void testMicrophone()} />
            <Availability rule="record.microphone-choice" replacement={<span className="rec__mic-input-device">System default microphone</span>}>
            <MicChoice sound={sound} selection={selection} microphones={microphones} draftValue={pausedChoice?.value} onChoose={(value) => {
              if (pausedChoice) pausedChoice.onChange(value)
              else void changeSelection(value)
            }} />
            </Availability>
          </div>
          <div data-cut-rec-mic-meter={typeof peak === 'number' ? 'measured' : 'none'}>
            {/* The test reports dBFS; the shared Meter takes dBFS, so the reading goes in as it is. */}
            <Meter
              orientation="horizontal"
              size="sm"
              label="Microphone test level"
              level={typeof peak === 'number' ? peak : -Infinity}
              valueText={typeof peak === 'number' ? `${peak} dBFS peak from the last test` : 'No measurable signal'}
            />
          </div>
          <p className="rec__mic-status" data-cut-rec-mic-status={statusKind} data-cut-rec-mic-blocked={blocked?.reason ?? 'none'} aria-live="polite">{selection.status === 'unavailable' ? 'Selected microphone is unavailable. Start is blocked until you choose another input or System Default.' : recordingNotice(blockedNote ?? statusFor(state), 'The microphone is unavailable. Check its connection and system permissions, then test again.')}</p>
          {permissionMissing && (
            <div className="rec__mic-privacy">
              <Button size="sm" data-cut-action="record-mic-privacy-settings" data-cut-rec-permission-settings="microphone" onClick={() => void openPrivacy()}>Open privacy settings</Button>
              {privacyLine && <Notice tone="info" className="rec__source-note" data-cut-rec-permission-settings-result>{privacyLine}</Notice>}
            </div>
          )}
          <Availability rule="record.microphone-choice">
            <Notice tone="neutral" live="off" className="rec__source-note" data-cut-rec-mic-identity-boundary>
              Choose the microphone you want to record. If it is missing, reconnect it and refresh the sources.
            </Notice>
          </Availability>
        </div>
      )}
      </AvailabilityGroup>
    </div>
  )
}
