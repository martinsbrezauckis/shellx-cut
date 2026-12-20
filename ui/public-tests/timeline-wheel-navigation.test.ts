import assert from 'node:assert/strict'
import { test } from 'node:test'
import { wheelPan } from '../src/panels/Timeline/wheelNavigation.ts'

const pan = (header: boolean, deltaX: number, deltaY: number, shift = false) => wheelPan({ header, shift, deltaX, deltaY }, 40)

test('ordinary wheel over a track header moves through tracks', () => {
  assert.deepEqual(pan(true, 0, 160), { axis: 'vertical', delta: 160 })
  assert.deepEqual(pan(true, 0, -160), { axis: 'vertical', delta: -160 })
})

test('wheel over clips pans through time and keeps the existing clamp', () => {
  assert.deepEqual(pan(false, 0, 160), { axis: 'horizontal', delta: 40 })
  assert.deepEqual(pan(false, 0, -160), { axis: 'horizontal', delta: -40 })
})

test('horizontal trackpad motion and Shift retain their axes over headers and clips', () => {
  assert.deepEqual(pan(true, 90, 12), { axis: 'horizontal', delta: 40 })
  assert.deepEqual(pan(false, 90, 12), { axis: 'horizontal', delta: 40 })
  assert.deepEqual(pan(false, 0, 160, true), { axis: 'vertical', delta: 160 })
})

test('Shift scrolls through tracks when WebKitGTK reports only horizontal motion', () => {
  for (const header of [false, true]) {
    assert.deepEqual(pan(header, 64, 0, true), { axis: 'vertical', delta: 64 })
    assert.deepEqual(pan(header, -89, 0, true), { axis: 'vertical', delta: -89 })
    assert.deepEqual(pan(header, 72, 8, true), { axis: 'vertical', delta: 8 })
  }
})
