import assert from 'node:assert/strict'
import { recordingCaptureSafetyPresentation } from '../src/panels/Record/recordingCaptureSafetyModel'
import type { ScreenRecordStatusResult } from '../src/lib/clientResults'

type SourceLifecycle = ScreenRecordStatusResult['source_lifecycle']
type ControllerPlacement = ScreenRecordStatusResult['controller_placement']

const source = (state: SourceLifecycle['state']): SourceLifecycle => ({ state, reason: 'Observed by the native capture owner.' })
const placement = (state: ControllerPlacement['state']): ControllerPlacement => ({ state, reason: 'Observed by a native platform path.' })

assert.equal(
  recordingCaptureSafetyPresentation(source('active'), placement('excluded')).controllerTone,
  'safe',
  'only an observed native exclusion earns the safe controller treatment',
)
assert.deepEqual(
  recordingCaptureSafetyPresentation(source('active'), placement('not_excluded')),
  {
    sourceLabel: 'Native source active',
    controllerLabel: 'Cut appears when visible on the selected display',
    controllerTone: 'muted',
  },
  'a visible Cut window in a display capture is described without claiming it was excluded',
)
assert.equal(
  recordingCaptureSafetyPresentation(source('active'), placement('auto_hidden')).controllerTone,
  'safe',
  'an observed auto-hide may be presented as safe without claiming exclusion',
)
assert.equal(
  recordingCaptureSafetyPresentation(source('active'), placement('refused')).controllerTone,
  'warning',
  'a native refusal remains visibly distinct from a successful exclusion',
)
assert.equal(
  recordingCaptureSafetyPresentation(source('terminal'), placement('unavailable')).controllerTone,
  'muted',
  'unverified placement never becomes a success indication',
)
assert.equal(
  recordingCaptureSafetyPresentation(source('source_lost'), placement('unavailable')).sourceLabel,
  'Selected source closed',
  'only an observed selected-source close gets the source-loss label',
)
assert.equal(
  recordingCaptureSafetyPresentation(source('unavailable'), placement('unavailable')).sourceLabel,
  'Source-loss monitoring unavailable',
  'a backend without a close signal stays visibly unavailable rather than inferred',
)

for (const state of ['active', 'awaiting_first_frame', 'source_lost', 'unavailable', 'terminal'] as const) {
  const result = recordingCaptureSafetyPresentation(source(state), placement('unavailable'))
  assert.equal(result.controllerTone, 'muted', `unverified controller placement stays muted for ${state}`)
}
assert.equal(recordingCaptureSafetyPresentation(source('awaiting_first_frame'), placement('unavailable')).sourceLabel,
  'Waiting for the recording source')
assert.equal(recordingCaptureSafetyPresentation(source('terminal'), placement('unavailable')).sourceLabel,
  'Native capture ended')
assert.deepEqual(recordingCaptureSafetyPresentation(source('active'), placement('refused')),
  { sourceLabel: 'Native source active', controllerLabel: 'Controller exclusion was refused', controllerTone: 'warning' },
  'the presentation preserves a native refusal even while capture remains active')

console.log('PASS recording capture lifecycle and controller-placement truth')
