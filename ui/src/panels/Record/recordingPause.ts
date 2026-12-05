//! Public DTO guards for recording Pause and Resume.

import { greyRuleFor } from '../../lib/availability/greyRules'
import { recordingNotice, fmtElapsed } from './recordingUiModel'

export interface RecordingPauseCapability {
  supported: boolean
  detail: string
  incompatible: Array<{ feature: string; reason: string }>
}

export const NO_RECORDING_PAUSE_CAPABILITY: RecordingPauseCapability = {
  supported: false,
  detail: 'Pause and resume are unavailable in this recorder build.',
  incompatible: [],
}

export const CHECKING_RECORDING_LINE = greyRuleFor('record.pause-checking').sentence
export const UNKNOWN_RECORDING_LINE = greyRuleFor('record.pause-unknown').sentence

export type RecordingPauseState = 'idle' | 'recording' | 'pausing' | 'paused' | 'resuming' | 'unknown'

export function recordingPauseConfirmed(state: RecordingPauseState): state is 'paused' | 'recording' {
  return state === 'paused' || state === 'recording'
}

export function recordingPauseTransitionLabel(state: RecordingPauseState): string | undefined {
  if (state === 'unknown') return 'Recording state unknown'
  if (state === 'pausing' || state === 'resuming') return 'Checking recording'
  return undefined
}

/** Hold the timer until the recorder confirms a running take. */
export function recordingStandsStill(state: RecordingPauseState): boolean {
  return state === 'paused' || state === 'resuming' || state === 'unknown'
}

/**
 * The recorder's own recorded time (`logical_media_time_ms` of its last Pause or
 * Resume acknowledgement) and the wall-clock instant the acknowledgement arrived.
 * That is the only recorded-time figure the engine gives the page.
 */
export interface RecordingPauseBoundary {
  state: 'paused' | 'recording'
  ms: number
  at: number
}

/** A status poll that shows the opposite state outdates the last acknowledgement; transitions keep it. */
export function boundaryAfterStatus(boundary: RecordingPauseBoundary | null, state: RecordingPauseState): RecordingPauseBoundary | null {
  if (!boundary) return null
  if (state === 'paused' && boundary.state !== 'paused') return null
  if (state === 'recording' && boundary.state !== 'recording') return null
  return boundary
}

/** What a paused take says when the recorder's status is all that is known (no pause time). */
export const PAUSED_STATUS_LINE = 'Paused. Resume to continue recording.'

/** minutes:seconds, the same clock as the live timer; never raw milliseconds. */
const clock = (ms: number): string => fmtElapsed(Math.max(0, Math.floor(ms / 1000)))

/** The line shown once the recorder confirms a Pause or Resume at `ms` of the recording. */
export function recordingPauseAcknowledgedLine(state: 'paused' | 'recording', ms: number): string {
  return state === 'paused'
    ? `Paused at ${clock(ms)}. Resume to continue recording.`
    : `Recording resumed at ${clock(ms)}.`
}

export type RecordingVideoStreams = 'screen' | 'screen_and_camera' | 'camera'

function recordingVideoStreams(value: unknown): RecordingVideoStreams | undefined {
  if (!Array.isArray(value)) return undefined
  const screen = value.includes('screen_video')
  const camera = value.includes('camera_video')
  if (screen) return camera ? 'screen_and_camera' : 'screen'
  return camera ? 'camera' : undefined
}

export interface RecordingTakePause {
  enabled: boolean
  state: RecordingPauseState
  message: string
  settings?: RecordingPausedSettingsAccess
  videoStreams?: RecordingVideoStreams
}

export interface RecordingPausedSettingsAccess {
  revision: number
  cameraChangeAllowed: boolean
  cameraOnlyAvailable?: boolean
  screenEnded: boolean
  cameraPresentation?: 'separate' | 'baked'
  portalChoiceAvailable: boolean
}

function pausedSettingsAccess(value: unknown): RecordingPausedSettingsAccess | undefined {
  if (!value || typeof value !== 'object') return undefined
  const { revision, camera_change_allowed: camera, screen_ended: screen, camera_presentation: presentation,
    portal_choice_available: portalChoice, camera_only_available: cameraOnly } = value as Record<string, unknown>
  if (typeof revision !== 'number' || !Number.isSafeInteger(revision) || revision < 0
    || typeof camera !== 'boolean' || typeof screen !== 'boolean') return undefined
  return {
    revision, cameraChangeAllowed: camera, screenEnded: screen, portalChoiceAvailable: portalChoice === true,
    ...(cameraOnly === true ? { cameraOnlyAvailable: true } : {}),
    ...(screen && (presentation === 'separate' || presentation === 'baked') ? { cameraPresentation: presentation } : {}),
  }
}

/** Live facts belong to the exact capture, independently of the next Start form. */
export function recordingTakePause(value: unknown, captureId: string): RecordingTakePause | null {
  if (!value || typeof value !== 'object') return null
  const status = value as Record<string, unknown>
  if (status.capture_id !== captureId || status.terminal === true || !status.pause || typeof status.pause !== 'object') return null
  const pause = status.pause as Record<string, unknown>
  const videoStreams = recordingVideoStreams(pause.selected_streams)
  const streams = videoStreams ? { videoStreams } : {}
  if (pause.enabled === false && typeof pause.reason === 'string' && pause.reason.trim()) {
    return { ...streams, enabled: false, state: 'idle', message: recordingNotice(pause.reason, 'Pause and resume are unavailable for this take.') }
  }
  if (pause.enabled !== true) return null
  const state = pause.state
  if (state !== 'recording' && state !== 'paused' && state !== 'pausing' && state !== 'resuming') return null
  return { ...streams, enabled: true, state, settings: pausedSettingsAccess(pause.settings), message: state === 'paused' ? PAUSED_STATUS_LINE
    : state === 'pausing' ? 'Pausing the recording…'
      : state === 'resuming' ? 'Resuming the recording…' : 'Recording.' }
}

export type RecordingResumeChoice = 'choose_another_source' | 'camera_only' | 'stop'

export interface RecordingResumeQuestionData {
  message: string
  choices: RecordingResumeChoice[]
}

/** Project the allowed answers from the recorder's refusal for this exact take. */
export function recordingResumeQuestion(reply: unknown, captureId: string): RecordingResumeQuestionData | null {
  if (!reply || typeof reply !== 'object') return null
  const response = reply as { ok?: unknown; result?: Record<string, unknown>; error?: Record<string, unknown> }
  const result = response.result
  if (response.ok !== false || result?.capture_id !== captureId || result.action !== 'resume' || result.state !== 'paused'
    || typeof result.generation !== 'number' || !Number.isSafeInteger(result.generation) || result.generation < 1
    || !result.resume_refusal || typeof result.resume_refusal !== 'object') return null
  const refusal = result.resume_refusal as Record<string, unknown>
  if (typeof refusal.reason !== 'string' || typeof refusal.cause !== 'string' || !refusal.cause.trim()
    || refusal.reason !== response.error?.message || refusal.cause !== response.error.cause
    || !Array.isArray(refusal.allowed_choices) || refusal.allowed_choices.length > 3) return null
  const message = recordingNotice(refusal.reason)
  if (!message) return null
  const choices = new Set<RecordingResumeChoice>()
  for (const choice of refusal.allowed_choices) {
    if (choice === 'retry' || choice === 'choose_another_source') choices.add('choose_another_source')
    else if (choice === 'camera_only' || choice === 'stop') choices.add(choice)
    else return null
  }
  return choices.size > 0 ? { message, choices: [...choices] } : null
}

export interface RecordingPauseAcknowledgement {
  action: 'pause' | 'resume'
  state: 'paused' | 'recording'
  logical_media_time_ms: number
  videoStreams?: RecordingVideoStreams
}

/** One live control response may update only the capture that issued it. */
export interface RecordingPauseControlLease {
  captureId: string
  generation: number
}

/**
 * Tracks capture replacement, request replacement, and unmount as one local
 * lifetime. A delayed acknowledgement must prove its lease before React may
 * expose it as the state of the current recording.
 */
export class RecordingPauseControlLifetime {
  private captureId: string | null = null
  private generation = 0
  private mounted = true

  mount(): void {
    this.mounted = true
  }

  replaceCapture(captureId: string | null): void {
    this.generation += 1
    this.captureId = captureId
  }

  clearCapture(): void {
    this.replaceCapture(null)
  }

  unmount(): void {
    this.mounted = false
    this.clearCapture()
  }

  begin(captureId: string): RecordingPauseControlLease | null {
    if (!this.mounted || this.captureId !== captureId) return null
    this.generation += 1
    return { captureId, generation: this.generation }
  }

  isCurrent(lease: RecordingPauseControlLease): boolean {
    return this.mounted
      && this.captureId === lease.captureId
      && this.generation === lease.generation
  }
}

export function recordingPauseCapability(value: unknown): RecordingPauseCapability {
  if (!value || typeof value !== 'object') return NO_RECORDING_PAUSE_CAPABILITY
  const source = value as Record<string, unknown>
  const incompatible = Array.isArray(source.incompatible)
    ? source.incompatible.flatMap((entry) => {
      if (!entry || typeof entry !== 'object') return []
      const item = entry as Record<string, unknown>
      return typeof item.feature === 'string' && typeof item.reason === 'string'
        ? [{ feature: item.feature, reason: recordingNotice(item.reason, 'This option cannot be used with Pause and resume. Turn it off before recording.') }]
        : []
    })
    : []
  return {
    supported: source.supported === true,
    detail: typeof source.detail === 'string' ? recordingNotice(source.detail, 'Pause and resume are unavailable with these settings. Choose a supported recording setup.') : NO_RECORDING_PAUSE_CAPABILITY.detail,
    incompatible,
  }
}

/** Reject an incomplete acknowledgement so the UI never flips state on dispatch alone. */
export function recordingPauseAcknowledged(
  value: unknown,
  action: 'pause' | 'resume',
  captureId: string,
): RecordingPauseAcknowledgement | null {
  if (!value || typeof value !== 'object') return null
  const source = value as Record<string, unknown>
  const expectedState = action === 'pause' ? 'paused' : 'recording'
  if (source.capture_id !== captureId || source.action !== action || source.state !== expectedState) return null
  const ms = source.logical_media_time_ms
  if (typeof ms !== 'number' || !Number.isSafeInteger(ms) || ms < 0) return null

  const { generation, selected_streams: selected, awaiting_streams: awaiting } = source
  if (generation !== undefined || selected !== undefined || awaiting !== undefined) {
    if (typeof generation !== 'number' || !Number.isSafeInteger(generation) || generation < 1
      || !Array.isArray(selected) || selected.length === 0 || !Array.isArray(awaiting) || awaiting.length !== 0) return null
  } else if (source.saved !== true) {
    // Older recorders return a saved boundary receipt in place of stream acknowledgements.
    return null
  }
  const videoStreams = recordingVideoStreams(selected)
  return { action, state: expectedState, logical_media_time_ms: ms, ...(videoStreams ? { videoStreams } : {}) }
}
