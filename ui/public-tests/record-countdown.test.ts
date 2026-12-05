import { strict as assert } from 'node:assert'
import { readFileSync } from 'node:fs'
import { dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import {
  countdownRemainingSeconds,
  RecordingCountdownGuard,
} from '../src/panels/Record/recordingCountdown'

const guard = new RecordingCountdownGuard()
const first = guard.begin()
assert.equal(guard.isCurrent(first), true, 'a new countdown owns its timer generation')
guard.cancel()
assert.equal(guard.isCurrent(first), false, 'cancelling wins a timer/cancel race before capture starts')
let startsAfterCancel = 0
assert.equal(
  guard.handoff(first, () => { startsAfterCancel += 1 }),
  false,
  'a zero callback queued before Cancel cannot claim the start handoff',
)
assert.equal(startsAfterCancel, 0, 'Cancel before zero leaves onStart at zero calls')
const second = guard.begin()
assert.equal(guard.isCurrent(second), true, 'a replacement countdown receives a fresh generation')
let startsAtZero = 0
assert.equal(guard.handoff(second, () => { startsAtZero += 1 }), true, 'zero may hand off once')
assert.equal(guard.handoff(second, () => { startsAtZero += 1 }), false, 'a queued repeat cannot hand off twice')
assert.equal(startsAtZero, 1, 'the zero handoff calls onStart exactly once')
assert.equal(countdownRemainingSeconds(3_000, 1), 3, 'the first visible beat remains 3')
assert.equal(countdownRemainingSeconds(3_000, 2_001), 1, 'the final visible beat remains 1')
assert.equal(countdownRemainingSeconds(3_000, 3_001), 0, 'zero is the start handoff only')

const uiRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const panel = readFileSync(resolve(uiRoot, 'src/panels/Record/index.tsx'), 'utf8')
const control = readFileSync(resolve(uiRoot, 'src/panels/Record/RecordingCountdownControl.tsx'), 'utf8')
const overlay = readFileSync(resolve(uiRoot, 'src/panels/Record/RecordingCountdownOverlay.tsx'), 'utf8')
const model = readFileSync(resolve(uiRoot, 'src/panels/Record/recordingCountdown.ts'), 'utf8')
const session = readFileSync(resolve(uiRoot, 'src/app/useRecordingSession.ts'), 'utf8')
assert.match(model, /RECORDING_COUNTDOWN_CHOICES = \[0, 3, 5\]/, 'all requested countdown choices remain available')
assert.match(control, /RECORDING_COUNTDOWN_CHOICES\.map/, 'the choices remain in one setup control')
assert.match(panel, /countdown\.active/, 'countdown is distinct from live recording')
assert.match(control, /'data-cut-rec-countdown':/, 'each countdown choice keeps its own identity attribute')
assert.match(control, /'data-cut-action': 'record-countdown-choice'/, 'one literal action id covers the repeated choices')
assert.match(overlay, /data-cut-action="record-countdown-cancel"/, 'a stable cancellation route is rendered')
assert.match(session, /event\.key === 'Escape' && countdownRef\.current !== null[\s\S]*cancelCountdown\(\)/, 'Escape cancels setup before capture')
assert.match(session, /if \(countdownRef\.current !== null\)[\s\S]*cancelCountdown\(\)[\s\S]*toggleGateRef\.current\.claim/, 'F9 cancels a pending countdown through the shared transport')
assert.match(overlay, /onToggle\(\)/, 'overlay F9 uses the same stamped transport path as global and document F9')
assert.match(session, /if \(busyRef\.current \|\| captureRef\.current \|\| unknownStartRef\.current\) return/, 'a synchronous in-flight guard rejects duplicate Start')
assert.match(session, /countdownGuardRef\.current\.handoff\(generation,[\s\S]*void start\(selected\)/, 'only the current countdown can hand off once')
assert.match(session, /validateRecordingPreset\(preset, doctor\.result\)/, 'zero rechecks current source and device admission before native Start')
assert.match(session, /sameProjectIdentity\(initialProjectIdentity, projectRef\.current\?\.project_identity\)/, 'zero rejects a project change during admission')
assert.match(panel, /notReady: startAllowed === false/, 'the visible Start retains its source-admission guard')
assert.match(panel, /data-cut-rec-starting-transport/, 'the UI visibly remains busy while the start request is pending')
assert.match(session, /if \(countdownRef\.current !== null\) window\.clearInterval/, 'a zero-valued interval handle is cleaned up')
assert.match(overlay, /Recording has not started yet/, 'the overlay does not imply an active recording')
assert.match(overlay, /<Dialog[\s\S]*onClose=\{onCancel\}/, 'the countdown is the shared modal Dialog: focus trap and Escape cancel before capture')

console.log('PASS recording countdown choices, cancellation race, and keyboard contract')
