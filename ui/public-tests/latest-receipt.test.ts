// After a project is opened again (or the app restarts), Review > Render history & checks
// reads the project's newest saved receipt back from the engine instead of saying
// "No render history yet" over a project that has receipts.

import { strict as assert } from 'node:assert'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { readLatestReceipt, withReceipt } from '../src/lib/latestReceipt'
import { renderReceiptFrom } from '../src/lib/events'

const saved = {
  render_id: 'render_007', ts: 't', output_path: '/p/exports/render_007.mp4', output_hash: 'sha256:abc',
  duration_ms: 1000, preset: 'standard', at_op: 'op_000009',
  checks: [{ name: 'duration_matches_edl', pass: true, details: {}, evidence: {} }],
  pass: true,
}

// The engine's saved receipt comes back as the list entry.
const receipt = await readLatestReceipt(async () => ({ ok: true, result: saved }))
assert.equal(receipt?.render_id, 'render_007')

// No receipt yet, no project, a refused call, a thrown call and an unreadable answer
// all mean "nothing to show" and never reject.
assert.equal(await readLatestReceipt(async () => ({ ok: false })), null)
assert.equal(await readLatestReceipt(async () => ({ ok: true, result: 'not a receipt' })), null)
assert.equal(await readLatestReceipt(async () => { throw new Error('engine unreachable') }), null)

// A receipt that is already listed is not listed twice (live event, then re-read).
const parsed = renderReceiptFrom(saved)
assert.ok(parsed)
assert.deepEqual(withReceipt([], parsed).map((r) => r.render_id), ['render_007'])
const once = withReceipt([], parsed)
assert.equal(withReceipt(once, parsed), once)

// The project switch asks for the receipts again after its reset (it used to stop at
// resetProjectScopedUi and never read them), and the reconnect path keeps doing so.
const app = readFileSync(fileURLToPath(new URL('../src/App.tsx', import.meta.url)), 'utf8')
const switched = app.slice(app.indexOf('const onProjectSwitched = useCallback'), app.indexOf('}, [asyncBoundary, layout.workspaceMode, loadFullHistory'))
assert.ok(switched.includes('resetProjectScopedUi()'), 'the switch still resets the project-scoped lists')
assert.match(switched, /resetProjectScopedUi\(\)[\s\S]*await loadFullHistory\(\)[\s\S]*await pullLatestReceipt\(/, 'the switch reads the receipts after the reset')
const resync = app.slice(app.indexOf('const resync = useCallback'), app.indexOf('const [recoveryNoticeVisible'))
assert.match(resync, /await pullLatestReceipt\(/, 'a reconnect reads the receipts too')

console.log('latest-receipt tests passed')
