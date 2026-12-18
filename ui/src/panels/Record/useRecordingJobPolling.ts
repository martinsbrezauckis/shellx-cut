import { useEffect, useRef } from 'react'
import { callVerb } from '../../lib/client'
import type { JobRecord } from '../../lib/jobModel'

export type RecordingJobStatus = JobRecord | 'unknown' | 'mismatch'

interface PollOptions<Job> {
  job: Job | null
  projectKey: string | null
  kind: 'screen_record_copy_raw' | 'screen_record_export'
  isCurrent: (job: Job) => boolean
  onStatus: (job: Job, status: RecordingJobStatus) => void
}

/** One poll at a time per delivery, even across a project round trip.
 * Cancellation wakes the poller but only a matching terminal status ends the job. */
export function useRecordingJobPolling<Job extends { id: string; projectKey: string }>({
  job, projectKey, kind, isCurrent, onStatus,
}: PollOptions<Job>) {
  const statusInFlightRef = useRef<Promise<unknown> | null>(null)
  const wakeRef = useRef<(() => void) | null>(null)

  useEffect(() => {
    if (!job || job.projectKey !== projectKey) return
    let stale = false
    let timer: number | null = null
    let inFlight = false
    let wakeRequested = false
    let failures = 0
    const current = () => !stale && isCurrent(job)
    const poll = async () => {
      if (!current() || inFlight) return
      const prior = statusInFlightRef.current
      if (prior) {
        try { await prior } catch { /* the prior effect reports its own failure */ }
        if (!current() || inFlight) return
      }
      inFlight = true
      let request: ReturnType<typeof callVerb<'jobs.status'>> | null = null
      try {
        request = callVerb('jobs.status', { job_id: job.id, expected_origin_path_sha256: job.projectKey })
        statusInFlightRef.current = request
        const reply = await request
        if (!current()) return
        const status = reply.result
        if (!reply.ok || !status) {
          failures += 1
          onStatus(job, 'unknown')
        } else if (status.job_id !== job.id || status.kind !== kind
          || !['queued', 'running', 'done', 'failed'].includes(status.state)) {
          failures += 1
          onStatus(job, 'mismatch')
        } else {
          failures = 0
          onStatus(job, status)
        }
      } catch {
        if (current()) {
          failures += 1
          onStatus(job, 'unknown')
        }
      } finally {
        if (statusInFlightRef.current === request) statusInFlightRef.current = null
        inFlight = false
        if (current()) {
          const delay = wakeRequested ? 0 : failures ? Math.min(3_000, 500 * 2 ** failures) : 500
          wakeRequested = false
          timer = window.setTimeout(() => { void poll() }, delay)
        }
      }
    }
    wakeRef.current = () => {
      if (!current()) return
      if (inFlight) { wakeRequested = true; return }
      if (timer !== null) window.clearTimeout(timer)
      timer = null
      void poll()
    }
    void poll()
    return () => {
      stale = true
      if (timer !== null) window.clearTimeout(timer)
      wakeRef.current = null
    }
  }, [job, projectKey, kind, isCurrent, onStatus])

  return wakeRef
}
