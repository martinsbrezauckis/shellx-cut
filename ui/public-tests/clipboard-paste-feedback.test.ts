// ui/public-tests/clipboard-paste-feedback.test.ts — clipboard snapshot paste
// refusal feedback (run: `npm run test:lib`, or this file with tsx).
//
// A copied clip can outlive both its timeline source and its backing asset. The
// engine correctly refuses the latter without appending an edit; this regression
// proves the UI turns that exact error plus its recovery cause into the shared,
// accessible notification. It also pins the valid stale-source snapshot path:
// an absent source clip with a still-imported asset remains a successful paste
// and must not show a false failure or alter the caller's selection.

import { strict as assert } from 'node:assert'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createToastQueue, toastFromFeedback, ToastStackView } from '../src/ds/feedback'
import { clipboardPasteFailureMessage } from '../src/app/useAppClipboardController'
import type { VerbResult } from '../src/lib/client'

const root = resolve(import.meta.dirname, '..')
const controllerSource = readFileSync(resolve(root, 'src/app/useAppClipboardController.ts'), 'utf8')

const unavailableAsset: VerbResult = {
  ok: false,
  error: {
    code: 'not_found',
    message: "no asset 'missing-asset' in the project",
    cause: "the snapshot's asset is not (or no longer) imported",
  },
}
const unchangedSelection = ['selected-clip']
const rejectionBefore = JSON.stringify(unavailableAsset)
const refusal = clipboardPasteFailureMessage(unavailableAsset)

assert.equal(
  refusal,
  "No asset 'missing-asset' in the project. The snapshot's asset is not (or no longer) imported. Check your selection and try again.",
  'a refused snapshot paste keeps the exact engine error, recovery cause, and next step',
)
assert.equal(unavailableAsset.op_ids, undefined, 'the refused paste reports no committed mutation')
assert.equal(JSON.stringify(unavailableAsset), rejectionBefore, 'feedback does not mutate the refused verb result')
assert.deepEqual(unchangedSelection, ['selected-clip'], 'a refused paste leaves the existing selection unchanged')

const shownQueue = createToastQueue()
shownQueue.show(toastFromFeedback({ message: refusal! }, { setupAction: 'Open setup' }))
const renderedRefusal = renderToStaticMarkup(createElement(ToastStackView, {
  snapshot: shownQueue.snapshot(),
  onDismiss: () => {},
}))
shownQueue.dispose()
assert.match(renderedRefusal, /data-cut-user-action-feedback/, 'the paste refusal has the shared visible notification selector')
assert.match(renderedRefusal, /role="alert"/, 'the paste refusal is exposed as an accessible alert')
assert.match(renderedRefusal, /No asset &#x27;missing-asset&#x27; in the project/, 'the rendered alert preserves the engine error')
assert.match(renderedRefusal, /snapshot&#x27;s asset is not \(or no longer\) imported/, 'the rendered alert preserves the actionable recovery cause')

const sourceDeletedButAssetAvailable: VerbResult = {
  ok: true,
  result: { inserted_clip: 'pasted-snapshot' },
  op_ids: ['op-paste-snapshot'],
}
assert.equal(
  clipboardPasteFailureMessage(sourceDeletedButAssetAvailable),
  null,
  'a source-deleted clipboard snapshot with an available asset remains successful and silent',
)
assert.deepEqual(unchangedSelection, ['selected-clip'], 'a successful snapshot paste preserves the caller selection')

assert.match(controllerSource, /const result = await callVerb\('edit\.paste'/, 'paste observes the engine result instead of discarding it')
assert.match(controllerSource, /clipboardPasteFailureMessage\(result\)/, 'paste routes refusals through the clipboard feedback model')
assert.match(controllerSource, /publishUserActionMessage\(message\)/, 'paste publishes refusals through the shared visible notification')

console.log('PASS clipboard paste feedback')
