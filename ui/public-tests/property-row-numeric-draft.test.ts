// PropertyRow numeric draft regression — a signed/decimal value remains text
// until the single blur/Enter commit. The row's field is the shared NumberField;
// its number model decides what typed text means. This is source/UI unit coverage;
// native receipt qualification remains with the installed matrix.

import assert from 'node:assert/strict'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { decideCommit, previewValue } from '../src/ds/inputs/numberModel'

// This project compiles JSX with the classic runtime. The product shell supplies
// React globally; mirror that environment before dynamically importing the TSX
// component for markup coverage.
;(globalThis as typeof globalThis & { React?: { createElement: typeof createElement } }).React = { createElement }
const { default: PropertyRow } = await import('../src/components/inspector/PropertyRow')

const props = {
  label: 'Gain',
  value: 0,
  min: -60,
  max: 12,
  step: 0.5,
  default: 0,
  propKey: 'gain',
  onCommit: () => {},
}

// Keep unfinished values as text. They must neither clamp to zero nor issue a
// preview/commit value before the user finishes the number.
const preview = (text: string) => previewValue(text, 1, 'clamp', props.min, props.max)
assert.equal(preview('-'), null)
assert.equal(preview('-.'), null)
assert.equal(preview(''), null)
assert.equal(preview('-6'), -6)
assert.equal(preview('-.5'), -0.5)
assert.equal(preview('-99'), -60, 'completed values retain existing clamp bounds')
assert.equal(preview('0x10'), null, 'hex is not decimal text input')
assert.equal(preview(' 1'), 1, 'the shared field trims surrounding spaces')
assert.deepEqual(decideCommit('-', 1, 'clamp', props.min, props.max), { kind: 'revert' }, 'an unfinished sign commits nothing')
assert.deepEqual(decideCommit('-99', 1, 'clamp', props.min, props.max), { kind: 'commit', value: -60 })

// The row renders the stable selectors on the shared parts: a text-backed decimal
// entry (spinbutton), the slider's thumb and the reset.
const initial = renderToStaticMarkup(createElement(PropertyRow, props))
assert.match(initial, /data-cut-prop="gain"/)
assert.match(initial, /data-cut-prop-input="gain"/)
assert.match(initial, /data-cut-prop-slider="gain"/)
assert.match(initial, /data-cut-prop-reset="gain"/)
assert.match(initial, /role="spinbutton"/)
assert.match(initial, /aria-valuemin="-60"/)
assert.match(initial, /aria-valuemax="12"/)
assert.match(initial, /aria-valuenow="0"/)
assert.match(initial, /value="0\.0"/)
assert.match(initial, /data-cut-availability-rule="inspector\.nothing-to-reset"/, 'a row at its default greys its reset with a reason')
assert.doesNotMatch(initial, /<input[^>]*\bdisabled\b/, 'no native disabled on a wired control')

const external = renderToStaticMarkup(createElement(PropertyRow, { ...props, value: -6 }))
assert.match(external, /value="-6\.0"/, 'external committed values retain signed formatting')
assert.doesNotMatch(external, /data-cut-availability-rule="inspector\.nothing-to-reset"/, 'a changed row keeps its reset ready')

console.log('PASS PropertyRow signed/decimal numeric draft and shared-field contract')
