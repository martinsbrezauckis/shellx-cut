import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import {
  RECORDING_EXIT_REASON_MAX_CHARS,
  recordingWorkspaceAdmission,
  recordingWorkspaceTransitionAllowed,
} from '../src/panels/Record/recordingWorkspaceAdmission'

for (const phase of ['countdown', 'starting', 'recording', 'finalizing', 'recovery'] as const) {
  const admission = recordingWorkspaceAdmission(phase)
  assert.equal(admission.blocked, true, `${phase} retains the mounted Record owner`)
  assert.match(admission.reason ?? '', /recording|countdown|Edit/, `${phase} exposes an exit reason`)
  assert.equal(recordingWorkspaceTransitionAllowed('record', 'edit', admission), false,
    `${phase} cannot unmount Record for Edit`)
  assert.equal(recordingWorkspaceTransitionAllowed('record', 'library', admission), false,
    `${phase} cannot unmount Record for Library`)
}

// The top bar shows the reason in one line: every reason fits the limit it is sized for, and the
// two that name a stay-here rule say both what is happening and where to stay.
for (const phase of ['countdown', 'starting', 'recording', 'finalizing', 'recovery'] as const) {
  const reason = recordingWorkspaceAdmission(phase).reason ?? ''
  assert.ok(reason.length <= RECORDING_EXIT_REASON_MAX_CHARS,
    `${phase}: ${reason.length} characters is over the ${RECORDING_EXIT_REASON_MAX_CHARS} the top bar is sized for`)
}
assert.equal(RECORDING_EXIT_REASON_MAX_CHARS, 52)
assert.equal(recordingWorkspaceAdmission('finalizing').reason, 'Wait for the recording to finish saving.')
assert.equal(recordingWorkspaceAdmission('starting').reason, 'Wait for the recording to start.')

const idle = recordingWorkspaceAdmission('idle')
assert.equal(recordingWorkspaceTransitionAllowed('record', 'edit', idle), true,
  'a terminal recorder permits the ordinary Back to Edit route')
assert.equal(recordingWorkspaceTransitionAllowed('edit', 'library', recordingWorkspaceAdmission('recording')), true,
  'the admission only governs exits from an actually mounted Record workspace')

const root = fileURLToPath(new URL('../src/', import.meta.url))
const read = (path: string) => readFileSync(new URL(path, `file://${root}`), 'utf8')
const app = read('App.tsx')
const topBar = read('topbar/RecordingTopBar.tsx')
const modeTabs = read('topbar/WorkspaceModeTabs.tsx')
const sequenceSwitcher = read('topbar/SequenceSwitcher.tsx')
const surfaceEvents = read('app/useAppSurfaceEvents.ts')
const sourceNavigation = read('app/useSourceNavigationController.ts')
const keyboard = read('app/useAppKeyboardController.ts')
const record = read('panels/Record/index.tsx')

assert.match(record, /onWorkspaceAdmissionChange\?\.\(recordingWorkspaceAdmission\(admissionPhase\)\)/,
  'the mounted recorder reports its live app-session phase rather than always reporting idle')

assert.match(app, /useRecordingWorkspaceNavigation\(layout, setRawLayout\)/,
  'App uses one guarded layout entry point instead of an independent Back-only flag')
assert.match(app, /onRecordWorkspaceAdmission=\{reportRecordingWorkspaceAdmission\}/,
  'the mounted Record surface reports its owned lifecycle to App without lifting recorder state')
assert.match(app, /response\?\.mode === 'no_project'[\s\S]*?recordingWorkspaceAdmission\.blocked[\s\S]*?deferredProjectChange\.current = true[\s\S]*?return finish\(nextProject\)/,
  'a confirmed no-project response defers the provider reset while Record owns a capture')
assert.match(app, /if \(recordingWorkspaceAdmission\.blocked \|\| !deferredProjectChange\.current\) return[\s\S]*?void onProjectSwitched\(\)/,
  'the deferred project reset resumes after the recorder reaches a safe terminal state')
assert.match(app, /backDisabled=\{recordingWorkspaceAdmission\.blocked\}[\s\S]*?backReason=\{recordingWorkspaceAdmission\.reason\}/,
  'Recording chrome receives the current admission and reason')
assert.match(topBar, /<AvailabilityGroup id="record-exit"[\s\S]*?blocked="grey"[\s\S]*?<WorkspaceModeTabs mode="record"/,
  'Recording chrome keeps the shared mode switch inside the one exit group that greys it with the capture phase rule')
assert.match(topBar, /'record\.exit-countdown'[\s\S]*?'record\.exit-starting'[\s\S]*?'record\.exit-recording'[\s\S]*?'record\.exit-finalizing'[\s\S]*?'record\.exit-recovery'/,
  'the exit group asks the five common rules, one per capture phase')
assert.match(modeTabs, /'data-cut-mode': 'edit'[\s\S]*?'data-cut-action': 'record-back-edit'/,
  'the Record Edit tab retains its action')
assert.match(modeTabs, /'data-cut-record-back-blocked': blocked \? 'true' : undefined/,
  'the Record Edit tab visibly exposes its blocked state')
assert.match(modeTabs, /availability: inRecord \? exitAnswer : undefined/,
  'the greyed Edit tab takes its answer from the group (never the native disabled attribute)')
assert.match(modeTabs, /'aria-describedby': blocked \? exitReasonId : undefined/,
  'the blocked Edit tab remains linked to the exact admission reason')
assert.match(modeTabs, /const inRecord = mode === 'record'/,
  'the exit admission applies only while Record is the mounted workspace (the Edit tab of the Record bar)')
assert.match(topBar, /<AvailabilityGroup id="record-exit"[\s\S]*?<SequenceSwitcher/,
  'the shared active-sequence control sits in the exit group: visible but greyed while Record owns the capture destination')
assert.match(sequenceSwitcher, /const menuOpen = open && !blocked/,
  'a disabled sequence context also closes any already-open project mutation menu')
assert.match(surfaceEvents, /if \(!showEditor\(\)\) return false/,
  'agent and document surface routes refuse before they claim to open Edit')
assert.match(sourceNavigation, /const moved = setLayout[\s\S]*?if \(!moved\) return/,
  'source-reveal navigation does not publish a destination after a refused exit')
assert.match(keyboard, /if \(!setLayout\([\s\S]*?workspaceMode: 'edit'[\s\S]*?\)\) return/,
  'global editor shortcuts do not add follow-up effects after a refused exit')

console.log('PASS recording workspace admission retains live ownership across app navigation routes')
