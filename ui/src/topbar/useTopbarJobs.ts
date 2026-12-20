import { useEffect, useSyncExternalStore } from 'react'
import { callVerb, type JobRecord } from '../lib/client'
import { events } from '../lib/events'
import {
  allFailedJobNotices,
  failedJobNotices,
  type FailedJobNotice,
  type FailedJobNotices,
} from '../lib/failedJobNotices'
import {
  interruptedJobNotices,
  interruptedJobNoticesNewestFirst,
  interruptedKey,
  readInterruptedJobs,
  type InterruptedJob,
} from '../lib/interruptedJobNotices'

const NO_FAILED_JOBS: FailedJobNotices = { shown: [], hidden: 0 }

export interface JobView {
  job_id: string
  kind: string
  display_name?: string
  state: 'queued' | 'running'
  progress: number
  message?: string
  queue?: { resource: string; max_running: number; position?: number; waiting?: number }
  waiting_on?: { job_id: string; kind: string }
}

export interface RetryableJobView {
  job_id: string
  kind: string
  attempt: number
  root_job_id: string
}

export function isRenderBlockingJobKind(kind: string): boolean {
  return (
    kind === 'render' ||
    kind === 'reframe' ||
    kind.startsWith('reframe-') ||
    kind === 'render_queue'
  )
}

/** Stable active projection from the unordered server map. Queue positions are
 * per resource and use durable creation order; they are presentation facts,
 * not persisted scheduler promises. */
export function activeJobViews(records: JobRecord[]): JobView[] {
  const active = records
    .filter((job) => job.state === 'queued' || job.state === 'running')
    .sort((left, right) => left.created_ts.localeCompare(right.created_ts) || left.job_id.localeCompare(right.job_id))
  const waiting = new Map<string, number>()
  for (const job of active) {
    if (job.state === 'queued' && job.queue) {
      waiting.set(job.queue.resource, (waiting.get(job.queue.resource) ?? 0) + 1)
    }
  }
  const positions = new Map<string, number>()
  return active.map((job) => {
    const queue = job.state === 'queued' ? job.queue : undefined
    let queueView: JobView['queue']
    if (queue) {
      const position = (positions.get(queue.resource) ?? 0) + 1
      positions.set(queue.resource, position)
      queueView = { ...queue, position, waiting: waiting.get(queue.resource) ?? 1 }
    }
    return {
      job_id: job.job_id,
      kind: job.kind,
      ...(job.display_name ? { display_name: job.display_name } : {}),
      state: job.state === 'queued' ? 'queued' : 'running',
      progress: job.progress,
      ...(job.message ? { message: job.message } : {}),
      ...(queueView ? { queue: queueView } : {}),
      ...(job.waiting_on ? { waiting_on: job.waiting_on } : {}),
    }
  })
}

/** Failed-job retry controls are entirely driven by the durable engine
 * projection. Clients do not reverse-engineer eligibility from kind/error. */
export function retryableJobViews(records: JobRecord[]): RetryableJobView[] {
  return records
    .filter((job) => (
      job.state === 'failed'
      && job.retry?.eligible === true
      && job.outcome !== 'cancelled'
      && job.outcome !== 'superseded'
      && job.outcome_reason !== 'user_cancelled'
      && job.outcome_reason !== 'project_switch_cancelled'
      && job.outcome_reason !== 'superseded'
    ))
    .sort((left, right) => left.created_ts.localeCompare(right.created_ts) || left.job_id.localeCompare(right.job_id))
    .map((job) => ({
      job_id: job.job_id,
      kind: job.kind,
      attempt: job.retry!.attempt,
      root_job_id: job.retry!.root_job_id,
    }))
}

interface JobsStoreSnapshot {
  jobs: Record<string, JobView>
  retryJobs: Record<string, RetryableJobView>
  failedJobs: FailedJobNotices
  statusNotes: FailedJobNotice[]
}

let jobsState: Record<string, JobView> = {}
let retryJobsState: Record<string, RetryableJobView> = {}
let failedState: FailedJobNotices = NO_FAILED_JOBS
let interruptedState: InterruptedJob[] = []
let statusNotesState: FailedJobNotice[] = []
const seedRequest = { current: 0 }
const lastRecords = { current: [] as JobRecord[] }
const dismissed = { current: new Set<string>() }
const watchSince = { current: Date.now() }
const listeners = new Set<() => void>()
let mountCount = 0
let stopStore: (() => void) | null = null

function buildSnapshot(): JobsStoreSnapshot {
  const failedJobs: FailedJobNotices = interruptedState.length > 0
    ? { shown: [...interruptedJobNotices(interruptedState), ...failedState.shown], hidden: failedState.hidden }
    : failedState
  return {
    jobs: jobsState,
    retryJobs: retryJobsState,
    failedJobs,
    statusNotes: statusNotesState,
  }
}

let snapshot: JobsStoreSnapshot = buildSnapshot()

function emit(): void {
  snapshot = buildSnapshot()
  for (const listener of listeners) listener()
}

function subscribeJobsStore(listener: () => void): () => void {
  listeners.add(listener)
  return () => { listeners.delete(listener) }
}

function getJobsStoreSnapshot(): JobsStoreSnapshot {
  return snapshot
}

function setJobs(updater: (prev: Record<string, JobView>) => Record<string, JobView>): void {
  jobsState = updater(jobsState)
  emit()
}

function setRetryJobs(updater: (prev: Record<string, RetryableJobView>) => Record<string, RetryableJobView>): void {
  retryJobsState = updater(retryJobsState)
  emit()
}

function refreshFailed(): void {
  failedState = failedJobNotices(lastRecords.current, watchSince.current, dismissed.current)
  statusNotesState = [
    ...allFailedJobNotices(lastRecords.current, watchSince.current, dismissed.current),
    ...interruptedJobNoticesNewestFirst(interruptedState),
  ]
  emit()
}

function forgetFailures(): void {
  seedRequest.current += 1
  lastRecords.current = []
  dismissed.current = new Set()
  watchSince.current = Date.now()
  failedState = NO_FAILED_JOBS
  statusNotesState = interruptedJobNoticesNewestFirst(interruptedState)
  emit()
}

async function seed(): Promise<void> {
  const request = ++seedRequest.current
  try {
    const r = await callVerb('jobs.list', {})
    if (request !== seedRequest.current) return
    const list = (r.ok && (r.result as { jobs?: JobRecord[] })?.jobs) || []
    jobsState = Object.fromEntries(activeJobViews(list).map((job) => [job.job_id, job]))
    retryJobsState = Object.fromEntries(retryableJobViews(list).map((job) => [job.job_id, job]))
    lastRecords.current = list
    refreshFailed()
  } catch {
    // Transport down: connection state is handled by the status bar.
  }
}

// Work a kill, crash or power cut stopped: told at start, project or not.
async function seedInterrupted(): Promise<void> {
  try {
    const r = await callVerb('jobs.interrupted', {})
    if (r.ok) {
      interruptedState = readInterruptedJobs(r.result)
      refreshFailed()
    }
  } catch {
    // Transport down: connection state is handled by the status bar.
  }
}

function startJobsStore(): () => void {
  const offStatus = events.onStatus((s) => {
    if (s === 'open') {
      void seed()
      void seedInterrupted()
    }
  })
  const offEvents = events.subscribe((ev) => {
    if (ev.type === 'event_gap') {
      void seed()
      void seedInterrupted()
    } else if (ev.type === 'job_progress') {
      // The job ENDED (done, failed or cancelled): learn it from the engine's
      // job state. Progress alone says nothing about an ending, an ended job
      // keeps the progress it reached.
      if (ev.terminal) {
        void seed()
        return
      }
      seedRequest.current += 1
      setJobs((prev) => {
        const next = { ...prev }
        next[ev.job_id] = {
          job_id: ev.job_id,
          kind: ev.kind,
          ...(ev.display_name ? { display_name: ev.display_name } : {}),
          state: 'running',
          progress: ev.progress,
          ...(ev.message ? { message: ev.message } : {}),
        }
        return next
      })
    } else if (ev.type === 'render_done') {
      void seed()
    } else if (ev.type === 'project_changed') {
      forgetFailures()
      void seed()
    }
  })
  void seed()
  void seedInterrupted()
  const poll = window.setInterval(() => void seed(), 3_000)
  return () => {
    seedRequest.current += 1
    window.clearInterval(poll)
    offStatus()
    offEvents()
  }
}

function useMountJobsStore(): void {
  useEffect(() => {
    mountCount += 1
    if (mountCount === 1) stopStore = startJobsStore()
    return () => {
      mountCount = Math.max(0, mountCount - 1)
      if (mountCount === 0 && stopStore) {
        stopStore()
        stopStore = null
      }
    }
  }, [])
}

function removeJob(jobId: string): void {
  setJobs((previous) => {
    const next = { ...previous }
    delete next[jobId]
    return next
  })
}

function removeRetryJob(jobId: string): void {
  setRetryJobs((previous) => {
    const next = { ...previous }
    delete next[jobId]
    return next
  })
}

export type DismissStatusNoteResult =
  | { ok: true }
  | { ok: false; kind: 'engine_refused' | 'transport_error' }

const inFlightInterruptedDismissals = new Map<string, Promise<DismissStatusNoteResult>>()

export function noteDismissFailureToast(jobId: string, kind: 'engine_refused' | 'transport_error') {
  return {
    tone: 'error' as const,
    title: 'This notice could not be dismissed.',
    text: kind === 'transport_error'
      ? 'The program could not be reached, so the notice stays shown. Try again.'
      : 'The program could not record the dismissal, so the notice stays shown. Try again.',
    key: `note-dismiss-${jobId}`,
  }
}

async function dismissFailedJob(jobId: string): Promise<DismissStatusNoteResult> {
  const key = interruptedKey(jobId)
  if (key !== null) {
    const existing = inFlightInterruptedDismissals.get(key)
    if (existing) return existing
    const pending = (async (): Promise<DismissStatusNoteResult> => {
      try {
        const r = await callVerb('jobs.interrupted_dismiss', { key })
        const dismissedOk = r.ok && (r.result as { dismissed?: unknown } | undefined)?.dismissed === true
        if (!dismissedOk) return { ok: false, kind: 'engine_refused' }
        interruptedState = interruptedState.filter((job) => job.key !== key)
        refreshFailed()
        return { ok: true }
      } catch {
        return { ok: false, kind: 'transport_error' }
      } finally {
        inFlightInterruptedDismissals.delete(key)
      }
    })()
    inFlightInterruptedDismissals.set(key, pending)
    return pending
  }
  dismissed.current.add(jobId)
  refreshFailed()
  return { ok: true }
}

/** The person's Dismiss on a status note, for ui.dismiss_note. */
export const dismissStatusNote = dismissFailedJob

/** Tracks running jobs for the topbar chip and Render button disabled state,
 * plus failed jobs the person has not dismissed. A project change forgets the
 * dismissals and ignores failures from before it. */
export function useTopbarJobs() {
  useMountJobsStore()
  const { jobs, retryJobs, failedJobs } = useSyncExternalStore(subscribeJobsStore, getJobsStoreSnapshot)
  const jobList = Object.values(jobs)
  const retryJobList = Object.values(retryJobs)
  const renderRunning = jobList.some((j) => isRenderBlockingJobKind(j.kind))
  return { jobList, retryJobList, failedJobs, renderRunning, removeJob, removeRetryJob, dismissFailedJob }
}

/** Every current status note (shown and unshown in the bar, including
 * interrupted work), newest first, from the same store as the status bar. */
export function useStatusNotes() {
  useMountJobsStore()
  const { statusNotes } = useSyncExternalStore(subscribeJobsStore, getJobsStoreSnapshot)
  return { notes: statusNotes, dismiss: dismissFailedJob }
}
