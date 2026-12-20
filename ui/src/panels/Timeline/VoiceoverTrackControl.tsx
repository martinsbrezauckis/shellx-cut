import { useCallback, useEffect, useRef, useState } from 'react'
import { Button, IconButton } from '../../ds/controls'
import { Popover } from '../../ds/overlays'
import { Select } from '../../ds/inputs'
import { useControl } from '../../lib/availability'
import { runUserVerb } from '../../lib/userActionFeedback'
import { callVerb, currentEditorProjectOrigin, type VerbArgs } from '../../lib/client'
import { messageWithNextStep } from '../../lib/jobFailureText'
import {
  activeVoiceoverOwner,
  clearVoiceoverOwner,
  persistVoiceoverReattach,
  readVoiceoverReattach,
  rememberVoiceoverOwner,
  type VoiceoverOwnerClaim,
  type VoiceoverReattachIdentity,
} from '../../app/voiceoverOwnerRuntime'
import { microphoneProblemText, voiceoverFailureText } from '../../app/microphoneMessages'
import {
  selectVoiceoverStartIdentity,
  voiceoverStartRetryWasRejected,
} from '../../app/voiceoverStartIdentity'

interface PublicMicrophone { token: string; label: string }
interface MicrophoneSelection {
  mode: 'system_default' | 'selected'
  label?: string
  status: 'ready' | 'unavailable' | 'system_default_only' | 'recovered_corruption'
}
interface VoiceoverStatus {
  phase: 'waiting_for_microphone' | 'countdown' | 'starting_playback' | 'recording' | 'finishing' | 'finished' | 'placed'
  request_id: string
  accepted_revision: string
  audio_track: string
  start_ms: number
  out_ms: number | null
  countdown_remaining_ms?: number | null
  owner_claim?: VoiceoverOwnerClaim
  terminal?: string | null
  /** Why a take failed: what is missing and what to do about it. */
  failure?: { reason?: string; message?: string; suggested_action?: string; detail?: string }
  placement?: { clip_id: string }
}

interface VoiceoverTrackControlProps {
  trackId: string
  /** The short header name of the track (A1); the id stays in the data-cut-* attributes. */
  name?: string
  locked: boolean
  projectRevision: string
  playheadMs: number
  exportRange: [number, number] | null
}

const pollMs = 250
let requestSequence = 0

function newRequestId(): string {
  requestSequence += 1
  const suffix = typeof globalThis.crypto?.randomUUID === 'function'
    ? globalThis.crypto.randomUUID()
    : `${Date.now()}-${requestSequence}`
  return `voiceover-${suffix}`
}

function describe(status: VoiceoverStatus): string {
  switch (status.phase) {
    case 'waiting_for_microphone': return 'Waiting for microphone readiness'
    case 'countdown': return `${Math.max(0, Math.ceil((status.countdown_remaining_ms ?? 0) / 1000))} second count-in`
    case 'starting_playback': return 'Starting timeline playback'
    case 'recording': return 'Recording voiceover'
    case 'finishing': return 'Finishing voiceover'
    case 'placed': return 'Voiceover added to the timeline'
    case 'finished':
      if (status.terminal === 'cancelled') return 'Voiceover canceled'
      if (status.terminal === 'zero_samples') return 'Voiceover ended with no samples — no clip was added.'
      if (status.terminal === 'device_lost_no_samples') return 'Microphone was lost before samples — no clip was added.'
      if (status.terminal === 'failed') return voiceoverFailureText(status.failure)
      if (status.terminal === 'cancel_cleanup_failed') return 'Voiceover cancellation cleanup failed; its private recovery state is retained.'
      return 'Voiceover finished'
  }
}

function releaseTerminal(status: VoiceoverStatus): boolean {
  return status.phase === 'placed'
    || (status.phase === 'finished'
      && ['cancelled', 'zero_samples', 'device_lost_no_samples'].includes(status.terminal ?? ''))
}

/** A refusal names a missing prerequisite; show what is needed and what to do. */
const explainRefusal = microphoneProblemText

function terminalStatus(status: VoiceoverStatus): boolean {
  return status.phase === 'placed' || status.phase === 'finished'
}

/** Dense Timeline disclosure. It needs only the microphone: it reads microphone
 * readiness when opened and names any missing permission or device; browser
 * APIs never make this recorder look available on their own. */
export function VoiceoverTrackControl({
  trackId,
  name = trackId,
  locked,
  projectRevision,
  playheadMs,
  exportRange,
}: VoiceoverTrackControlProps) {
  const [open, setOpen] = useState(false)
  const triggerRef = useRef<HTMLButtonElement>(null)
  const closePopover = useCallback(() => setOpen(false), [])
  const [startAllowed, setStartAllowed] = useState<boolean | null>(null)
  const [microphones, setMicrophones] = useState<PublicMicrophone[]>([])
  const [selection, setSelection] = useState<MicrophoneSelection>({ mode: 'system_default', status: 'ready' })
  const [microphoneBlocked, setMicrophoneBlocked] = useState<string | null>(null)
  const capabilityRequest = useRef(0)
  const [status, setStatus] = useState<VoiceoverStatus | null>(null)
  const [actionError, setError] = useState<string | null>(null)
  const [pollError, setPollError] = useState<string | null>(null)
  const error = actionError ?? pollError
  const retryIdentity = useRef<VoiceoverReattachIdentity | null>(readVoiceoverReattach())
  const reattachAttempted = useRef(false)
  // Only outcomes that the server has explicitly discarded are idle again.
  // A failed/cancel-cleanup terminal remains visibly owned until its private
  // recovery path can resolve it; showing Record again here would be a lie.
  const releasedTerminal = status?.phase === 'finished'
    && ['cancelled', 'zero_samples', 'device_lost_no_samples'].includes(status.terminal ?? '')
  const terminalError = status?.phase === 'finished'
    && ['failed', 'cancel_cleanup_failed'].includes(status.terminal ?? '')
  const active = status !== null && status.phase !== 'placed' && !releasedTerminal
  const selectionUnavailable = selection.status === 'unavailable' || selection.status === 'recovered_corruption'
  // One reason at a time, the first that holds, and only while the popover is drawn (the controls exist then).
  const recordAnswer = useControl('voiceover-record', {
    'timeline.voiceover-locked': open && locked,
    'timeline.voiceover-mic-missing': open && selectionUnavailable,
    'timeline.voiceover-mic-blocked': open && startAllowed === false,
    'timeline.voiceover-checking': open && startAllowed === null,
  })
  const micAnswer = useControl('voiceover-mic-selection', { 'timeline.voiceover-active': open && active })
  const finishing = open && status?.phase === 'finishing'
  const stopAnswer = useControl('voiceover-stop', { 'timeline.voiceover-finishing': finishing })
  const cancelAnswer = useControl('voiceover-cancel', { 'timeline.voiceover-finishing': finishing })

  const acceptStatus = useCallback((next: VoiceoverStatus) => {
    setPollError(null)
    setStatus(next)
    if (next.owner_claim) {
      const origin = retryIdentity.current?.expected_project_origin_sha256 ?? currentEditorProjectOrigin()
      if (!origin) {
        setError('Wait for this project to finish loading, then reopen the voiceover controls.')
        return
      }
      const identity: VoiceoverReattachIdentity = {
        request_id: next.request_id,
        expected_revision: next.accepted_revision,
        expected_project_origin_sha256: origin,
        audio_track: next.audio_track,
        start_ms: next.start_ms,
        out_ms: next.out_ms,
      }
      retryIdentity.current = identity
      rememberVoiceoverOwner(identity, next.owner_claim)
      return
    }
    if (releaseTerminal(next)) {
      retryIdentity.current = null
      clearVoiceoverOwner()
    }
  }, [])

  const refreshCapability = useCallback(async () => {
    const request = ++capabilityRequest.current
    let response
    try {
      // Voiceover records only the microphone, so it reads only microphone
      // readiness: no screen read, list, or capture check.
      response = await callVerb('screen_record.doctor', { mode: 'microphone' })
    } catch {
      if (request === capabilityRequest.current) {
        setStartAllowed(false)
        setMicrophoneBlocked('ShellX Cut could not read microphone readiness. Check that the app is running, then open these controls again.')
      }
      return
    }
    if (request !== capabilityRequest.current) return
    if (!response.ok || !response.result) {
      setStartAllowed(false)
      setMicrophoneBlocked(explainRefusal(response.error) ?? 'ShellX Cut could not read microphone readiness.')
      return
    }
    const result = response.result as {
      start_allowed?: boolean
      microphones?: PublicMicrophone[]
      microphone_selection?: MicrophoneSelection
      microphone_blocked?: { message?: string; suggested_action?: string } | null
    }
    const blocked = result.microphone_blocked
    setMicrophoneBlocked(blocked ? explainRefusal(blocked) : null)
    setStartAllowed(result.start_allowed === true)
    setMicrophones(result.microphones ?? [])
    setSelection(result.microphone_selection ?? { mode: 'system_default', status: 'ready' })
  }, [])

  // Every audio track header renders this control. Read microphone readiness
  // only when the person opens these voiceover controls, or when this tab has
  // a take it started that must reattach after a reload, so opening a project
  // never touches a device.
  const capabilityWanted = open || retryIdentity.current !== null
  useEffect(() => {
    if (!capabilityWanted) return
    void refreshCapability()
    return () => { capabilityRequest.current += 1 }
  }, [capabilityWanted, refreshCapability])

  useEffect(() => {
    if (!active) return
    let cancelled = false
    let timer: number | null = null
    const poll = async () => {
      const owner = activeVoiceoverOwner()
      if (!owner) {
        setError('Voiceover is active but this tab must reattach before it can control the take.')
        return
      }
      const response = await callVerb('voiceover.tick', {
        owner_session_id: owner.owner.session_id,
        owner_capability: owner.owner.capability,
      })
      const stillOwner = activeVoiceoverOwner()
      // A Stop/Cancel may have won while this poll was in flight. Its accepted
      // terminal projection clears the owner; the stale poll must not replace
      // that truth with a retry error or an old active status.
      if (cancelled || stillOwner?.owner.capability !== owner.owner.capability) return
      if (!response.ok || !response.result) {
        setPollError(response.error?.suggested_action ?? response.error?.message ?? 'Voiceover could not continue.')
        // Keep the active owner visible and retry polling: a transient bridge
        // failure must not make an already-reserved native take look idle.
        timer = window.setTimeout(() => { void poll() }, pollMs)
        return
      }
      const next = response.result as VoiceoverStatus
      acceptStatus(next)
      if (next.phase === 'placed' || next.phase === 'finished') {
        if (next.phase === 'placed') setError(null)
        if (terminalStatus(next)) document.dispatchEvent(new CustomEvent('cut:voiceover-stop'))
        return
      }
      timer = window.setTimeout(() => { void poll() }, pollMs)
    }
    timer = window.setTimeout(() => { void poll() }, pollMs)
    return () => {
      cancelled = true
      if (timer !== null) window.clearTimeout(timer)
    }
  }, [acceptStatus, active])

  const changeMicrophone = useCallback(async (value: string) => {
    const args: VerbArgs['screen_record.microphone_selection'] = value === 'system_default'
      ? { mode: 'system_default' }
      : { mode: 'selected', microphone_token: value }
    const response = await callVerb('screen_record.microphone_selection', args).catch(() => ({ ok: false as const, error: { message: 'Could not complete the request.' } }))
    if (!response.ok) setError(messageWithNextStep(response.error, 'Could not change microphone input.'))
    await refreshCapability()
  }, [refreshCapability])

  const record = useCallback(async () => {
    setError(null)
    // The timeline revision loads in under a second: Record stays usable and says why when pressed in that moment.
    if (projectRevision.length === 0 && !retryIdentity.current) { setError('Wait for the timeline to finish loading.'); return }
    // Resolve persisted A before reading the current UI target. A response-
    // loss retry must not even construct B from a moved playhead/range until
    // the coordinator explicitly proves A was not admitted.
    const reattach = retryIdentity.current
    const projectOrigin = reattach?.expected_project_origin_sha256 ?? currentEditorProjectOrigin()
    if (!projectOrigin) { setError('Wait for this project to finish loading, then record voiceover.'); return }
    const identity = reattach ?? selectVoiceoverStartIdentity(null, {
      projectRevision,
      projectOrigin,
      audioTrack: trackId,
      startMs: exportRange ? exportRange[0] : playheadMs,
      outMs: exportRange?.[1] ?? null,
    }, newRequestId)
    retryIdentity.current = identity
    // This happens before the first network send. A reload after a lost
    // response receives the same request/revision/track/range and can ask the
    // server for its still-active memory-only claim.
    persistVoiceoverReattach(identity)
    try {
      const response = await callVerb('voiceover.start', {
        request_id: identity.request_id,
        expected_revision: identity.expected_revision,
        expected_project_origin_sha256: identity.expected_project_origin_sha256,
        audio_track: identity.audio_track,
        start_ms: identity.start_ms,
        ...(identity.out_ms === null ? {} : { out_ms: identity.out_ms }),
      })
      // A complete envelope can still describe an active take this tab is not
      // allowed to control. Forget A only when the coordinator explicitly
      // proves no matching owner survived pre-admission; all other errors keep
      // A for an exact retry rather than silently replacing it with B.
      if (!response.ok) {
        if (voiceoverStartRetryWasRejected(response.error)) {
          retryIdentity.current = null
          clearVoiceoverOwner()
        }
        setError(explainRefusal(response.error) ?? 'Voiceover start was not confirmed. Record voiceover retries the same request.')
        return
      }
      if (!response.result) {
        setError('Voiceover start was not confirmed. Record voiceover retries the same request.')
        return
      }
      const next = response.result as VoiceoverStatus
      acceptStatus(next)
      if (terminalStatus(next)) document.dispatchEvent(new CustomEvent('cut:voiceover-stop'))
    } catch {
      setError('Voiceover start response was lost. Record voiceover retries the same request.')
    }
  }, [acceptStatus, exportRange, playheadMs, projectRevision, trackId])

  useEffect(() => {
    const identity = retryIdentity.current
    if (reattachAttempted.current || status || startAllowed !== true || !identity) return
    reattachAttempted.current = true
    void record()
  }, [projectRevision, record, startAllowed, status, trackId])

  const terminal = useCallback(async (kind: 'stop' | 'cancel') => {
    const owner = activeVoiceoverOwner()
    if (!owner) {
      setError('Reopen the voiceover controls to reattach the take.')
      return
    }
    try {
      const response = await callVerb(`voiceover.${kind}`, {
        owner_session_id: owner.owner.session_id,
        owner_capability: owner.owner.capability,
      })
      if (!response.ok || !response.result) {
        setError(response.error?.suggested_action ?? response.error?.message ?? `Voiceover ${kind} failed.`)
        return
      }
      const next = response.result as VoiceoverStatus
      acceptStatus(next)
      // Stop Preview only after the server has accepted the terminal intent.
      document.dispatchEvent(new CustomEvent('cut:voiceover-stop'))
    } catch {
      // The server may have accepted the terminal request before its response
      // was lost. Reuse the exact original start identity to read back its
      // active or terminal projection; never stop local Preview speculatively.
      setError(`Voiceover ${kind} response was lost. Reattaching to the same take.`)
      void record()
    }
  }, [acceptStatus, record])

  const rangeLabel = exportRange ? `In–Out ${exportRange[0]}–${exportRange[1]} ms` : `Playhead ${playheadMs} ms`

  const statusText = error ?? (status
    ? describe(status)
    : startAllowed === true
      ? 'Ready — no direct mic monitoring.'
      : startAllowed === false
        ? microphoneBlocked ?? 'The microphone is not ready for voiceover.'
        : '')
  const unlockTrack = () => void runUserVerb('edit.track_lock', { track: trackId, on: false, rationale: `unlock track ${name}` }, `Could not unlock track ${name}.`)

  return (
    <span className="tl-voiceover" data-cut-voiceover-track={trackId}>
      <IconButton
        ref={triggerRef}
        size="track"
        variant="record"
        label={`Record voiceover on ${name}`}
        tooltip={active ? describe(status!) : 'Record voiceover on this audio track'}
        className={active ? 'tl-voiceover__trigger tl-voiceover__trigger--active' : 'tl-voiceover__trigger'}
        data-cut-action="voiceover-controls"
        data-cut-voiceover-control={active ? status?.phase : startAllowed === true ? 'ready' : startAllowed === null ? 'unchecked' : 'unavailable'}
        aria-haspopup="dialog"
        aria-expanded={open}
        onMouseDown={(event) => event.stopPropagation()}
        onClick={() => setOpen((value) => !value)}
      />
      {open && (
        <Popover
          modal
          anchor={triggerRef.current}
          side="bottom"
          align="start"
          size="md"
          aria-label={`Voiceover controls for ${trackId}`}
          className="tl-voiceover__popover"
          onClose={closePopover}
        >
          <div className="tl-voiceover__body">
            <span className="tl-voiceover__title">Voiceover <b>{name}</b></span>
            {selection.status === 'system_default_only' ? (
              <span className="tl-voiceover__field" data-cut-voiceover-mic-fixed>
                <span>Mic</span>
                <span>System Default</span>
              </span>
            ) : (
              <div className="tl-voiceover__field">
                <span>Mic</span>
                <Select
                  size="sm"
                  aria-label="Microphone"
                  data-cut-action="voiceover-mic-selection"
                  data-cut-voiceover-mic={selection.mode}
                  value={selection.mode === 'selected' ? '__selected__' : 'system_default'}
                  availability={micAnswer}
                  onChange={(value) => { if (value !== '__selected__') void changeMicrophone(String(value)) }}
                  options={[
                    { value: 'system_default', label: 'System Default' },
                    ...(selection.mode === 'selected' ? [{ value: '__selected__', label: selection.label ?? 'Selected microphone unavailable' }] : []),
                    ...microphones.map((microphone) => ({ value: microphone.token, label: microphone.label })),
                  ]}
                />
              </div>
            )}
            <span className="tl-voiceover__range" data-cut-voiceover-range={exportRange ? 'in-out' : 'playhead'}>{rangeLabel}</span>
            <span className="tl-voiceover__countdown" data-cut-voiceover-countdown>3 s count-in</span>
            <span className="tl-voiceover__monitoring" data-cut-voiceover-monitoring="off">Direct monitoring: Off</span>
            <span className={`tl-voiceover__status${error || terminalError ? ' tl-voiceover__status--error' : ''}`} data-cut-voiceover-status={error || terminalError ? 'error' : active ? status?.phase : startAllowed === true ? 'idle' : 'unavailable'} aria-live="polite">
              {statusText}
            </span>
            {active ? (
              <span className="tl-voiceover__actions">
                <Button variant="secondary" size="sm" data-cut-action="voiceover-stop" availability={stopAnswer} onClick={() => void terminal('stop')}>Stop</Button>
                <Button variant="secondary" size="sm" data-cut-action="voiceover-cancel" availability={cancelAnswer} onClick={() => void terminal('cancel')}>Cancel</Button>
              </span>
            ) : (
              <span className="tl-voiceover__record">
                <Button
                  variant="record"
                  size="sm"
                  block
                  data-cut-action="voiceover-record"
                  availability={recordAnswer}
                  reasonPlace="inline"
                  onNext={recordAnswer.state !== 'ready' && recordAnswer.rule === 'timeline.voiceover-locked' ? unlockTrack : undefined}
                  onClick={() => void record()}
                >
                  Record voiceover
                </Button>
              </span>
            )}
          </div>
        </Popover>
      )}
    </span>
  )
}
