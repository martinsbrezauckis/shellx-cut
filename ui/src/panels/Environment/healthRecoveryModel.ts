// Health & Recovery data and presentation model.
//
// This model keeps page aggregation separate from Settings rendering: project
// health is filesystem-backed and revision-bound, while the UI must never call
// a partial page a whole-project green result.

import { finishedWithProblems, problemsText } from '../../lib/failedJobNotices'
import type { VerbArgs, VerbResult } from '../../lib/client'
import type { JobRecord } from '../../lib/clientModel'
import type { DoctorReport } from '../../lib/doctor'
import { toolchainCardHint } from './settingsModel'
import type {
  JobsListResult,
  ProjectHealthAsset,
  ProjectHealthPageCounts,
  ProjectHealthResult,
} from '../../lib/clientResults'
import type { CaptureRecoveryInventory } from './captureRecoveryModel'
import { editingCacheRow } from './cacheHealthModel'

export type HealthState = 'healthy' | 'attention' | 'recoverable' | 'active-recovery' | 'unrecoverable' | 'unsupported' | 'checking' | 'not-checked'
export type HealthAction = 'assets' | 'recording' | 'toolchain' | 'check-capture' | 'recover-recordings' | null

export interface RecorderDoctor {
  cards: Array<{ name: string; status: 'ok' | 'missing' | 'degraded' | 'unknown' | string; detail: string }>
  ready: boolean
  /** Status reads never capture; this says what they know about screen capture. */
  screen_check?: 'checked' | 'not_checked' | 'permission_needed' | 'not_applicable'
}

export interface HealthRow {
  id: 'journal' | 'media' | 'cache' | 'jobs' | 'capture' | 'toolchain'
  label: string
  state: HealthState
  /** One plain sentence a first-time user understands, with the number kept. Always made by the page. */
  summary: string
  /** A second plain sentence made by the page (what happens next, what it means). */
  detail?: string
  /** The engine's own words for this row, when it sent any: shown only under the row's "Details". */
  engineText?: string
  action: HealthAction
}

export interface AggregatedProjectHealth extends ProjectHealthResult {
  complete: boolean
  media: ProjectHealthResult['media'] & { assets: ProjectHealthAsset[]; page: ProjectHealthPageCounts }
}

export type ProjectHealthCall = (
  args: VerbArgs['project.health'],
) => Promise<VerbResult<ProjectHealthResult>>

function addCounts(left: ProjectHealthPageCounts, right: ProjectHealthPageCounts): ProjectHealthPageCounts {
  return {
    offline: left.offline + right.offline,
    changed_count: (left.changed_count ?? 0) + (right.changed_count ?? 0),
    proxy_available: left.proxy_available + right.proxy_available,
    proxy_missing: left.proxy_missing + right.proxy_missing,
    proxy_not_recorded: left.proxy_not_recorded + right.proxy_not_recorded,
    proxy_not_applicable: left.proxy_not_applicable + right.proxy_not_applicable,
    filmstrip_available: left.filmstrip_available + right.filmstrip_available,
    filmstrip_missing: left.filmstrip_missing + right.filmstrip_missing,
    filmstrip_not_recorded: left.filmstrip_not_recorded + right.filmstrip_not_recorded,
    filmstrip_not_applicable: left.filmstrip_not_applicable + right.filmstrip_not_applicable,
  }
}

/** Merge only contiguous pages from one durable revision. Any mismatch fails
 * closed so a fast project mutation cannot yield a mixed green media row. */
export function mergeProjectHealthPage(
  previous: AggregatedProjectHealth | null,
  next: ProjectHealthResult,
): AggregatedProjectHealth {
  if (!previous) {
    return {
      ...next,
      complete: next.media.status === 'ready' && !next.media.has_more,
      media: { ...next.media, assets: [...next.media.assets], page: { ...next.media.page } },
    }
  }
  if ((previous.project_revision ?? null) !== (next.project_revision ?? null)) {
    throw new Error('project.health pages changed revision; restart from the first page')
  }
  if ((previous.media.next_cursor ?? null) !== (next.media.cursor ?? null)) {
    throw new Error('project.health page cursor is not contiguous; restart from the first page')
  }
  if (previous.media.status !== 'ready' || next.media.status !== 'ready') {
    throw new Error('project.health unavailable pages cannot be merged')
  }
  const assets = new Map(previous.media.assets.map((asset) => [asset.asset, asset]))
  for (const asset of next.media.assets) assets.set(asset.asset, asset)
  return {
    ...next,
    editing_cache: next.editing_cache ?? previous.editing_cache,
    complete: !next.media.has_more,
    media: {
      ...next.media,
      checked_count: previous.media.checked_count + next.media.checked_count,
      assets: [...assets.values()],
      page: addCounts(previous.media.page, next.media.page),
    },
  }
}

/** Page through one open project. The callback receives the partial aggregate,
 * so Settings can say “checking N of total” instead of showing a partial pass. */
export async function loadProjectHealth(
  call: ProjectHealthCall,
  onPage?: (health: AggregatedProjectHealth) => void,
): Promise<AggregatedProjectHealth | null> {
  let cursor: string | undefined
  let revision: string | undefined
  let aggregate: AggregatedProjectHealth | null = null
  const seenCursors = new Set<string>()
  for (let pages = 0; pages < 4_096; pages += 1) {
    const response = await call(cursor ? { cursor, revision, limit: 128 } : { limit: 128 })
    if (!response.ok || !response.result) return null
    aggregate = mergeProjectHealthPage(aggregate, response.result)
    onPage?.(aggregate)
    if (!aggregate.media.has_more) return aggregate
    revision = aggregate.project_revision
    cursor = aggregate.media.next_cursor ?? undefined
    if (!revision || !cursor || seenCursors.has(cursor)) {
      throw new Error('project.health returned an invalid continuation cursor')
    }
    seenCursors.add(cursor)
  }
  throw new Error('project.health exceeded the bounded page traversal limit')
}

function countJobs(jobs: JobRecord[], state: JobRecord['state']): number {
  return jobs.filter((job) => job.state === state).length
}

function labelledReasons(jobs: JobRecord[]): string {
  const reasons = new Set(jobs.map((job) => job.outcome_reason).filter(Boolean))
  return [...reasons].map((reason) => reason!.replaceAll('_', ' ')).join(', ')
}

/** What reopening costs, in plain words (the saved steps are the journal's durable records). */
export function journalReplaySummary(health: AggregatedProjectHealth): string {
  const records = health.journal.log_records ?? 0
  const rebuilt = health.journal.cache === 'rebuilt' ? 'Cut rebuilt its quick-open copy from your saved steps. ' : ''
  const snapshot = health.journal.snapshot
  if (snapshot.status === 'verified') {
    const covered = Math.min(records, Math.max(0, snapshot.prefix_ops ?? 0))
    const replay = Math.max(0, records - covered)
    return `${rebuilt}Reopening starts from a checkpoint that covers ${covered} saved step${plural(covered)} and applies the ${replay} newer one${plural(replay)}.`
  }
  if (snapshot.status === 'rejected') {
    return `${rebuilt}The last checkpoint could not be used, so reopening applies all ${records} saved step${plural(records)}.`
  }
  return `${rebuilt}Reopening applies all ${records} saved step${plural(records)}.`
}

function journalRow(projectHealth: AggregatedProjectHealth | null, hasProject: boolean, scanFailed: boolean): HealthRow {
  if (!hasProject) return unsupported('journal', 'Edit history', 'Open a project to check its edit history.')
  if (scanFailed) return attention('journal', 'Edit history', 'The check did not finish. Check again; if it keeps failing, close and reopen the project.')
  if (!projectHealth) return checking('journal', 'Edit history', 'Checking your edit history…')
  const { journal } = projectHealth
  const replay = journalReplaySummary(projectHealth)
  const engine = journal.notices.map((notice) => notice.message).join(' ') || undefined
  const steps = journal.log_records ?? 0
  if (journal.status === 'verified') {
    return {
      id: 'journal',
      label: 'Edit history',
      state: 'healthy',
      summary: `Your edit history is safe: ${steps} saved step${plural(steps)} checked.`,
      detail: replay,
      action: null,
    }
  }
  if (journal.status === 'recovered') return recoverable('journal', 'Edit history', 'This project was repaired after an interruption. Your saved steps are intact.', replay, null, engine)
  return attention('journal', 'Edit history', 'This project changed since it was opened. Close and reopen it before you rely on this check.', undefined, null, engine)
}

function mediaRow(projectHealth: AggregatedProjectHealth | null, hasProject: boolean, scanFailed: boolean): HealthRow {
  if (!hasProject) return unsupported('media', 'Media, proxy & filmstrip', 'Open a project to check its media.')
  if (scanFailed) return attention('media', 'Media, proxy & filmstrip', 'The media check did not finish. Check again.', undefined, 'assets')
  if (!projectHealth) return checking('media', 'Media, proxy & filmstrip', 'Checking your media…', 'assets')
  const { media } = projectHealth
  if (media.status === 'unavailable') return attention('media', 'Media, proxy & filmstrip', 'The project changed during the check. Reopen it, then check again.', undefined, 'assets')
  if (!projectHealth.complete) return checking('media', 'Media, proxy & filmstrip', `Checking ${media.checked_count} of ${media.asset_count} media files…`, 'assets')
  if (media.page.offline > 0 && (media.page.changed_count ?? 0) > 0) return recoverable('media', 'Media, proxy & filmstrip', `${media.page.offline} media file${plural(media.page.offline)} unavailable; ${media.page.changed_count} changed on disk.`, 'Open Assets to relink missing files or use the new file.', 'assets')
  if (media.page.offline > 0) return recoverable('media', 'Media, proxy & filmstrip', `${media.page.offline} media file${plural(media.page.offline)} cannot be found.`, 'Open Assets to find the original again.', 'assets')
  if ((media.page.changed_count ?? 0) > 0) return recoverable('media', 'Media, proxy & filmstrip', `${media.page.changed_count} media file${plural(media.page.changed_count ?? 0)} changed on disk.`, 'Open Assets to relink or use the new file.', 'assets')
  const missing = media.page.proxy_missing + media.page.filmstrip_missing
  if (missing > 0) return recoverable('media', 'Media, proxy & filmstrip', `${missing} preview file${plural(missing)} (proxy or filmstrip) ${missing === 1 ? 'is' : 'are'} missing.`, 'Open Assets to make them again. Nothing is changed from here.', 'assets')
  const unreported = media.page.proxy_not_recorded + media.page.filmstrip_not_recorded
  if (unreported > 0) return attention('media', 'Media, proxy & filmstrip', `${unreported} preview file${plural(unreported)} (proxy or filmstrip) not made yet.`, 'This is not an error: nothing is waiting and nothing has failed.', 'assets')
  return healthy('media', 'Media, proxy & filmstrip', `${media.asset_count} media file${plural(media.asset_count)} checked: all found.`, 'assets')
}

function jobsRow(jobsList: JobsListResult | null, scanFailed: boolean): HealthRow {
  if (scanFailed) return attention('jobs', 'Background jobs', 'The check of background jobs did not finish. Check again.')
  if (!jobsList) return checking('jobs', 'Background jobs', 'Checking background jobs…')
  const notices = jobsList.persistence_notices ?? []
  if (notices.length > 0) return recoverable('jobs', 'Background jobs', `${notices.length} record${plural(notices.length)} of past jobs need${notices.length === 1 ? 's' : ''} attention.`, 'The jobs you can see are not affected.', null, notices.map((notice) => notice.message).join(' '))
  const active = countJobs(jobsList.jobs, 'queued') + countJobs(jobsList.jobs, 'running')
  if (active > 0) return activeRecovery('jobs', 'Background jobs', `${active} background job${plural(active)} active.`)
  const failed = jobsList.jobs.filter((job) => job.state === 'failed')
  const trueFailures = failed.filter((job) => job.outcome_reason === 'true_failure')
  if (trueFailures.length > 0) return unrecoverable('jobs', 'Background jobs', `${trueFailures.length} job${plural(trueFailures.length)} failed.`, 'Look at why it failed before you try it again.')
  if (failed.length > 0) return attention('jobs', 'Background jobs', `${failed.length} job${plural(failed.length)} did not finish.`, 'You can retry them below.', null, labelledReasons(failed) || undefined)
  // Exports written but not passing their own checks: listed with the reason.
  const withProblems = jobsList.jobs.filter(finishedWithProblems)
  if (withProblems.length > 0) {
    const failedItems = withProblems.filter((job) => job.outcome_reason === 'items_failed').length
    const summary = failedItems === withProblems.length
      ? `${failedItems} batch export${plural(failedItems)} finished with failed items.`
      : failedItems === 0 && withProblems.every((job) => job.kind === 'render' || job.kind === 'render_queue')
        ? `${withProblems.length} export${plural(withProblems.length)} finished with problems: written, but not passing ${withProblems.length === 1 ? 'its' : 'their'} checks.`
        : failedItems === 0
          ? `${withProblems.length} background job${plural(withProblems.length)} finished with problems.`
        : `${withProblems.length} exports finished with problems or failed items.`
    return attention('jobs', 'Background jobs', summary, undefined, null, withProblems.map(problemsText).join(' '))
  }
  return healthy('jobs', 'Background jobs', 'No job is running and none needs attention.')
}

function captureRow(input: {
  hasProject: boolean
  doctor: RecorderDoctor | null
  doctorFailed: boolean
  recovery: CaptureRecoveryInventory | null
  recoveryFailed: boolean
}): HealthRow {
  if (!input.hasProject) return unsupported('capture', 'Capture', 'Open a project to check its recordings.', undefined, 'recording')
  const refusal = input.recovery?.captures.find((capture) => capture.recoverable === false && capture.message)?.message
  if (refusal) return attention('capture', 'Capture', refusal)
  if (input.doctorFailed || input.recoveryFailed) {
    return attention('capture', 'Capture', 'The recording check did not finish. Check again.', undefined, 'recording')
  }
  if (!input.doctor || !input.recovery) return checking('capture', 'Capture', 'Checking your recordings…', 'recording')
  if (!input.doctor.ready && input.doctor.screen_check === 'not_checked') {
    return { id: 'capture', label: 'Capture', state: 'not-checked', summary: 'Screen capture is not checked yet. Check it here, or it is checked when you start a recording.', action: 'check-capture' }
  }
  if (!input.doctor.ready && input.doctor.screen_check === 'permission_needed') {
    return attention('capture', 'Capture', 'Screen recording permission is needed: turn on ShellX Cut in System Settings > Privacy & Security > Screen & System Audio Recording, then quit and reopen ShellX Cut.', undefined, 'check-capture')
  }
  if (!input.doctor.ready) {
    return attention(
      'capture',
      'Capture',
      'Recording is not ready on this computer.',
      'Open Record to see what is missing.',
      'recording',
      input.doctor.cards.filter((card) => card.status !== 'ok').map((card) => card.detail).join(' ') || undefined,
    )
  }
  // Person-facing words; the snake-case states stay in the engine contract.
  const damagedStates = ['corrupt', 'torn_journal', 'quarantined'] as const
  const damagedWords: Record<typeof damagedStates[number], string> = {
    corrupt: 'its recovery record cannot be read',
    torn_journal: 'its recovery record was cut off',
    quarantined: 'a damaged part was set aside',
  }
  const damaged = input.recovery.captures.filter((capture) => damagedStates.includes(capture.state as typeof damagedStates[number]))
  if (damaged.length > 0) {
    const found = damagedStates.filter((state) => damaged.some((capture) => capture.state === state))
    const canRecover = damaged.some((capture) => capture.recoverable !== false)
    const detail = `For ${damaged.length === 1 ? 'this recording' : 'these recordings'}, ${found.map((state) => damagedWords[state]).join('; ')}.`
    const next = !canRecover ? ' The recording files are kept.'
      : damaged.every((capture) => capture.recoverable !== false)
        ? ' What could be read can still be added to the timeline.'
        : ' The recoverable recordings can be added to the timeline.'
    return attention('capture', 'Capture', `${damaged.length} recording${plural(damaged.length)} could not be fully recovered.`, detail + next, canRecover ? 'recover-recordings' : null)
  }
  // An unfinished capture (owner_ambiguous: no sealed result yet) or an
  // interrupted or recovered one; captures with nothing saved are left out.
  const waitingStates = ['owner_ambiguous', 'interrupted', 'recovered'] as const
  const waiting = input.recovery.captures.filter((capture) =>
    waitingStates.includes(capture.state as typeof waitingStates[number])
    && capture.recoverable !== false
    && !(capture.recoverable === undefined && capture.state === 'owner_ambiguous' && capture.checkpoints === 0))
  if (waiting.length > 0) {
    return recoverable(
      'capture',
      'Capture',
      `${waiting.length} recording${plural(waiting.length)} ${waiting.length === 1 ? 'was' : 'were'} interrupted.`,
      'What was saved can be added to the end of the timeline.',
      'recover-recordings',
    )
  }
  const audioPacketReceipts = input.recovery.captures.filter(
    (capture) => capture.receipt?.audio_first_packet_offset_ms != null,
  ).length
  return {
    id: 'capture',
    label: 'Capture',
    state: 'healthy',
    summary: input.recovery.captures.length === 0
      ? 'No recording needs recovery.'
      : `${input.recovery.captures.length} recording${plural(input.recovery.captures.length)} checked; none needs recovery.`,
    detail: audioPacketReceipts > 0
      ? `System audio timing was saved for ${audioPacketReceipts} recording${plural(audioPacketReceipts)} in this project.`
      : undefined,
    action: 'recording',
  }
}

function toolchainRow(report: DoctorReport | null, scanFailed: boolean): HealthRow {
  if (scanFailed) return attention('toolchain', 'Toolchain', 'The tool check did not finish. Check again.', undefined, 'toolchain')
  if (!report) return checking('toolchain', 'Toolchain', 'Checking the tools Cut uses…', 'toolchain')
  const missing = report.cards.filter((card) => card.status === 'missing')
  if (missing.length > 0) return recoverable('toolchain', 'Toolchain', `${missing.length} tool${plural(missing.length)} Cut uses ${missing.length === 1 ? 'is' : 'are'} missing.`, missing.map(toolchainCardHint).join(' '), 'toolchain')
  const notHealthy = report.cards.filter((card) => card.status !== 'ok')
  if (notHealthy.length > 0) return attention('toolchain', 'Toolchain', `${notHealthy.length} tool${plural(notHealthy.length)} ${notHealthy.length === 1 ? 'needs' : 'need'} attention.`, notHealthy.map(toolchainCardHint).join(' '), 'toolchain')
  return healthy('toolchain', 'Toolchain', 'All the tools Cut uses were found.', 'toolchain')
}

export function healthRecoveryRows(input: {
  hasProject: boolean
  projectHealth: AggregatedProjectHealth | null
  projectHealthScanFailed?: boolean
  jobs: JobsListResult | null
  jobsScanFailed?: boolean
  captureDoctor: RecorderDoctor | null
  captureDoctorFailed?: boolean
  captureRecovery: CaptureRecoveryInventory | null
  captureRecoveryFailed?: boolean
  toolchain: DoctorReport | null
  toolchainScanFailed?: boolean
}): HealthRow[] {
  return [
    journalRow(input.projectHealth, input.hasProject, input.projectHealthScanFailed === true),
    mediaRow(input.projectHealth, input.hasProject, input.projectHealthScanFailed === true),
    editingCacheRow(input.projectHealth?.editing_cache, input.hasProject, input.projectHealthScanFailed === true),
    jobsRow(input.jobs, input.jobsScanFailed === true),
    captureRow({
      hasProject: input.hasProject,
      doctor: input.captureDoctor,
      doctorFailed: input.captureDoctorFailed === true,
      recovery: input.captureRecovery,
      recoveryFailed: input.captureRecoveryFailed === true,
    }),
    toolchainRow(input.toolchain, input.toolchainScanFailed === true),
  ]
}

function plural(count: number): string { return count === 1 ? '' : 's' }
function healthy(id: HealthRow['id'], label: string, summary: string, action: HealthAction = null): HealthRow { return { id, label, state: 'healthy', summary, action } }
function checking(id: HealthRow['id'], label: string, summary: string, action: HealthAction = null): HealthRow { return { id, label, state: 'checking', summary, action } }
function attention(id: HealthRow['id'], label: string, summary: string, detail?: string, action: HealthAction = null, engineText?: string): HealthRow { return { id, label, state: 'attention', summary, detail, action, ...(engineText ? { engineText } : {}) } }
function recoverable(id: HealthRow['id'], label: string, summary: string, detail?: string, action: HealthAction = null, engineText?: string): HealthRow { return { id, label, state: 'recoverable', summary, detail, action, ...(engineText ? { engineText } : {}) } }
function activeRecovery(id: HealthRow['id'], label: string, summary: string, action: HealthAction = null): HealthRow { return { id, label, state: 'active-recovery', summary, action } }
function unrecoverable(id: HealthRow['id'], label: string, summary: string, detail?: string): HealthRow { return { id, label, state: 'unrecoverable', summary, detail, action: null } }
function unsupported(id: HealthRow['id'], label: string, summary: string, detail?: string, action: HealthAction = null): HealthRow { return { id, label, state: 'unsupported', summary, detail, action } }
