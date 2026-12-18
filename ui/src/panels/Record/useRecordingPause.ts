import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { recordingNotice } from './recordingUiModel'
import { callVerb } from '../../lib/client'
import {
  NO_RECORDING_PAUSE_CAPABILITY,
  CHECKING_RECORDING_LINE,
  UNKNOWN_RECORDING_LINE,
  recordingPauseConfirmed,
  recordingPauseAcknowledged,
  recordingPauseAcknowledgedLine,
  recordingPauseCapability,
  recordingResumeQuestion,
  recordingTakePause,
  boundaryAfterStatus,
  RecordingPauseControlLifetime,
  type RecordingPauseBoundary,
  type RecordingPauseCapability,
  type RecordingPauseState,
  type RecordingPausedSettingsAccess,
  type RecordingTakePause,
  type RecordingVideoStreams,
  type RecordingResumeQuestionData,
} from './recordingPause'
import { pausedSettingsRevision, type RecordingResumeRequest } from './recordingResumeSettings'

async function readRecordingPauseStatus(captureId: string): Promise<RecordingTakePause | null> {
  const signal = AbortSignal.timeout(2000)
  const deadline = new Promise<null>((resolve) => signal.addEventListener('abort', () => resolve(null), { once: true }))
  const reply = await Promise.race([
    callVerb('screen_record.status', { capture_id: captureId }, signal).catch(() => null),
    deadline,
  ])
  return reply?.ok ? recordingTakePause(reply.result, captureId) : null
}

/** Keeps the live button tied to the durable Pause/Resume acknowledgements. */
export function useRecordingPause(initialEnabled = false, activeCaptureId: string | null = null) {
  const [capability, setCapability] = useState<RecordingPauseCapability>(NO_RECORDING_PAUSE_CAPABILITY)
  const [enabled, setEnabled] = useState(initialEnabled)
  const [activeEnabled, setActiveEnabled] = useState(false)
  const [state, setState] = useState<RecordingPauseState>('idle')
  const [message, setMessage] = useState('Enable Pause & resume before your next recording.')
  const [captureId, setCaptureId] = useState<string | null>(null)
  const [videoStreams, setVideoStreams] = useState<{ captureId: string; selected: RecordingVideoStreams }>()
  const [settings, setSettings] = useState<RecordingPausedSettingsAccess>()
  const [question, setQuestion] = useState<RecordingResumeQuestionData | null>(null)
  // The recorder's recorded time at the last confirmed Pause or Resume: the timer stands still on it.
  const [boundary, setBoundary] = useState<RecordingPauseBoundary | null>(null)
  const controlLifetimeRef = useRef(new RecordingPauseControlLifetime())
  const controlRevisionRef = useRef(0)
  const controlPendingRef = useRef(false)
  const needsConfirmationRef = useRef(false)
  // A status poll knows the state but not the time. While it still reports the
  // pause the person just made, keep the line that says when it happened.
  const pausedLineRef = useRef<string | null>(null)

  useLayoutEffect(() => {
    const lifetime = controlLifetimeRef.current
    lifetime.mount()
    return () => lifetime.unmount()
  }, [])

  useLayoutEffect(() => {
    controlLifetimeRef.current.replaceCapture(activeCaptureId)
    ++controlRevisionRef.current
    controlPendingRef.current = false
    needsConfirmationRef.current = false
    setVideoStreams(undefined)
    setSettings(undefined)
    setQuestion(null)
  }, [activeCaptureId])

  const adoptStatus = useCallback((id: string, pause: RecordingTakePause, notice?: string) => {
    needsConfirmationRef.current = false
    if (pause.state !== 'paused') pausedLineRef.current = null
    setCaptureId(id)
    setActiveEnabled(pause.enabled)
    setState(pause.state)
    if (pause.videoStreams && pause.state !== 'pausing' && pause.state !== 'resuming') {
      const selected = pause.videoStreams
      setVideoStreams(current => current?.captureId === id && current.selected === selected ? current : { captureId: id, selected })
    }
    setSettings(pause.settings)
    if (pause.state !== 'paused') setQuestion(null)
    setBoundary((current) => boundaryAfterStatus(current, pause.state))
    setMessage(notice || (pause.state === 'paused' && pausedLineRef.current) || pause.message)
  }, [])

  useEffect(() => {
    if (!activeCaptureId) return
    let cancelled = false
    let checking = false
    const poll = async () => {
      if (checking || controlPendingRef.current) return
      checking = true
      const revision = controlRevisionRef.current
      try {
        const pause = await readRecordingPauseStatus(activeCaptureId)
        if (cancelled || revision !== controlRevisionRef.current) return
        if (!pause || (needsConfirmationRef.current && !recordingPauseConfirmed(pause.state))) return
        adoptStatus(activeCaptureId, pause)
      } catch { /* A later status poll can recover the same running take. */ }
      finally { checking = false }
    }
    pausedLineRef.current = null
    setBoundary(null)
    setSettings(undefined)
    setQuestion(null)
    setActiveEnabled(false)
    setState('idle')
    setMessage('Waiting for the recorder’s pause status…')
    void poll()
    const timer = window.setInterval(() => { void poll() }, 1000)
    return () => { cancelled = true; window.clearInterval(timer) }
  }, [activeCaptureId, adoptStatus])

  // A project change invalidates the old Doctor result while a new one is
  // pending. Keep the user's setup choice until that result is known.
  const resetDoctorCapability = useCallback(() => {
    setCapability(NO_RECORDING_PAUSE_CAPABILITY)
  }, [])

  // The Record setup probe depends on this setter. Changing its identity when
  // a take starts would reset the project setup and discard live timer control.
  const hasTake = useRef(false)
  useLayoutEffect(() => {
    hasTake.current = Boolean(activeCaptureId || activeEnabled)
  }, [activeCaptureId, activeEnabled])
  const setDoctorCapability = useCallback((value: unknown) => {
    const next = recordingPauseCapability(value)
    setCapability(next)
    if (next.supported) return
    setEnabled(false)
    if (hasTake.current) return
    controlLifetimeRef.current.clearCapture()
    setCaptureId(null)
    setState('idle')
    setMessage(next.detail)
  }, [])

  const setPauseEnabled = useCallback((next: boolean) => {
    if (!next) {
      setEnabled(false)
      setMessage('Pause & resume will not be used for the next recording.')
      return
    }
    if (!capability.supported) {
      setMessage(capability.detail)
      return
    }
    setEnabled(true)
    setMessage('Pause & resume will be available after this recording starts.')
  }, [capability])

  const acknowledgeStart = useCallback((id: string, value: unknown) => {
    // Record may remount while the same capture is paused or a transition is
    // still awaiting its durable acknowledgement. Start is not a new state.
    if (captureId === id && activeEnabled) return
    pausedLineRef.current = null
    setBoundary(null)
    setQuestion(null)
    const admitted = !!value && typeof value === 'object' && (value as Record<string, unknown>).enabled === true
    if (!admitted) {
      controlLifetimeRef.current.clearCapture()
      setCaptureId(null)
      setActiveEnabled(false)
      setState('idle')
      if (enabled) setMessage('Could not confirm Pause & resume for this recording; live controls stay unavailable.')
      return
    }
    controlLifetimeRef.current.replaceCapture(id)
    setCaptureId(id)
    setActiveEnabled(true)
    setState('recording')
    setMessage('Recording. Pause takes effect once it is confirmed.')
  }, [enabled, captureId, activeEnabled])

  const clearCapture = useCallback(() => {
    controlLifetimeRef.current.clearCapture()
    pausedLineRef.current = null
    setBoundary(null)
    setVideoStreams(undefined)
    setSettings(undefined)
    setQuestion(null)
    ++controlRevisionRef.current
    controlPendingRef.current = false
    needsConfirmationRef.current = false
    setCaptureId(null)
    setActiveEnabled(false)
    setState('idle')
  }, [])

  const dismissQuestion = useCallback(() => setQuestion(null), [])

  const adoptSettingsRevision = useCallback((id: string, revision: number) => {
    if (captureId !== id || state !== 'paused' || !Number.isSafeInteger(revision)) return
    ++controlRevisionRef.current
    setSettings((current) => current && { ...current, revision: Math.max(current.revision, revision) })
  }, [captureId, state])

  const control = useCallback(async (request: RecordingResumeRequest = {}) => {
    if (!captureId || controlPendingRef.current || (state !== 'recording' && state !== 'paused')) return false
    // A reply to a dismissed question may not pause a subsequent running take.
    if (request.mode === 'camera_only' && state !== 'paused') return false
    const controlLease = controlLifetimeRef.current.begin(captureId)
    if (!controlLease) return false
    ++controlRevisionRef.current
    controlPendingRef.current = true
    const action = state === 'paused' ? 'resume' : 'pause'
    setQuestion(null)
    setState(action === 'pause' ? 'pausing' : 'resuming')
    setMessage(action === 'pause' ? 'Pausing the recording…' : 'Resuming the recording…')
    let sentTransition = false
    const confirmStatus = async (notice?: string) => {
      needsConfirmationRef.current = true
      setMessage(CHECKING_RECORDING_LINE)
      for (let attempt = 0; attempt < 4; attempt += 1) {
        if (attempt > 0) await new Promise<void>((resolve) => window.setTimeout(resolve, 750))
        if (!controlLifetimeRef.current.isCurrent(controlLease)) return false
        const pause = await readRecordingPauseStatus(captureId)
        if (!controlLifetimeRef.current.isCurrent(controlLease)) return false
        if (!pause || !recordingPauseConfirmed(pause.state)) continue
        const changed = pause.state !== state
        adoptStatus(captureId, pause, changed ? undefined : notice)
        return sentTransition && changed
      }
      setState('unknown')
      setMessage(UNKNOWN_RECORDING_LINE)
      return false
    }

    try {
      let response
      if (action === 'resume') {
        let revision = request.expectedRevision ?? settings?.revision
        if (request.settings && Object.keys(request.settings).length) {
          if (revision === undefined) {
            return await confirmStatus('Read the recording settings before changing them.')
          }
          const configured = await callVerb('screen_record.configure_paused', {
            capture_id: captureId,
            settings_revision: revision,
            settings: request.settings,
          })
          if (!controlLifetimeRef.current.isCurrent(controlLease)) return false
          revision = configured.ok ? pausedSettingsRevision(configured.result, captureId) : undefined
          if (revision === undefined) {
            return await confirmStatus(recordingNotice(configured.error?.message || 'Could not change the recording settings.'))
          }
          const acknowledgedRevision = revision
          setSettings((current) => current && { ...current, revision: acknowledgedRevision })
          request.onSettingsStaged?.(acknowledgedRevision)
        }
        sentTransition = true
        response = await callVerb('screen_record.resume', {
          capture_id: captureId,
          ...(request.mode ? { mode: request.mode } : {}),
          ...(revision === undefined ? {} : { settings_revision: revision }),
        })
      } else {
        sentTransition = true
        response = await callVerb('screen_record.pause', { capture_id: captureId })
      }
      if (!controlLifetimeRef.current.isCurrent(controlLease)) return false
      const acknowledgement = response?.ok ? recordingPauseAcknowledged(response.result, action, captureId) : null
      if (!acknowledgement) {
        const refusal = action === 'resume' ? recordingResumeQuestion(response, captureId) : null
        if (refusal) {
          setState('paused')
          setQuestion(refusal)
          setMessage(refusal.message)
          return false
        }
        return await confirmStatus(recordingNotice(response?.error?.message ?? ''))
      }
      if (action === 'resume' && request.mode === 'camera_only') {
        setSettings((current) => current && { ...current, screenEnded: true, cameraOnlyAvailable: false })
      }
      if (acknowledgement.videoStreams) {
        setVideoStreams({ captureId, selected: acknowledgement.videoStreams })
      }
      const line = recordingPauseAcknowledgedLine(acknowledgement.state, acknowledgement.logical_media_time_ms)
      pausedLineRef.current = acknowledgement.state === 'paused' ? line : null
      setBoundary({ state: acknowledgement.state, ms: acknowledgement.logical_media_time_ms, at: Date.now() })
      setState(acknowledgement.state)
      setMessage(line)
      return true
    } catch {
      if (!controlLifetimeRef.current.isCurrent(controlLease)) return false
      return await confirmStatus()
    } finally {
      if (controlLifetimeRef.current.isCurrent(controlLease)) controlPendingRef.current = false
    }
  }, [captureId, state, settings, adoptStatus])

  return {
    capability,
    enabled,
    activeEnabled,
    state,
    videoStreams: videoStreams?.captureId === activeCaptureId ? videoStreams.selected : undefined,
    message,
    boundary,
    settings,
    question,
    dismissQuestion,
    adoptSettingsRevision,
    resetDoctorCapability,
    setDoctorCapability,
    setPauseEnabled,
    acknowledgeStart,
    clearCapture,
    control,
  }
}
