import assert from 'node:assert/strict'
import { firstUseRecordingPreset, validateRecordingPreset } from '../src/app/recordingPreset'
import { recordingSourcePreviewTarget } from '../src/panels/Record/recordingNativeSourcePreview'

const monitors = [
  { id: 'shellx-monitor-v1:primary-opaque', index: 1, name: 'Same display name', width: 1920, height: 1080, primary: true },
  { id: 'shellx-monitor-v1:second-opaque', index: 2, name: 'Same display name', width: 1920, height: 1080, primary: false },
]
const doctor = { start_allowed: true, monitors }
const preset = firstUseRecordingPreset(doctor)
assert.equal(preset?.source.kind, 'display')
if (!preset || preset.source.kind !== 'display') throw new Error('expected an exact display preset')
assert.equal(preset.source.monitorId, monitors[0].id, 'first use stores the native identity, not display copy')
assert.equal(validateRecordingPreset(preset, doctor), null)
assert.match(validateRecordingPreset(preset, { ...doctor, monitors: [monitors[1]] }) ?? '', /saved display/i,
  'an absent exact display is refused even when the remaining display has the same name and size')
assert.deepEqual(
  recordingSourcePreviewTarget({ state: 'available', source_selection: 'exact' }, 'display', monitors, 2, [], null)?.source,
  { kind: 'monitor', monitor_id: monitors[1].id },
  'preview resolves the chosen current display to its exact native identity',
)
assert.equal(
  recordingSourcePreviewTarget({ state: 'available', source_selection: 'exact' }, 'display', [monitors[1]], 1, [], null),
  null,
  'a stale display ordinal does not substitute another display',
)

console.log('PASS exact monitor identity in recording preset and preview')
