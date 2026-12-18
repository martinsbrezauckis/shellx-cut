import { strict as assert } from 'node:assert'
import { readdirSync, readFileSync, statSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { activeJobLabel, activeJobProgress, jobTaskName } from '../src/lib/jobPresentation'
import type { JobRecord } from '../src/lib/client'
import { activeJobViews, retryableJobViews, type JobView } from '../src/topbar/useTopbarJobs'

const job = (overrides: Partial<JobView> = {}): JobView => ({
  job_id: 'job_001',
  kind: 'render_queue',
  state: 'running',
  progress: 0.42,
  ...overrides,
})

assert.equal(activeJobLabel('render_queue'), 'Render queue')
assert.equal(activeJobLabel('reframe-portrait'), 'Reframing video')
assert.equal(activeJobLabel('custom_analysis'), 'Custom analysis')
// Updating a recording's video has its own plain words, not the raw kind.
assert.equal(activeJobLabel('screen_record_take_refresh'), 'Updating recording video')
assert.equal(jobTaskName('screen_record_take_refresh'), 'Recording video update')
assert.equal(activeJobProgress(job({ state: 'queued', progress: 0 })), 'waiting to start')
assert.equal(
  activeJobProgress(job({ state: 'queued', progress: 0, queue: { resource: 'analysis', max_running: 2 } })),
  'waiting for analysis capacity · 2 slots',
)

assert.equal(
  activeJobProgress(job({ state: 'queued', progress: 0, queue: { resource: 'screen_record.export', max_running: 1 } })),
  'waiting for screen record export capacity · 1 slot',
)
assert.equal(activeJobProgress(job()), '42% complete')
assert.equal(activeJobProgress(job({ progress: 2, message: 'finalizing output' })), '100% · finalizing output')

const record = (job_id: string, created_ts: string, state: JobRecord['state']): JobRecord => ({
  job_id,
  kind: 'render',
  state,
  progress: state === 'running' ? 0.2 : 0,
  created_ts,
  updated_ts: created_ts,
  ...(state === 'queued' ? { queue: { resource: 'render', max_running: 1 } } : {}),
})
const retryable = record('job_050', '2026-08-09T05:00:00Z', 'failed')
retryable.kind = 'screen_record_export'
retryable.retry = { eligible: true, root_job_id: 'job_050', attempt: 1 }
const retryableVerification = record('job_049', '2026-08-09T04:30:00Z', 'failed')
retryableVerification.kind = 'verify-rerun'
retryableVerification.retry = { eligible: true, root_job_id: 'job_049', attempt: 1 }
const explicitlyIneligible = record('job_051', '2026-08-09T06:00:00Z', 'failed')
explicitlyIneligible.retry = {
  eligible: false,
  reason: 'explicit Save As destinations cannot be retried automatically',
  root_job_id: 'job_051',
  attempt: 1,
}
const unrelatedFailure = record('job_052', '2026-08-09T07:00:00Z', 'failed')
const queuedEligibleProjection = record('job_053', '2026-08-09T07:30:00Z', 'queued')
queuedEligibleProjection.retry = { eligible: true, root_job_id: 'job_053', attempt: 1 }
const cancelledEligibleProjection = record('job_054', '2026-08-09T08:00:00Z', 'failed')
cancelledEligibleProjection.outcome = 'cancelled'
cancelledEligibleProjection.outcome_reason = 'user_cancelled'
cancelledEligibleProjection.retry = { eligible: true, root_job_id: 'job_054', attempt: 1 }
assert.deepEqual(
  retryableJobViews([unrelatedFailure, explicitlyIneligible, queuedEligibleProjection, cancelledEligibleProjection, retryable, retryableVerification]).map((entry) => entry.job_id),
  ['job_049', 'job_050'],
  'only failed, engine-eligible non-cancelled jobs expose a recovery navigation control',
)
const projected = activeJobViews([
  record('job_003', '2026-08-09T03:00:00Z', 'queued'),
  record('job_001', '2026-08-09T01:00:00Z', 'running'),
  record('job_002', '2026-08-09T02:00:00Z', 'queued'),
])
assert.deepEqual(projected.map((entry) => entry.job_id), ['job_001', 'job_002', 'job_003'])
assert.equal(activeJobProgress(projected[1]), '1 of 2 waiting for render capacity · 1 slot')
assert.equal(activeJobProgress(projected[2]), '2 of 2 waiting for render capacity · 1 slot')
const [enrich] = activeJobViews([{
  ...record('job_041', '2026-08-09T04:00:00Z', 'queued'),
  kind: 'enrich', queue: undefined, waiting_on: { kind: 'proxy', job_id: 'job_040' },
}])
assert.equal(activeJobProgress(enrich), 'awaiting proxy')
assert.equal(activeJobProgress({ ...enrich, waiting_on: undefined }), 'waiting to start')
assert.equal(activeJobProgress({ ...enrich, waiting_on: { kind: 'render', job_id: 'job_040' } }), 'waiting to start')
assert.equal(activeJobProgress({ ...enrich, waiting_on: { kind: 'proxy', job_id: '' } }), 'waiting to start')
assert.equal(activeJobProgress({ ...enrich, kind: 'render_queue' }), 'waiting to start')
assert.equal(
  activeJobProgress({ ...enrich, queue: { resource: 'analysis', max_running: 2 } }),
  'waiting for analysis capacity · 2 slots',
)

const orchestrator = record('job_040', '2026-08-09T04:00:00Z', 'running')
orchestrator.kind = 'render_queue'
orchestrator.waiting_on = { job_id: 'job_042', kind: 'render' }
assert.deepEqual(activeJobViews([orchestrator])[0]?.waiting_on, orchestrator.waiting_on)
assert.equal(
  activeJobProgress(job({
    kind: 'render_queue',
    progress: 0.5,
    message: 'rendering delivery 2/4',
    waiting_on: { job_id: 'job_042', kind: 'render' },
  })),
  '50% · rendering delivery 2/4 · waiting on rendering video job_042',
)

const statusbarCss = readFileSync(new URL('../src/statusbar/statusbar.css', import.meta.url), 'utf8')
const statusbarSource = readFileSync(new URL('../src/statusbar/index.tsx', import.meta.url), 'utf8')
const retryRecoverySource = readFileSync(new URL('../src/panels/Environment/JobRetryRecovery.tsx', import.meta.url), 'utf8')
const cancelRule = statusbarCss.match(/[.]sb-job-cancel\s*\{([^}]*)\}/)?.[1] || ''
assert.match(cancelRule, /width:\s*24px/)
assert.match(cancelRule, /height:\s*24px/)
assert.match(cancelRule, /flex:\s*none/)
assert.match(statusbarSource, /data-cut-job-retry-review=/, 'retryable failed tasks expose a stable recovery-navigation selector')
assert.match(statusbarSource, /onOpenEnvironment\('health-recovery'\)/, 'status-bar recovery navigation reaches the sole retry owner')
assert.doesNotMatch(statusbarSource, /callVerb\('jobs[.]retry'/, 'status bar cannot create a competing retry request')
assert.match(retryRecoverySource, /data-cut-job-retry-action=/, 'Health & Recovery exposes the stable retry action selector')
assert.match(retryRecoverySource, /callVerb\('jobs[.]retry'/, 'Health & Recovery invokes the typed durable retry verb')
assert.match(statusbarSource, /'output check'/, 'receipt-bound verification retry has novice-facing task copy')

console.log('PASS active jobs use human labels and truthful queued/running progress')

// Every job kind the engine creates has a plain-words label and task name. A
// kind without one would show its raw id words ("Screen record take refresh").
// The kinds are read from the engine's own source: the first argument of each
// jobs.create / create_durable / create_with_retry call outside test modules.
{
  const serverRoot = resolve(import.meta.dirname, '../../app/server/src')
  const rustFiles: string[] = []
  const walk = (dir: string) => {
    for (const name of readdirSync(dir)) {
      const path = join(dir, name)
      if (statSync(path).isDirectory()) walk(path)
      else if (name.endsWith('.rs')) rustFiles.push(path)
    }
  }
  walk(serverRoot)
  const withoutTestModules = (text: string) => {
    const start = /#\[cfg\(test\)\]\s*(?:pub(?:\([a-z]+\))? )?mod \w+\s*\{/g
    let out = ''
    let last = 0
    let match: RegExpExecArray | null
    while ((match = start.exec(text))) {
      if (match.index < last) continue
      let depth = 1
      let i = match.index + match[0].length
      for (; i < text.length && depth > 0; i += 1) {
        if (text[i] === '{') depth += 1
        else if (text[i] === '}') depth -= 1
      }
      out += text.slice(last, match.index)
      last = i
      start.lastIndex = i
    }
    return out + text.slice(last)
  }
  const engineKinds = new Set<string>()
  for (const file of rustFiles) {
    if (/(^|[\\/])tests?([\\/]|\.rs$)|_tests?\.rs$/.test(file.slice(serverRoot.length))) continue
    const text = withoutTestModules(readFileSync(file, 'utf8'))
    for (const call of text.matchAll(/\.create(?:_durable|_with_retry|_with_display_name)?\(\s*(?:"([^"]+)"|([A-Z][A-Z_]*))/g)) {
      const kind = call[1] ?? text.match(new RegExp(`const ${call[2]}: &str = "([^"]+)"`))?.[1]
      assert.ok(kind, `the job kind constant ${call[2]} in ${file} resolves to a literal`)
      engineKinds.add(kind)
    }
  }
  assert.ok(engineKinds.size >= 30, `found ${engineKinds.size} engine job kinds; the scan must not pass on an empty list`)
  for (const known of ['render', 'reframe-qc', 'screen_record_take_refresh', 'portable_package', 'verify-rerun']) {
    assert.ok(engineKinds.has(known), `the scan sees the engine job kind ${known}`)
  }
  const presentation = readFileSync(resolve(import.meta.dirname, '../src/lib/jobPresentation.ts'), 'utf8')
  const tableKeys = (name: string) => {
    const body = presentation.match(new RegExp(`const ${name}: Record<string, string> = \\{([\\s\\S]*?)\\n\\}`))?.[1]
    assert.ok(body, `jobPresentation.ts has a ${name} table`)
    return new Set([...body.matchAll(/^\s*(?:'([^']+)'|([A-Za-z_]+)):/gm)].map((entry) => entry[1] ?? entry[2]))
  }
  const labels = tableKeys('LABELS')
  const taskNames = tableKeys('TASK_NAMES')
  // Reframe jobs are named by code, not by table (reframe, reframe-direct, reframe-<preset>).
  const reframeLabel = (kind: string) => kind === 'reframe' || kind.startsWith('reframe-')
  const reframeTask = (kind: string) => kind === 'reframe' || kind === 'reframe-direct'
  for (const kind of [...engineKinds].sort()) {
    assert.ok(labels.has(kind) || reframeLabel(kind), `job kind ${kind} has a label in jobPresentation.ts LABELS`)
    assert.ok(taskNames.has(kind) || reframeTask(kind), `job kind ${kind} has a name in jobPresentation.ts TASK_NAMES`)
  }
  assert.equal(activeJobLabel('screen_record_take_refresh'), 'Updating recording video')
  assert.equal(jobTaskName('screen_record_take_refresh'), 'Recording video update')
}
console.log('PASS job kinds all have plain labels')
