import type { callVerb } from '../lib/client'

// Preparation normally takes seconds; after two minutes the person must get the control back.
export const RECOVERY_PREPARATION_TIMEOUT_MS = 120_000
const REQUEST_TIMEOUT_MS = 10_000
const POLL_INTERVAL_MS = 600
export const PREPARATION_TIMEOUT_MESSAGE = 'Cut could not finish preparing to add this recording in time. Check Jobs, then press Add to timeline again.'

export interface PreparationWaitOptions {
  timeoutMs?: number
  requestTimeoutMs?: number
  pollMs?: number
}
export interface PreparationWait {
  deadline: number
  requestTimeoutMs: number
  pollMs: number
}
export class PreparationTimedOut extends Error {
  constructor() { super(PREPARATION_TIMEOUT_MESSAGE) }
}
class RequestTimedOut extends Error {}

/** One deadline starts at the press and is shared by every preparation job. */
export function startPreparationWait(options: PreparationWaitOptions = {}): PreparationWait {
  return { deadline: performance.now() + (options.timeoutMs ?? RECOVERY_PREPARATION_TIMEOUT_MS),
    requestTimeoutMs: options.requestTimeoutMs ?? REQUEST_TIMEOUT_MS, pollMs: options.pollMs ?? POLL_INTERVAL_MS }
}

export function checkPreparationDeadline(wait: PreparationWait): void {
  if (performance.now() >= wait.deadline) throw new PreparationTimedOut()
}

/** Bound a request even if its transport ignores abort; abort never cancels the engine job. */
async function limitedRequest<T>(wait: PreparationWait, limitMs: number, run: (signal: AbortSignal) => Promise<T>): Promise<T> {
  checkPreparationDeadline(wait)
  const remaining = wait.deadline - performance.now()
  const duration = Math.min(limitMs, remaining)
  const controller = new AbortController()
  let timer: ReturnType<typeof globalThis.setTimeout> | undefined
  try {
    return await Promise.race([
      Promise.resolve().then(() => run(controller.signal)),
      new Promise<never>((_resolve, reject) => {
        timer = globalThis.setTimeout(() => {
          controller.abort()
          reject(duration >= remaining ? new PreparationTimedOut() : new RequestTimedOut())
        }, duration)
      }),
    ])
  } finally {
    if (timer !== undefined) globalThis.clearTimeout(timer)
  }
}

/** Project open/state are also within the one deadline; preserve their usual errors. */
export async function beforePreparationDeadline<T>(wait: PreparationWait, run: (signal: AbortSignal) => Promise<T>): Promise<T> {
  try {
    const result = await limitedRequest(wait, Infinity, run)
    checkPreparationDeadline(wait)
    return result
  } catch (error) {
    checkPreparationDeadline(wait)
    throw error
  }
}

async function retryDelay(wait: PreparationWait): Promise<void> {
  checkPreparationDeadline(wait)
  await new Promise((resolve) => globalThis.setTimeout(resolve, Math.min(wait.pollMs, wait.deadline - performance.now())))
  checkPreparationDeadline(wait)
}

/** Read-only jobs calls that time out or fail are inconclusive until the deadline. */
async function readJob<T>(wait: PreparationWait, run: (signal: AbortSignal) => Promise<T>): Promise<T | undefined> {
  try {
    const result = await limitedRequest(wait, wait.requestTimeoutMs, run)
    checkPreparationDeadline(wait)
    return result
  } catch (error) {
    if (error instanceof PreparationTimedOut) throw error
    checkPreparationDeadline(wait)
    return undefined
  }
}

/** Wait for the job started by project.open before asking the engine to add a take. */
export async function waitForRecoveryPreparation(call: typeof callVerb, opened: unknown, wait: PreparationWait): Promise<boolean> {
  const scan = (opened as { recovery_scan?: { job_id?: unknown } } | null)?.recovery_scan
  const jobId = typeof scan?.job_id === 'string' ? scan.job_id : null
  if (!jobId) { checkPreparationDeadline(wait); return false }
  for (;;) {
    const status = await readJob(wait, (signal) => call('jobs.status', { job_id: jobId }, signal))
    if (status?.ok && status.result?.state === 'done') return true
    if (status?.ok && status.result?.state === 'failed') throw new Error('preparation did not finish; open the project again to retry')
    await retryDelay(wait)
  }
}

/** A project-local offer has no open reply. Jobs expose no project identity,
 * so wait conservatively for all active preparation jobs in this engine. */
export async function waitForLocalRecoveryPreparation(call: typeof callVerb, wait: PreparationWait): Promise<boolean> {
  for (;;) {
    const listed = await readJob(wait, (signal) => call('jobs.list', {}, signal))
    if (listed?.ok && Array.isArray(listed.result?.jobs)) {
      const active = listed.result.jobs.filter((job) => job.kind === 'recording_recovery' && (job.state === 'queued' || job.state === 'running'))
      for (const job of active) await waitForRecoveryPreparation(call, { recovery_scan: { job_id: job.job_id } }, wait)
      checkPreparationDeadline(wait)
      return active.length > 0
    }
    await retryDelay(wait)
  }
}
