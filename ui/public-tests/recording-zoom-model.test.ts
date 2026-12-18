import { test } from 'node:test'
import assert from 'node:assert/strict'
import { zoomLabel, speedPatch, videoUpdateStatus } from '../src/panels/Inspector/recordingZoomModel'
test('labels use timeline time and ownership', () => {
 assert.equal(zoomLabel({scale:2,origin:'manual',timeline:{start_ms:1500,end_ms:3500}}), '1.5–3.5 s · 2× · Mine')
})
test('speed presets preserve normal ramps', () => {
 assert.deepEqual(speedPatch('Normal'), {ramp_in_ms:550,ramp_out_ms:500})
})

test('video update reports Undo only for a retained, previously available video', () => {
 const earlier = { status: 'kept', message: 'Open Settings to review storage.' } as const
 assert.equal(videoUpdateStatus(earlier), 'Video updated. Undo restores the previous video.')
 assert.equal(videoUpdateStatus(earlier, true), 'Video rebuilt.')
 assert.equal(videoUpdateStatus(undefined), 'Video updated.')
 assert.equal(videoUpdateStatus({ ...earlier, status: 'removed' }), 'Video updated.')
 assert.match(videoUpdateStatus({ ...earlier, reason: 'ownership could not be recorded' }), /ownership/)
 assert.match(videoUpdateStatus({ ...earlier, warning: 'Check the file.' }), /Check the file/)
})
