import assert from 'node:assert/strict'
import { parseRecordingPreset, validateRecordingPreset } from '../src/app/recordingPreset'
import { recordingSourcePreviewTarget } from '../src/panels/Record/recordingNativeSourcePreview'
import { windowEntries } from '../src/panels/Record/recordingSourceList'

const windows = [
  { id: 'windows-hwnd-v1:1:101', title: 'Same title', app: 'Editor' },
  { id: 'windows-hwnd-v1:2:202', title: 'Same title', app: 'Editor' },
]
const options = windowEntries(windows)[0].options
assert.equal(options[1].value, `win:${windows[0].id}`)
assert.equal(options[2].value, `win:${windows[1].id}`)
assert.equal(options[1].label, options[2].label,
  'display-identical windows still retain distinct native option values')

const preset = parseRecordingPreset({
  schema: 'shellx-cut/recording-preset/1', source: { kind: 'window', windowId: windows[0].id },
  fps: 30, durationMs: null, audio: false, systemAudio: false, keys: false, raw: false,
})
assert.ok(preset)
assert.equal(validateRecordingPreset(preset, { start_allowed: true, window_capture_supported: true, windows }), null)
assert.match(validateRecordingPreset(preset, { start_allowed: true, window_capture_supported: true, windows: [windows[1]] }) ?? '', /saved window/i,
  'a reused or vanished native window cannot be replaced by its title twin')
assert.deepEqual(
  recordingSourcePreviewTarget({ state: 'available', source_selection: 'exact' }, 'window', [], null, windows, windows[0].id)?.source,
  { kind: 'window', window_id: windows[0].id },
)
assert.equal(
  recordingSourcePreviewTarget({ state: 'available', source_selection: 'exact' }, 'window', [], null, [windows[1]], windows[0].id),
  null,
  'preview refuses a stale window id instead of selecting the title twin',
)

console.log('PASS exact window identity in source list, recording preset and preview')
