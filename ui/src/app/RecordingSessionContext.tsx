import { createContext, useContext, type ReactNode } from 'react'
import { Button } from '../ds/controls'
import { Notice } from '../ds/feedback'
import { RecordingInputHookWarning } from '../panels/Record/RecordingInputHookWarning'
import type { RecordingSession } from './useRecordingSession'

const Context = createContext<RecordingSession | null>(null)

export function RecordingSessionProvider({ session, children }: { session: RecordingSession; children: ReactNode }) {
  return <Context.Provider value={session}>{children}</Context.Provider>
}

export function useAppRecordingSession(): RecordingSession {
  const session = useContext(Context)
  if (!session) throw new Error('RecordingSessionProvider is missing')
  return session
}

/** The active take stays within reach when the person leaves Record. */
export function RecordingSessionBanner({ hasProject, onOpen, onDismiss }: {
  hasProject: boolean
  onOpen: () => void
  onDismiss: (captureId: string) => void
}) {
  const { state, dismissibleCaptureId, refreshStopStatus, stop } = useAppRecordingSession()
  const { phase, recoveryAction } = state
  const canStop = phase === 'recording' || phase === 'recovery' || (phase === 'starting' && state.captureId)
  const tone = phase === 'recording' ? 'live'
    : phase === 'error' ? (hasProject ? 'error' : 'neutral')
    : phase === 'recovery' ? 'warning'
    : phase === 'done' ? (dismissibleCaptureId ? 'success' : 'warning')
    : 'running'
  return (
    <Notice
      form="banner" tone={tone}
      data-cut-recording-session={phase}
      data-cut-recording-no-project={!hasProject ? 'true' : undefined}
      actions={<>
        {canStop && (
          <Button size="sm" data-cut-action="record-session-stop" onClick={() => void (recoveryAction === 'check_status' ? refreshStopStatus() : stop())}>
            {phase !== 'recovery' ? 'Stop' : recoveryAction === 'retry_stop' ? 'Retry Stop' : 'Check status'}
          </Button>
        )}
        <Button size="sm" data-cut-action="record-session-open" onClick={onOpen}>Open Record</Button>
        {dismissibleCaptureId && (
          <Button size="sm" data-cut-action="record-session-dismiss" onClick={() => onDismiss(dismissibleCaptureId)}>Dismiss</Button>
        )}
      </>}
    >
      <span>{state.message}</span>
      {!state.setupError && <>
        <RecordingInputHookWarning input={state.inputHook} saved={Boolean(state.rawPath)} />
        {state.indicatorWarning && <span> · {state.indicatorWarning}</span>}
      </>}
    </Notice>
  )
}
