import { recordingNotice } from './recordingUiModel'
import { useState } from 'react'
import { useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { soundLockConditions, type RecordLock } from './recordLock'
import { callVerb, type ScreenRecordSystemAudioProbeResult } from '../../lib/client'

interface Props {
  /** Today's one busy flag of a page that passes no `lock` yet. */
  disabled?: boolean
  /** Why the settings cannot change now (from the page, `recordLockOf`). */
  lock?: RecordLock | null
  /** The microphone test runs: this test waits for it. */
  otherTestRunning?: boolean
  onRunningChange: (running: boolean) => void
  /** The engine's operating system from the environment report ('macos', 'windows', 'linux'); null until it is known. */
  hostOs?: string | null
}

/** The hint before a test. Only macOS asks for Audio Capture permission, so the sentence about it is shown there alone. */
export function systemAudioProbeHint(hostOs: string | null | undefined): string {
  return hostOs === 'macos'
    ? 'Play a short sound, then test. macOS may ask for Audio Capture permission.'
    : 'Play a short sound, then test.'
}

type ProbeState =
  | { kind: 'idle' }
  | { kind: 'running' }
  | { kind: 'done'; result: ScreenRecordSystemAudioProbeResult }
  | { kind: 'error'; detail: string }

export function SystemAudioProbeControl({ disabled = false, lock, otherTestRunning = false, onRunningChange, hostOs = null }: Props) {
  const [state, setState] = useState<ProbeState>({ kind: 'idle' })
  // Today's flag also covers this control's own test: that is the button's busy state, not a reason to grey.
  const probe = useControl('record-system-audio-probe', soundLockConditions(lock, otherTestRunning, disabled && state.kind !== 'running'))

  const run = async () => {
    setState({ kind: 'running' })
    onRunningChange(true)
    try {
      const response = await callVerb('screen_record.system_audio_probe', { max_ms: 2_500 })
      if (response.ok && response.result) {
        setState({ kind: 'done', result: response.result })
        return
      }
      const error = response.error
      setState({
        kind: 'error',
        detail: error?.suggested_action ?? error?.cause ?? error?.message ?? 'The audio test did not complete.',
      })
    } catch {
      setState({ kind: 'error', detail: 'Cut could not reach the audio test. Try the sound test again.' })
    } finally {
      onRunningChange(false)
    }
  }

  const status = state.kind === 'running'
    ? 'Listening for computer sound for 2.5 seconds…'
    : state.kind === 'done'
      ? state.result.live && state.result.signal_detected
        ? '✓ Computer sound is ready.'
        : state.result.detail
      : state.kind === 'error'
        ? state.detail
        : systemAudioProbeHint(hostOs)

  const statusKind = state.kind === 'done' && state.result.live && state.result.signal_detected
    ? 'ready'
    : state.kind === 'done'
      ? state.result.live ? 'silent' : 'no-packets'
      : state.kind === 'error'
        ? 'error'
        : state.kind === 'running'
          ? 'running'
          : 'idle'

  return (
    <div className="rec__audio-probe" data-cut-rec-system-audio-probe={statusKind}>
      <Button
        size="sm"
        data-cut-action="record-system-audio-probe"
        busy={state.kind === 'running'}
        availability={probe}
        onClick={() => void run()}
      >
        {state.kind === 'running' ? 'Testing…' : 'Test computer sound'}
      </Button>
      <span className="rec__audio-probe-status" aria-live="polite">{recordingNotice(status, 'No computer sound was heard. Play a sound, check your sound settings and test again.')}</span>
    </div>
  )
}
