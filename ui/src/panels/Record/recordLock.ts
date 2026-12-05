import type { GreyConditions } from '../../lib/availability/types'
import type { RecordingPauseState } from './recordingPause'

/**
 * Why the Record settings cannot change right now. One value for the whole page,
 * so every group of settings says the same words (GREYING.md, one condition one sentence).
 * `recording` is a running take; `countdown` the start countdown (a modal window, so only
 * the agent can see this one); `starting` the moment between Start and the first frame;
 * `saving` the finish after Stop.
 */
export type RecordLock = 'recording' | 'checking' | 'unknown' | 'countdown' | 'starting' | 'saving'

export interface RecordLockFacts {
  countdownActive: boolean
  countdownStarting: boolean
  /** The recording phase of the page: idle, recording, finalizing, ... */
  phase: string
  pauseState?: RecordingPauseState
  pausedSettingsAvailable?: boolean
}

/** Source settings can change only after the recorder confirms a stable pause. */
export function recordLockOf(facts: RecordLockFacts, scope: 'capture' | 'source' = 'capture'): RecordLock | null {
  if (facts.countdownActive) return 'countdown'
  if (facts.countdownStarting) return 'starting'
  if (facts.phase === 'recording') {
    if (facts.pauseState === 'unknown') return 'unknown'
    if (facts.pauseState === 'pausing' || facts.pauseState === 'resuming') return 'checking'
    return scope === 'source' && facts.pauseState === 'paused' && facts.pausedSettingsAvailable ? null : 'recording'
  }
  if (facts.phase === 'finalizing') return 'saving'
  return null
}

/**
 * Conditions of a CONFIGURATION setting (camera on or off, source, frame rate, quality, countdown, pause):
 * every lock holds it. The countdown is a modal window, so the person never sees its lock: it reads like
 * "starting" for the agent. `legacyBusy` is today's undifferentiated flag of a caller that does not pass
 * a lock yet: it keeps the control greyed, with the common sentence for "an operation is running".
 */
export function configLockConditions(lock: RecordLock | null | undefined, legacyBusy = false): GreyConditions {
  return {
    'record.locked-recording': lock === 'recording',
    'record.pause-checking': lock === 'checking',
    'record.pause-unknown': lock === 'unknown',
    'record.exit-starting': lock === 'starting' || lock === 'countdown',
    'record.exit-finalizing': lock === 'saving',
    'operation.running': lock === undefined && legacyBusy,
  }
}

/**
 * Conditions of a LIVE-ADJUST setting (camera position and size, background, the live timer): these
 * stay usable while recording, so only the start, the countdown and the save hold them.
 */
export function liveLockConditions(lock: RecordLock | null | undefined, legacyBusy = false): GreyConditions {
  return {
    'record.pause-checking': lock === 'checking',
    'record.pause-unknown': lock === 'unknown',
    'record.exit-starting': lock === 'starting' || lock === 'countdown',
    'record.exit-finalizing': lock === 'saving',
    'operation.running': lock === undefined && legacyBusy,
  }
}

/** Conditions of a control that touches a sound device (the microphone input, a sound test). */
export function soundLockConditions(lock: RecordLock | null | undefined, otherTestRunning: boolean, legacyBusy = false): GreyConditions {
  return {
    ...configLockConditions(lock, legacyBusy),
    'record.sound-test-running': otherTestRunning,
  }
}
