import { readFileSync } from 'node:fs'
import { strict as assert } from 'node:assert'
import {
  healthRecoveryRows,
  journalReplaySummary,
  mergeProjectHealthPage,
  type AggregatedProjectHealth,
} from '../src/panels/Environment/healthRecoveryModel'
import {
  editingCacheRow,
  formatCacheBytes,
  formatCacheChange,
} from '../src/panels/Environment/cacheHealthModel'
import type { CaptureRecoveryItem, ProjectHealthResult } from '../src/lib/clientResults'
import {
  loadCaptureRecovery,
  type CaptureRecoveryInventory,
} from '../src/panels/Environment/captureRecoveryModel'
import { purgeReconciliation } from '../src/panels/Environment/cacheLifecyclePresentation'

function page(overrides: Partial<ProjectHealthResult> = {}): ProjectHealthResult {
  return {
    schema: 'shellx-cut/project-health/1',
    project_revision: 'op_000001',
    journal: { status: 'verified', log_records: 1, cache: 'matched', snapshot: { status: 'not_present' }, notices: [] },
    editing_cache: {
      status: 'ready', bytes: 1536, files: 2, reclaimable_bytes: 512, reclaimable_files: 1, latest_modified_ms: 1_000,
      cleanup_preview: { status: 'ready', minimum_age_ms: 86_400_000, aged_unreferenced_bytes: 512, aged_unreferenced_files: 1, recent_unreferenced_bytes: 0, recent_unreferenced_files: 0 },
      categories: [
        { kind: 'proxies', status: 'ready', bytes: 1024, files: 1, reclaimable_bytes: 0, reclaimable_files: 0, scanned_entries: 1, skipped_entries: 0, truncated: false, entry_limit: 20_000, latest_modified_ms: 1_000 },
        { kind: 'thumbnails', status: 'ready', bytes: 512, files: 1, reclaimable_bytes: 512, reclaimable_files: 1, scanned_entries: 1, skipped_entries: 0, truncated: false, entry_limit: 20_000, latest_modified_ms: 1_000 },
      ],
    },
    media: {
      status: 'ready', asset_count: 4, checked_count: 2,
      page: {
        offline: 0, proxy_available: 2, proxy_missing: 0, proxy_not_recorded: 0, proxy_not_applicable: 0,
        filmstrip_available: 2, filmstrip_missing: 0, filmstrip_not_recorded: 0, filmstrip_not_applicable: 0,
      },
      assets: [
        { asset: 'a1', source: 'available', proxy: 'available', filmstrip: 'available' },
        { asset: 'a2', source: 'available', proxy: 'available', filmstrip: 'available' },
      ],
      limit: 2, cursor: null, next_cursor: 'a2', has_more: true,
    },
    ...overrides,
  }
}

function captureInventory(states: Array<'complete' | 'recovered' | 'quarantined' | 'interrupted' | 'owner_ambiguous' | 'torn_journal' | 'corrupt'> = []): CaptureRecoveryInventory {
  return {
    complete: true,
    captures: states.map((state, index) => ({
      capture_id: `cap-${String(index + 1).padStart(3, '0')}`,
      state,
      checkpoints: 0,
      has_open_segment: false,
      receipt: state === 'owner_ambiguous' || state === 'torn_journal' || state === 'corrupt'
        ? null
        : {
            state: state as 'complete' | 'recovered' | 'quarantined' | 'interrupted',
            recovered_segments: 0,
            lost_tail_ms: null,
            lost_tail_lower_bound_ms: 0,
            lost_tail_upper_bound_ms: null,
            audio_first_packet_offset_ms: null,
            source: null,
          },
    })),
  }
}

function rows(projectHealth: AggregatedProjectHealth | null, jobs: Parameters<typeof healthRecoveryRows>[0]['jobs'] = null) {
  return healthRecoveryRows({
    hasProject: true,
    projectHealth,
    jobs,
    captureDoctor: { ready: true, cards: [] },
    captureRecovery: captureInventory(),
    toolchain: { schema: 'doctor/1', scanned_at: '', os: '', arch: '', app_version: '', essential_ok: true, cards: [] },
  })
}

const first = mergeProjectHealthPage(null, page())
assert.equal(first.complete, false, 'partial revision-bound page stays incomplete')
assert.equal(rows(first).find((row) => row.id === 'media')?.state, 'checking', 'partial media can never be green')

const cancelledCacheReconciliation = purgeReconciliation({
  schema: 'shellx-cut/cache-purge-reconciliation/1',
  status: 'cancelled',
  reconciliation: {
    before: { files: 2, bytes: 100 },
    planned: { files: 2, bytes: 100 },
    removed: { files: 1, bytes: 40 },
    after: { files: 1, bytes: 60 },
    balanced: true,
    partial_progress: true,
    after_basis: 'exclusive_lease_delta',
    ledger_recovery_required: false,
  },
})
assert.equal(cancelledCacheReconciliation?.status, 'cancelled', 'a terminal cancelled cache job keeps its reconciliation projection')
assert.equal(cancelledCacheReconciliation?.reconciliation.after.bytes, 60, 'partial cleanup keeps its exact remaining bytes')
assert.equal(
  purgeReconciliation({ schema: 'shellx-cut/cache-purge-reconciliation/1', status: 'failed', reconciliation: {} }),
  null,
  'the UI refuses an incomplete failed-job accounting result instead of guessing',
)
assert.equal(
  purgeReconciliation({
    schema: 'shellx-cut/cache-purge-reconciliation/1',
    status: 'failed',
    reconciliation: {
      before: { files: -1, bytes: 0 }, planned: { files: 0, bytes: 0 },
      removed: { files: 0, bytes: 0 }, after: { files: 0, bytes: 0 },
      balanced: false, partial_progress: false, after_basis: 'strict_scan', ledger_recovery_required: true,
    },
  }),
  null,
  'the UI rejects an impossible terminal count instead of projecting it as cache accounting',
)

const continuation = page({
  media: {
    ...page().media,
    checked_count: 2,
    cursor: 'a2',
    has_more: false,
    page: { ...page().media.page, offline: 1, proxy_missing: 1, proxy_available: 1 },
    assets: [
      { asset: 'a3', source: 'offline', proxy: 'missing', filmstrip: 'available' },
      { asset: 'a4', source: 'available', proxy: 'available', filmstrip: 'available' },
    ],
  },
})
delete continuation.editing_cache
const final = mergeProjectHealthPage(first, continuation)
assert.equal(final.complete, true, 'final page completes the aggregate')
assert.equal(final.media.checked_count, 4, 'aggregate preserves all checked assets')
assert.equal(final.media.page.offline, 1, 'aggregate keeps page counts')
assert.deepEqual(final.editing_cache, first.editing_cache, 'first-page cache inventory survives continuation pages')
assert.equal(rows(final).find((row) => row.id === 'media')?.state, 'recoverable', 'offline source is an explicit recovery state')

assert.equal(formatCacheBytes(1536), '1.5 KB', 'cache bytes use a compact binary-unit summary')
assert.equal(formatCacheChange(1_000, 3_601_000), 'The last change was 1 hour ago.', 'cache freshness is named as a file-change fact, not last use')
const cacheRow = editingCacheRow(first.editing_cache, true, false, 3_601_000)
assert.equal(cacheRow.state, 'healthy', 'a complete bounded cache inventory is healthy')
assert.equal(cacheRow.summary, '1.5 KB of preview files (proxies and thumbnails) that Cut can make again.', 'cache summary names only the preview-file classes')
assert.match(cacheRow.detail ?? '', /2 files stored\. 512 B in 1 file is not used by any clip and can be made again\. 512 B in 1 file has not changed for at least 24 hours\. Cut checks again before it removes anything\. The last change was 1 hour ago\. Nothing is removed from this page\./, 'cache detail discloses the aged preview, freshness, and the read-only boundary')
assert.equal(editingCacheRow({ ...first.editing_cache!, status: 'partial' }, true, false, 3_601_000).state, 'attention', 'a skipped or truncated cache scan never becomes green')
assert.match(editingCacheRow({ ...first.editing_cache!, status: 'partial' }, true, false, 3_601_000).summary, /^At least /, 'a partial scan never presents its bytes as complete')
assert.match(editingCacheRow({ ...first.editing_cache!, status: 'partial', cleanup_preview: { ...first.editing_cache!.cleanup_preview, status: 'blocked' } }, true, false).detail ?? '', /Old files cannot be listed until the check can read every file/, 'a partial inventory blocks cleanup preview')
assert.equal(editingCacheRow({ ...first.editing_cache!, bytes: 0, files: 0, reclaimable_bytes: 0, reclaimable_files: 0, cleanup_preview: { ...first.editing_cache!.cleanup_preview, aged_unreferenced_bytes: 0, aged_unreferenced_files: 0 } }, true, false).summary, 'No preview files are stored.', 'an empty complete inventory stays explicit')

assert.equal(
  journalReplaySummary({
    ...final,
    journal: { ...final.journal, log_records: 120, snapshot: { status: 'verified', prefix_ops: 100 } },
  }),
  'Reopening starts from a checkpoint that covers 100 saved steps and applies the 20 newer ones.',
  'journal health explains the bounded replay tail rather than exposing only an opaque snapshot status',
)
assert.equal(
  journalReplaySummary({
    ...final,
    journal: { ...final.journal, cache: 'rebuilt', log_records: 3, snapshot: { status: 'rejected' } },
  }),
  'Cut rebuilt its quick-open copy from your saved steps. The last checkpoint could not be used, so reopening applies all 3 saved steps.',
  'rejected snapshots and cache rebuilds remain explicit without claiming data loss',
)
assert.match(
  rows(final).find((row) => row.id === 'journal')?.detail ?? '',
  /Reopening applies all 1 saved step\./,
  'Health and Recovery surfaces replay cost in the existing journal row',
)

assert.throws(
  () => mergeProjectHealthPage(first, page({ project_revision: 'op_000002' })),
  /changed revision/,
  'mixed revisions fail closed',
)

assert.equal(
  rows(final, { jobs: [], persistence_notices: [{ code: 'job_record_quarantined', record: 'job_2.json', message: 'corrupt record quarantined' }] })
    .find((row) => row.id === 'jobs')?.state,
  'recoverable',
  'quarantined job persistence notice is visible',
)
assert.equal(
  rows(final, { jobs: [{ job_id: 'job_1', kind: 'proxy', state: 'failed', progress: 1, created_ts: '', updated_ts: '', outcome: 'failed', outcome_reason: 'true_failure' }] })
    .find((row) => row.id === 'jobs')?.state,
  'unrecoverable',
  'true failure remains distinct from cancellation',
)
assert.equal(
  rows(final, { jobs: [{ job_id: 'job_2', kind: 'proxy', state: 'failed', progress: 1, created_ts: '', updated_ts: '', outcome: 'cancelled', outcome_reason: 'project_switch_cancelled' }] })
    .find((row) => row.id === 'jobs')?.state,
  'attention',
  'project-switch cancellation is never called a true failure',
)
{
  // An export written but not passing its checks is listed, with the reason.
  const problemJob = { job_id: 'job_3', kind: 'render', state: 'done' as const, completion: 'done_with_warnings' as const, progress: 1, created_ts: '', updated_ts: '', outcome: 'partial' as const, outcome_reason: 'checks_failed' as const,
    result: { checks: { verdict: 'problems', summary: 'The export was written but did not pass its checks (duration_matches_edl).', action: 'Import a complete copy of the cut-off source.' } } }
  const row = rows(final, { jobs: [problemJob] }).find((r) => r.id === 'jobs')
  assert.equal(row?.state, 'attention', 'a written-but-failing export is not called healthy')
  assert.match(row?.summary ?? '', /1 export finished with problems: written, but not passing its checks/)
  assert.match(row?.engineText ?? '', /duration_matches_edl.*Import a complete copy/, 'the engine words are kept under Details')
  const plain = rows(final, { jobs: [{ ...problemJob, completion: 'success' as const, outcome: 'succeeded' as const, outcome_reason: 'completed' as const }] }).find((r) => r.id === 'jobs')
  assert.equal(plain?.state, 'healthy', 'a plain completed render is not listed')
  const queue = { ...problemJob, job_id: 'job_4', kind: 'render_queue', outcome_reason: 'items_failed' as const,
    result: { summary_line: 'render queue: 2/3 delivered, 1 failed', failures: ['delivery 3: folder gone'] } }
  const queueRow = rows(final, { jobs: [queue] }).find((r) => r.id === 'jobs')
  assert.equal(queueRow?.state, 'attention', 'a queue with failed deliveries is not healthy')
  assert.match(queueRow?.summary ?? '', /1 batch export finished with failed items\./)
  assert.match(queueRow?.engineText ?? '', /2\/3 delivered, 1 failed\. delivery 3: folder gone\./)
}
assert.equal(rows(final).find((row) => row.id === 'capture')?.state, 'healthy', 'an empty completed capture inventory is healthy only after a successful read')
assert.equal(rows(final).find((row) => row.id === 'capture')?.detail, undefined, 'absence of an audio receipt never becomes a system-audio claim')

const audioEvidence = captureInventory(['complete'])
audioEvidence.captures[0]!.receipt!.audio_first_packet_offset_ms = 209
const audioEvidenceRow = healthRecoveryRows({
  hasProject: true,
  projectHealth: final,
  jobs: null,
  captureDoctor: {
    ready: true,
    cards: [{ name: 'system_audio', status: 'unknown', detail: 'Doctor did not open a live stream.' }],
  },
  captureRecovery: audioEvidence,
  toolchain: null,
}).find((row) => row.id === 'capture')
assert.equal(audioEvidenceRow?.state, 'healthy', 'durable audio packet evidence does not change capture recovery health')
assert.match(audioEvidenceRow?.detail ?? '', /System audio timing was saved for 1 recording/, 'Health reports sealed packet-timing evidence without changing passive Doctor readiness')

function capture(capture_id: string, state: 'complete' | 'recovered' | 'quarantined' | 'interrupted' | 'owner_ambiguous' | 'torn_journal' | 'corrupt' = 'complete', source?: string | null): CaptureRecoveryItem {
  const receipt = state === 'owner_ambiguous' || state === 'torn_journal' || state === 'corrupt'
    ? null
    : state === 'complete'
      ? { state, recovered_segments: 1, lost_tail_ms: 0, lost_tail_lower_bound_ms: 0, lost_tail_upper_bound_ms: 0, audio_first_packet_offset_ms: null, source: source ?? 'source.mp4' }
      : state === 'recovered'
        ? { state, recovered_segments: 1, lost_tail_ms: null, lost_tail_lower_bound_ms: 0, lost_tail_upper_bound_ms: null, audio_first_packet_offset_ms: null, source: source ?? 'recovered.mp4' }
        : state === 'quarantined'
          ? { state, recovered_segments: 0, lost_tail_ms: null, lost_tail_lower_bound_ms: 0, lost_tail_upper_bound_ms: null, audio_first_packet_offset_ms: null, source: source ?? null }
          : { state, recovered_segments: 0, lost_tail_ms: null, lost_tail_lower_bound_ms: 0, lost_tail_upper_bound_ms: null, audio_first_packet_offset_ms: null, source: source ?? null }
  return {
    capture_id,
    state,
    checkpoints: 1,
    has_open_segment: false,
    receipt,
  }
}

function recoveryPage(captures: ReturnType<typeof capture>[], next_cursor: string | null) {
  return { captures, next_cursor }
}

const recoveryRequests: Array<{ after?: string; limit?: number }> = []
const recoveryPages = [
  recoveryPage([capture('cap-001'), capture('cap-002')], 'cap-002'),
  recoveryPage([capture('cap-003')], null),
]
const recovery = await loadCaptureRecovery(async (args) => {
  recoveryRequests.push(args)
  return { ok: true, result: recoveryPages[recoveryRequests.length - 1] }
})
assert.deepEqual(recoveryRequests, [{ limit: 100 }, { after: 'cap-002', limit: 100 }], 'capture recovery uses sequential 100-row lexical pages')
assert.equal(recovery.captures.length, 3, 'only a completed capture traversal reaches the model')

await assert.rejects(
  () => loadCaptureRecovery(async () => ({
    ok: true,
    result: recoveryPage(
      Array.from({ length: 101 }, (_, index) => capture(`cap-${String(index + 1).padStart(3, '0')}`)),
      null,
    ),
  })),
  /more than the 100-row page limit/,
  'a recorder page cannot exceed the requested 100-row bound',
)
await assert.rejects(
  () => loadCaptureRecovery(async () => ({ ok: true, result: recoveryPage([capture('../escape')], null) })),
  /malformed capture id/,
  'malformed capture ids fail closed',
)
await assert.rejects(
  () => loadCaptureRecovery(async () => ({ ok: true, result: { captures: [] } as never })),
  /missing next_cursor/,
  'a malformed page is never treated as an empty inventory',
)
await assert.rejects(
  () => loadCaptureRecovery(async () => ({ ok: true, result: recoveryPage([capture('cap-001', 'complete', '../source.mp4')], null) })),
  /unsafe source basename/,
  'receipt paths never reach the capture model',
)
await assert.rejects(
  () => loadCaptureRecovery(async () => ({ ok: true, result: recoveryPage([capture('cap-001', 'complete', 'C:source.mp4')], null) })),
  /unsafe source basename/,
  'Windows-style drive prefixes are not display-safe basenames',
)
await assert.rejects(
  () => loadCaptureRecovery(async () => ({ ok: true, result: recoveryPage([capture('cap-001', 'complete', 'C:\\source.mp4')], null) })),
  /unsafe source basename/,
  'Windows-style path separators are not display-safe basenames',
)
const missingTerminalReceipt = { ...capture('cap-001'), receipt: null }
await assert.rejects(
  () => loadCaptureRecovery(async () => ({ ok: true, result: recoveryPage([missingTerminalReceipt], null) })),
  /matching sealed receipt/,
  'a terminal capture row cannot become healthy without a durable receipt',
)
const mismatchedTerminalReceipt = capture('cap-001', 'recovered')
if (!mismatchedTerminalReceipt.receipt) throw new Error('fixture receipt missing')
mismatchedTerminalReceipt.receipt.state = 'complete'
await assert.rejects(
  () => loadCaptureRecovery(async () => ({ ok: true, result: recoveryPage([mismatchedTerminalReceipt], null) })),
  /matching sealed receipt/,
  'terminal capture and receipt states must agree',
)
const malformedCompleteSource = capture('cap-001')
if (!malformedCompleteSource.receipt) throw new Error('fixture receipt missing')
malformedCompleteSource.receipt.source = 'other.mp4'
await assert.rejects(
  () => loadCaptureRecovery(async () => ({ ok: true, result: recoveryPage([malformedCompleteSource], null) })),
  /inconsistent complete receipt/,
  'a complete receipt can only name source.mp4',
)
const malformedCompleteCount = capture('cap-001')
if (!malformedCompleteCount.receipt) throw new Error('fixture receipt missing')
malformedCompleteCount.receipt.recovered_segments = 0
await assert.rejects(
  () => loadCaptureRecovery(async () => ({ ok: true, result: recoveryPage([malformedCompleteCount], null) })),
  /inconsistent complete receipt/,
  'a complete receipt must cover every checkpoint',
)
const malformedQuarantine = capture('cap-001', 'quarantined')
if (!malformedQuarantine.receipt) throw new Error('fixture receipt missing')
malformedQuarantine.receipt.recovered_segments = 1
malformedQuarantine.receipt.source = 'recovered.mp4'
await assert.rejects(
  () => loadCaptureRecovery(async () => ({ ok: true, result: recoveryPage([malformedQuarantine], null) })),
  /inconsistent quarantined receipt/,
  'a quarantined receipt must recover fewer than all checkpoints',
)
for (const state of ['owner_ambiguous', 'corrupt'] as const) {
  const malformedNonterminal = { ...capture('cap-001'), state }
  await assert.rejects(
    () => loadCaptureRecovery(async () => ({ ok: true, result: recoveryPage([malformedNonterminal], null) })),
    /owner-ambiguous or corrupt capture with a terminal receipt/,
    `${state} cannot carry a terminal receipt`,
  )
}
const tornWithPriorReceipt = { ...capture('cap-001'), state: 'torn_journal' as const }
assert.equal(
  (await loadCaptureRecovery(async () => ({ ok: true, result: recoveryPage([tornWithPriorReceipt], null) }))).captures[0]?.state,
  'torn_journal',
  'a torn journal can retain prior terminal receipt evidence',
)
await assert.rejects(
  () => loadCaptureRecovery(async () => ({ ok: true, result: recoveryPage([capture('cap-002'), capture('cap-001')], null) })),
  /non-increasing capture ids/,
  'a page must stay lexical',
)
let duplicatePage = 0
await assert.rejects(
  () => loadCaptureRecovery(async () => ({ ok: true, result: [
    recoveryPage([capture('cap-001')], 'cap-001'),
    recoveryPage([capture('cap-001')], null),
  ][duplicatePage++] })),
  /duplicate capture id/,
  'duplicate ids discard the partial inventory',
)
let repeatedCursorPage = 0
await assert.rejects(
  () => loadCaptureRecovery(async () => ({ ok: true, result: [
    recoveryPage([capture('cap-001')], 'cap-001'),
    recoveryPage([capture('cap-002')], 'cap-001'),
  ][repeatedCursorPage++] })),
  /repeated or nonprogress cursor/,
  'repeated cursors discard the partial inventory',
)
await assert.rejects(
  () => loadCaptureRecovery(async () => ({ ok: true, result: recoveryPage([capture('cap-001')], 'cap-002') })),
  /does not match the final capture id/,
  'a next cursor must be the final reported capture id',
)
const inconsistentLoss = capture('cap-001')
if (!inconsistentLoss.receipt) throw new Error('fixture receipt missing')
inconsistentLoss.receipt.lost_tail_ms = 8
inconsistentLoss.receipt.lost_tail_lower_bound_ms = 9
inconsistentLoss.receipt.lost_tail_upper_bound_ms = 10
await assert.rejects(
  () => loadCaptureRecovery(async () => ({ ok: true, result: recoveryPage([inconsistentLoss], null) })),
  /outside its declared bounds/,
  'receipt loss values must stay inside their reported bounds',
)
const tooManyCapturePages = Array.from({ length: 41 }, (_, pageIndex) => {
  const count = pageIndex === 40 ? 97 : 100
  const first = pageIndex * 100 + 1
  const captures = Array.from({ length: count }, (_, index) => capture(`cap-${String(first + index).padStart(4, '0')}`))
  return recoveryPage(captures, pageIndex === 40 ? null : captures[captures.length - 1].capture_id)
})
let tooManyCapturePage = 0
await assert.rejects(
  () => loadCaptureRecovery(async () => ({ ok: true, result: tooManyCapturePages[tooManyCapturePage++] })),
  /exceeded the 4096-capture traversal limit/,
  'the capture traversal rejects row 4097 before returning an inventory',
)

const failedScanRows = healthRecoveryRows({
  hasProject: true,
  projectHealth: first,
  projectHealthScanFailed: true,
  jobs: null,
  captureDoctor: null,
  captureRecovery: null,
  toolchain: null,
})
assert.equal(failedScanRows.find((row) => row.id === 'journal')?.state, 'attention', 'a failed later page invalidates an earlier journal green')
assert.equal(failedScanRows.find((row) => row.id === 'media')?.state, 'attention', 'a failed later page invalidates the partial media aggregate')

const captureReadinessFailure = healthRecoveryRows({
  hasProject: true,
  projectHealth: final,
  jobs: null,
  captureDoctor: { ready: false, cards: [{ name: 'screen_capture', status: 'unknown', detail: 'Screen capture readiness was not verified.' }] },
  captureRecovery: captureInventory(['recovered']),
  toolchain: null,
}).find((row) => row.id === 'capture')
assert.equal(captureReadinessFailure?.state, 'attention', 'unverified readiness outranks a recoverable receipt')
assert.match(captureReadinessFailure?.engineText ?? '', /Screen capture readiness was not verified/, 'the engine words move under Details')
assert.doesNotMatch(captureReadinessFailure?.detail ?? '', /Screen capture readiness was not verified/, 'the page shows its own sentence')
assert.doesNotMatch(captureReadinessFailure?.detail ?? '', /camera capture is not available in this release/i)
assert.equal(
  healthRecoveryRows({
    hasProject: true,
    projectHealth: final,
    jobs: null,
    captureDoctor: { ready: true, cards: [] },
    captureRecovery: captureInventory(['recovered', 'quarantined']),
    toolchain: null,
  }).find((row) => row.id === 'capture')?.state,
  'attention',
  'failed-closed capture states outrank recovered rows',
)
assert.equal(
  healthRecoveryRows({
    hasProject: true,
    projectHealth: final,
    jobs: null,
    captureDoctor: { ready: true, cards: [] },
    captureRecovery: captureInventory(['interrupted', 'recovered']),
    toolchain: null,
  }).find((row) => row.id === 'capture')?.state,
  'recoverable',
  'interrupted and recovered captures remain recoverable',
)
assert.equal(
  healthRecoveryRows({
    hasProject: true,
    projectHealth: final,
    jobs: null,
    captureDoctor: {
      ready: true,
      cards: [{ name: 'system_audio', status: 'unknown', detail: 'A recording has not proved audio delivery yet.' }],
    },
    captureRecovery: captureInventory(),
    toolchain: null,
  }).find((row) => row.id === 'capture')?.state,
  'healthy',
  'the optional passive system-audio card does not override verified screen readiness',
)
assert.equal(
  healthRecoveryRows({
    hasProject: false,
    projectHealth: null,
    jobs: null,
    captureDoctor: null,
    captureRecovery: null,
    toolchain: null,
  }).find((row) => row.id === 'capture')?.state,
  'unsupported',
  'unsupported is reserved for no project',
)
assert.equal(
  healthRecoveryRows({
    hasProject: true,
    projectHealth: final,
    jobs: null,
    captureDoctor: { ready: true, cards: [] },
    captureRecovery: captureInventory(),
    toolchain: null,
    toolchainScanFailed: true,
  }).find((row) => row.id === 'toolchain')?.state,
  'attention',
  'a failed generation-bound system Doctor read cannot inherit a stale toolchain pass',
)

const surface = readFileSync(new URL('../src/panels/Environment/HealthRecovery.tsx', import.meta.url), 'utf8')
const cacheSurface = readFileSync(new URL('../src/panels/Environment/CacheLifecycle.tsx', import.meta.url), 'utf8')
const cacheRebuildSurface = readFileSync(new URL('../src/panels/Environment/CacheRebuildLifecycle.tsx', import.meta.url), 'utf8')
const cacheContractSurface = `${cacheSurface}\n${cacheRebuildSurface}`
const cachePresentation = readFileSync(new URL('../src/panels/Environment/cacheLifecyclePresentation.ts', import.meta.url), 'utf8')
for (const selector of ['data-cut-health-refresh', 'data-cut-health-row', 'data-cut-health-capture', 'data-cut-health-open-assets', 'data-cut-health-open-recording', 'data-cut-health-open-toolchain']) {
  assert.ok(surface.includes(selector), `Health & Recovery has stable ${selector}`)
}
for (const evidence of ['data-cut-health-refresh-id', 'data-cut-health-settled', 'data-cut-health-capture-complete', 'data-cut-health-capture-count']) {
  assert.ok(surface.includes(evidence), `Health & Recovery exposes settled model evidence through ${evidence}`)
}
for (const selector of ['data-cut-cache-lifecycle', 'data-cut-cache-rebuild-section', 'data-cut-cache-rebuild', 'data-cut-cache-rebuild-estimate', 'data-cut-cache-rebuild-status', 'data-cut-cache-rebuild-cost', 'data-cut-cache-rebuild-attention', 'data-cut-cache-rebuild-attention-toggle', 'data-cut-cache-rebuild-disabled', 'data-cut-cache-rebuild-success', 'data-cut-cache-rebuild-error', 'data-cut-cache-cleanup', 'data-cut-cache-preview', 'data-cut-cache-preview-status', 'data-cut-cache-purge', 'data-cut-cache-confirm', 'data-cut-cache-confirm-cancel', 'data-cut-cache-confirm-purge', 'data-cut-cache-job', 'data-cut-cache-cancel', 'data-cut-cache-reconciliation', 'data-cut-cache-remeasure']) {
  assert.ok(cacheContractSurface.includes(selector), `Cache lifecycle has stable ${selector}`)
}
for (const verb of ["project.cache_preview", "project.cache_rebuild", "project.cache_purge", "jobs.status", "jobs.cancel"]) {
  assert.ok(cacheContractSurface.includes(verb), `Cache lifecycle uses ${verb} through the typed verb client`)
}
assert.ok(cacheSurface.includes('void onComplete()'), 'a terminal cache job remeasures the Health surface')
assert.ok(!cacheContractSurface.includes('window.confirm'), 'cache deletion uses a visible in-panel confirmation step')
assert.ok(cacheContractSurface.includes('Rebuild missing files'), 'the existing editing-cache surface offers one non-destructive rebuild action')
assert.ok(cacheContractSurface.includes('Your original media is never changed.'), 'cache rebuild explicitly preserves source media')
assert.ok(
  cacheContractSurface.includes('scheduled_assets')
    && cacheContractSurface.includes('fresh_assets')
    && cachePresentation.includes('skipped_assets')
    && cacheRebuildSurface.includes('rebuildSkips(result)')
    && cacheContractSurface.includes('data-cut-cache-rebuild-skipped-asset')
    && cacheRebuildSurface.includes('skipReason(item)')
    && cacheRebuildSurface.includes('{item.action}'),
  'cache rebuild reports queued/up-to-date state and names each skipped asset with its human reason and next action, without a filesystem inventory',
)
assert.ok(cacheRebuildSurface.includes('availability={rebuildAnswer}') && cacheRebuildSurface.includes('busy={loading}'), 'the rebuild action greys with a sentence while another cache task runs and shows its own scheduling as busy')
assert.ok(cacheSurface.includes('data-cut-cache-job-kind') && cacheSurface.includes("kind: 'rebuild'"), 'rebuild work uses the existing cancellable jobs status path')
assert.match(cachePresentation, /result\.status === 'already_queued'[\s\S]*already queued/, 'an already-queued rebuild has a distinct, count-bearing UI summary')
assert.match(cachePresentation, /item\$\{attentionCount === 1 \? ' needs' : 's need'\} attention/, 'novice-facing attention copy keeps singular and plural grammar correct')
assert.match(cacheRebuildSurface, /skipped item\${attentionCount === 1 \? '' : 's'\}/, 'the skipped-items disclosure keeps singular and plural grammar correct')
assert.ok(!cacheSurface.includes('Editing cache is already up to date.') && /response\.result\.status === 'not_needed'\) return/.test(cacheSurface), 'a rebuild that schedules nothing shows its status summary and never the success banner')
assert.ok(!cacheContractSurface.includes('refused.'), 'novice-facing rebuild copy never exposes the internal refusal term')
assert.ok(surface.includes('projectHealth?.complete') && surface.includes("asset.proxy === 'missing'") && surface.includes("asset.filmstrip === 'not_recorded'"), 'the complete revision-bound Health aggregate selects only missing or unrecorded cache assets')
assert.ok(cacheSurface.includes('rebuildAssetIds?.slice(0, 64)') && cacheSurface.includes("{ asset_ids: rebuildBatch }"), 'the one-click rebuild submits a deterministic bounded batch rather than an unbounded project request')
assert.ok(cacheSurface.includes('rebuildAssetIds !== null') && cacheRebuildSurface.includes('cacheRebuildConditions') && cacheRebuildSurface.includes('health,'), 'rebuild stays greyed (with its sentence) until the health check has found the media inventory')
assert.ok(cachePresentation.includes('more item') && cachePresentation.includes('after this batch completes'), 'a project with more than one bounded batch is told how to continue without exposing ids')
assert.ok(cacheSurface.includes("record.outcome === 'cancelled'"), 'a cancellation outcome is terminal even when the durable job state remains failed')
assert.ok(
  cacheSurface.includes('stateSession === projectSession')
    && cacheSurface.includes('previewForSession')
    && cacheSurface.includes('rebuildResultForSession')
    && cacheSurface.includes('cleanupErrorForSession')
    && cacheSurface.includes('confirmationOpenForSession')
    && cacheSurface.includes('activeJob?.session === projectSession')
    && cacheSurface.includes('jobSession === projectSession'),
  'a project switch session-binds every cached preview, result, message, confirmation, and job before effects reset local state',
)
assert.ok(!/\bpath\b/i.test(cacheContractSurface.replace(/cache-lifecycle|CacheLifecycle|project\.cache_/g, '')), 'cache rebuild UI never displays filesystem paths')

const clientSurface = readFileSync(new URL('../src/lib/client.ts', import.meta.url), 'utf8')
const clientResultsSurface = readFileSync(new URL('../src/lib/clientResults.ts', import.meta.url), 'utf8')
assert.ok(clientSurface.includes("'project.cache_rebuild': { asset_ids?: string[]; estimate_only?: boolean }"), 'typed client accepts bounded rebuild scheduling or a read-only work estimate')
assert.match(clientResultsSurface, /interface ProjectCacheRebuildResult[\s\S]*status: 'estimated' \| 'queued' \| 'already_queued' \| 'not_needed'[\s\S]*scheduled_assets: number[\s\S]*scheduled_outputs: number[\s\S]*counts: ProjectCacheRebuildCounts[\s\S]*estimate: ProjectCacheRebuildEstimate/, 'all cache rebuild statuses carry uniform counts and a verified-work estimate')
const skipInterface = clientResultsSurface.match(/interface ProjectCacheRebuildSkip \{([^}]*)\}/)?.[1] ?? ''
assert.ok(/asset_id: string/.test(skipInterface) && /reason:/.test(skipInterface) && /action: string/.test(skipInterface) && !/path/i.test(skipInterface), 'a skipped rebuild item carries only asset id, optional kind, reason, and next action, never a filesystem path')
assert.ok(cacheContractSurface.includes('estimate_only: true') && cacheContractSurface.includes('Check rebuild size') && cacheContractSurface.includes('data-cut-cache-rebuild-cost'), 'the editor obtains and labels a source-verified work-unit estimate before scheduling')
assert.ok(cacheSurface.includes('purgeReconciliation') && cacheSurface.includes('data-cut-cache-reconciliation') && cacheSurface.includes('Checked by looking at the files on disk.'), 'terminal cleanup projects exact before/removed/after accounting instead of only asking the user to infer it from a new preview')
assert.ok(!surface.includes('media.relink'), 'Health & Recovery cannot relink media without an owning confirmed workflow')
assert.ok(surface.includes('const doctorRefresh = useRef(onRefreshDoctor)'), 'ordinary App refresh callbacks are held in a ref')
assert.ok(surface.includes('}, [projectSession, refresh])'), 'health loading does not rerun for ordinary project object updates')
assert.ok(surface.includes('setProjectHealthScanFailed(true)'), 'failed or revision-conflicted health scans stay explicit')
assert.ok(surface.includes("loadCaptureRecovery((args) => callVerb('screen_record.recovery_status', args))"), 'capture recovery reads the recorder inventory rather than Doctor recovery fields')
assert.ok(surface.includes('attempt(doctorRefresh.current())'), 'the system Doctor result is awaited inside the same request generation')
assert.ok(surface.includes('setToolchainScanFailed(true)'), 'a failed system Doctor request cannot render the shared stale report as healthy')

const recordSurface = readFileSync(new URL('../src/panels/Record/index.tsx', import.meta.url), 'utf8')
const readinessSurface = readFileSync(new URL('../src/panels/Record/RecordingReadinessSummary.tsx', import.meta.url), 'utf8')
const recordUiModel = readFileSync(new URL('../src/panels/Record/recordingUiModel.ts', import.meta.url), 'utf8')
assert.ok(recordSurface.includes('RecordingReadinessSummary') && readinessSurface.includes('recordCardLabel(card.name)') && recordUiModel.includes("system_audio: 'System audio'"), 'Record gives the passive system-audio card a human label through its compact shared readiness summary')

// Opening Health & Recovery only shows readiness: it must use the status read
// (no capture, no system prompt) and offer the full check as its own button.
assert.ok(surface.includes("callVerb('screen_record.doctor', { mode: 'status' })"), 'opening the health page uses the non-capturing status read')
assert.equal(surface.split("callVerb('screen_record.doctor'").length - 1, 1, 'the page itself makes only the status read')
assert.equal(surface.split("call('screen_record.doctor', { mode: 'check' })").length - 1, 1, 'the explicit check is one request, made by readCaptureCheck')
assert.ok(/const checkCapture = useCallback[\s\S]{0,400}readCaptureCheck\(callVerb\)/.test(surface), 'the full check runs only from the Check screen capture action')
for (const [screenCheck, state, words] of [
  ['not_checked', 'not-checked', 'not checked yet'],
  ['permission_needed', 'attention', 'Privacy & Security > Screen & System Audio Recording'],
] as const) {
  const row = healthRecoveryRows({
    hasProject: true, projectHealth: null, jobs: null, toolchain: null,
    captureDoctor: { ready: false, screen_check: screenCheck, cards: [{ name: 'screen_capture', status: 'unknown', detail: 'status read' }] },
    captureRecovery: captureInventory([]),
  }).find((candidate) => candidate.id === 'capture')
  assert.equal(row?.state, state, `capture row for ${screenCheck}`)
  assert.equal(row?.action, 'check-capture', `capture row for ${screenCheck} offers the explicit check`)
  assert.ok(row?.summary.includes(words), `capture row for ${screenCheck} says what is missing`)
}

console.log('health-recovery.test.ts passed')
const busyJobRow = rows(final, { jobs: [], persistence_notices: [{ code: 'job_record_busy', record: 'job_2.json', message: 'job_2.json is in use by another program and was left in place. Reopen the project to load it.' }] }).find((row) => row.id === 'jobs')
assert.equal(busyJobRow?.state, 'recoverable'); assert.doesNotMatch(JSON.stringify(busyJobRow), /set aside|corrupt/i)
assert.match(JSON.stringify(busyJobRow), /in use by another program.*Reopen the project/)
