import { strict as assert } from 'node:assert'
import { readFileSync } from 'node:fs'
import { manualArticleText } from '../src/manual/articleCopy'

const article = {
  id: 'one', label: 'First', group: 'setup', title: 'Make a cut', where: 'Timeline',
  description: 'Select a clip and split it.', requirement: 'Open a project', api: 'edit.split',
}
const text = manualArticleText(article, 'This control is unavailable here.')
assert.equal(text, 'Make a cut\nTimeline\n\nSelect a clip and split it.\n\nRequirement: Open a project\nDebug/API: edit.split\n\nThis control is unavailable here.')
assert.equal(manualArticleText(article).includes('This control is unavailable here.'), false)

const panel = readFileSync(new URL('../src/manual/LocalManualPanel.tsx', import.meta.url), 'utf8')
assert.match(panel, /data-cut-local-manual-copy/, 'copy button has a stable selector')
assert.match(panel, /manualArticleText\(article, unavailable\)/, 'the button copies the selected article')
assert.match(panel, /Page copied[\s\S]*Could not copy page/, 'copy success and failure are announced')
