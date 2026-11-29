// app/recordExitAnswer.ts — the greying answer for "leaving Record is refused", by the capture's phase.
// Role: one place turns the Record exit phase (panels/Record/recordingWorkspaceAdmission) into the
// common rule `record.exit-*` so every route says the same sentence: the refusal toast of the app
// shell, the greyed palette rows, and (through the phase prop `backPhase`) the Record top bar.
// Rule ids are written out as literals: the greying check reads them as text.

import { greyAnswer } from '../lib/availability/greyRules'
import type { GreyAnswer } from '../lib/availability/types'
import type { RecordingWorkspaceAdmissionPhase } from '../panels/Record/recordingWorkspaceAdmission'

/** The answer for a phase, or null when leaving Record is allowed (`idle`). */
export function recordExitAnswer(phase: RecordingWorkspaceAdmissionPhase): GreyAnswer | null {
  const answer: GreyAnswer | { state: 'ready' } = (() => {
    switch (phase) {
      case 'countdown': return greyAnswer({ 'record.exit-countdown': true })
      case 'starting': return greyAnswer({ 'record.exit-starting': true })
      case 'recording': return greyAnswer({ 'record.exit-recording': true })
      case 'finalizing': return greyAnswer({ 'record.exit-finalizing': true })
      case 'recovery': return greyAnswer({ 'record.exit-recovery': true })
      default: return { state: 'ready' as const }
    }
  })()
  return answer.state === 'ready' ? null : answer
}
