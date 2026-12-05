import { strict as assert } from 'node:assert'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  CameraControl,
  type CameraCapability,
} from '../src/panels/Record/CameraControl'
import { defaultStudioState } from '../src/panels/Record/studioTypes'

const ready: CameraCapability = {
  supported: true,
  detail: 'Camera sources available.',
  devices: [{ id: 'front', label: 'Front camera', state: 'ready', detail: 'Ready to record.' }],
}
const layout = defaultStudioState().camera
const callbacks = {
  onEnabled: () => {}, onDevice: () => {}, onPosition: () => {},
  onShape: () => {}, onSize: () => {}, onReset: () => {},
}
const render = (overrides: Partial<Parameters<typeof CameraControl>[0]> = {}) => renderToStaticMarkup(createElement(CameraControl, {
  capability: ready, enabled: true, deviceId: 'front', disabled: false,
  rawCapture: false, layout, liveAdjustDisabled: false, ...callbacks, ...overrides,
}))

const supported = render()
for (const corner of ['top_left', 'top_right', 'bottom_right', 'bottom_left']) {
  assert.match(supported, new RegExp(`data-cut-rec-camera-position="${corner}"`), `${corner} is directly visible`)
}
assert.match(supported, /data-cut-rec-camera-shape="circle"/)
assert.match(supported, /data-cut-rec-camera-shape="rounded_rect"/)
assert.match(supported, /data-cut-rec-camera-size-value="true">22%<\/output>/)
assert.match(supported, /data-cut-action="record-camera-layout-reset"/)
assert.doesNotMatch(supported, /data-cut-availability/, 'a ready camera carries no reason anywhere')

// No camera found (or the look-up failed): one sentence and the step, no switches, no layout.
const none = render({ capability: { supported: true, devices: [], detail: 'No camera source is available.' }, onRefreshSources: () => {} })
assert.match(none, /Connect a camera, then refresh the sources\./)
assert.match(none, /Refresh sources/)
assert.doesNotMatch(none, /data-cut-rec-camera-toggle|data-cut-rec-camera-position=/)
const failed = render({ capability: { supported: false, devices: [], detail: 'Camera capture is unavailable on this host.' } })
assert.match(failed, /Connect a camera, then refresh the sources\./)

// The first look-up still runs: a loading line, never a grey that blinks.
const checking = render({ cameraRead: 'checking', capability: { supported: false, devices: [], detail: '' } })
assert.match(checking, /Looking for cameras/)
assert.doesNotMatch(checking, /Connect a camera/)

// Camera off: only its switch. Raw mode and Pause and resume: one sentence with the step.
const off = render({ enabled: false })
assert.match(off, /data-cut-rec-camera-toggle/)
assert.doesNotMatch(off, /data-cut-rec-camera-position=|data-cut-rec-camera-separate|data-cut-rec-camera-device/)
assert.match(render({ rawCapture: true }), /Switch to Polished clip in Edit to use this\./)
assert.match(render({ pauseOn: true }), /Turn off Pause and resume to use this\./)

// A camera that is not ready keeps the layout usable: where it sits does not need the device. Its own words stay under the list.
const busy = { ...ready, devices: [{ ...ready.devices[0], state: 'busy' as const, detail: 'Camera is in use by another app.' }] }
const unavailable = render({ capability: busy })
assert.match(unavailable, /Camera is in use by another app\./)
assert.doesNotMatch(unavailable, /data-cut-rec-camera-shape="circle"[^>]*aria-disabled/)
assert.doesNotMatch(unavailable, /data-cut-action="record-camera-layout-reset"[^>]*aria-disabled/)

// While recording the settings wait (one line above them), the layout stays usable; while saving the layout waits too.
const recording = render({ lock: 'recording' })
assert.match(recording, /Stop the recording to change these settings\./)
assert.match(recording, /data-cut-action="record-camera-toggle"[^>]*aria-disabled="true"/)
assert.doesNotMatch(recording, /data-cut-action="record-camera-layout-reset"[^>]*aria-disabled/, 'the camera layout can still be adjusted while recording')
const permissionRequired: CameraCapability = {
  ...ready,
  devices: [{
    ...ready.devices[0], state: 'permission_required', detail: 'Camera access is needed to continue.', action: 'open_privacy_settings',
  }],
}
const unopened: CameraCapability = {
  ...ready,
  devices: [{ ...ready.devices[0], state: 'permission_required', detail: 'Start recording to open and check this camera.' }],
}
const unopenedCamera = render({ capability: unopened })
assert.match(unopenedCamera, /Start recording to open and check this camera\./)
assert.doesNotMatch(unopenedCamera, /Open privacy settings|data-cut-rec-permission-settings="camera"/)
assert.match(render({ capability: permissionRequired }), /Open privacy settings/)

const recordingCamera = render({ lock: 'recording', capability: permissionRequired })
assert.match(recordingCamera, /data-cut-rec-camera-device/)
assert.doesNotMatch(recordingCamera, /Camera access is needed|Open privacy settings|data-cut-rec-permission-settings="camera"/)

const saving = render({ lock: 'saving' })
assert.match(saving, /Wait for the recording to finish saving\./)
assert.match(saving, /data-cut-action="record-camera-layout-reset"[^>]*aria-disabled="true"/)

console.log('PASS visible camera layout controls and exact unavailable reasons')
