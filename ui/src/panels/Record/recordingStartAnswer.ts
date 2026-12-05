import type { GreyConditions } from '../../lib/availability/types'
import { greyAnswer } from '../../lib/availability/greyRules'

// What stops Start, in the order the person meets it. The Start button, the Rehearse button and the
// F9 start guard all read this one list, so every route says the same words (one condition, one sentence).

/** The page's facts that decide whether a take can start. Unknown facts are false: they never grey. */
export interface StartFacts {
  /** The start countdown runs or Start was pressed and the take is starting. */
  starting: boolean
  /** An earlier start could not be confirmed; only restarting the app clears it. */
  admissionUnknown: boolean
  /** A microphone or system sound test is running. */
  soundTestRunning: boolean
  /** The typed frame rate is not a valid, applied rate. */
  frameRateDraft: boolean
  /** The source checks are still running (the answer is not in yet). */
  checksRunning: boolean
  /** macOS screen recording permission is missing. */
  permissionNeeded: boolean
  /** The capture check says screen capture cannot start. */
  notReady: boolean
  /** Show keystrokes is ticked and pointer and keyboard access is missing. */
  keysNeedAccess: boolean
  /** No current screen or window is chosen (none, closed, changed, or not recordable here). */
  sourceMissing: boolean
  regionNeedsArea?: boolean
  /** Pause and resume is on and no listed exact display is chosen. */
  pauseNeedsDisplay: boolean
  /** The camera is on and has no usable device. */
  cameraUnusable: boolean
}

/** Conditions of the Start button, first holding one decides. */
export function startConditions(f: StartFacts): GreyConditions {
  return {
    'record.start-unconfirmed': f.admissionUnknown,
    'record.sound-test-running': f.soundTestRunning,
    'record.frame-rate-draft': f.frameRateDraft,
    'record.checks-running': f.checksRunning,
    'record.screen-permission': f.permissionNeeded,
    'record.capture-not-ready': f.notReady,
    'record.keys-need-access': f.keysNeedAccess,
    'record.region-no-selection': f.regionNeedsArea,
    'record.source-none': f.sourceMissing,
    'record.pause-needs-display': f.pauseNeedsDisplay,
    'record.camera-unusable': f.cameraUnusable,
  }
}

/**
 * Conditions of Rehearse: a three-second picture test needs a current source, finished checks and an
 * applied frame rate. It records no sound, camera, keystrokes or Pause take, so those never hold it.
 */
export function rehearseConditions(f: StartFacts): GreyConditions {
  return {
    'record.start-unconfirmed': f.admissionUnknown,
    'record.exit-starting': f.starting,
    'record.frame-rate-draft': f.frameRateDraft,
    'record.checks-running': f.checksRunning,
    'record.screen-permission': f.permissionNeeded,
    'record.capture-not-ready': f.notReady,
    'record.source-none': f.sourceMissing,
  }
}

/** The sentence of the first holding condition, or null when the take can start. */
export function startSentence(conditions: GreyConditions): string | null {
  const answer = greyAnswer(conditions)
  return answer.state === 'ready' ? null : answer.reason
}
