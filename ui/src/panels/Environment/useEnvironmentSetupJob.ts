import { useEffect, useRef, useState } from 'react'
import { callVerb, type JobRecord } from '../../lib/client'
import { events } from '../../lib/events'
import { dedupeSentences, jobFailureText, messageWithNextStep } from '../../lib/jobFailureText'
import type { SetupStart } from '../../lib/doctor'

const SETUP_JOB_POLL_MS = 750
export const SETUP_JOB_MAX_POLLS = 960
export const SETUP_JOB_MAX_READ_FAILURES = 5

export function setupStillRunningText(name: string, jobId: string): string {
  return `${name} is still running in the background (job ${jobId}). See it in the Jobs list; wait for it to finish before starting another.`
}

export function setupWarningText(result: unknown): string {
  const warnings = result && typeof result === 'object' && 'warnings' in result ? result.warnings : null
  if (Array.isArray(warnings)) {
    const parts = warnings.filter((value): value is string => typeof value === 'string' && value.trim().length > 0)
    if (result && typeof result === 'object') {
      const record = result as Record<string, unknown>
      for (const key of ['model_warm_error', 'installation_record_error'] as const) {
        const error = record[key]
        if (error && typeof error === 'object' && 'suggested_action' in error && typeof error.suggested_action === 'string') parts.push(error.suggested_action)
      }
    }
    const text = dedupeSentences(parts)
    if (text) return text
  }
  return 'Setup completed with warnings. Check the Jobs list for details.'
}

export function setupFailureText(record: JobRecord): string {
  const failure = jobFailureText(record, 'Setup failed.')
  const result = record.result
  const preservation = result && typeof result === 'object' && 'preservation_message' in result
    && typeof result.preservation_message === 'string' ? result.preservation_message : ''
  return dedupeSentences([failure, preservation])
}

interface JobUi {
  busy: boolean
  pct: number | null
  msg: string | null
  err: string | null
}

const IDLE_JOB: JobUi = { busy: false, pct: null, msg: null, err: null }
const STATUS_READ_ERROR = 'Could not read setup progress'

export function useEnvironmentSetupJob(onChanged: () => void, setupKind?: 'setup_matte' | 'setup_perception') {
  const [job, setJob] = useState<JobUi>(setupKind ? { ...IDLE_JOB, busy: true, msg: 'Checking setup' } : IDLE_JOB)
  const refusedRequirementRef = useRef<string | null>(null)
  const activeJobRef = useRef<string | null>(null)
  const mountedRef = useRef(true)

  useEffect(() => {
    mountedRef.current = true
    return () => {
      mountedRef.current = false
      activeJobRef.current = null
    }
  }, [])

  // Reattach after this card is reopened, including a setup started elsewhere.
  useEffect(() => {
    if (!setupKind) return
    let current = true
    const controller = new AbortController()
    const deadline = setTimeout(() => controller.abort(), 15000)
    setJob({ ...IDLE_JOB, busy: true, msg: 'Checking setup' })
    void (async () => {
      try {
        const reply = await callVerb('jobs.list', {}, controller.signal)
        clearTimeout(deadline)
        if (!current || !mountedRef.current) return
        if (!reply.ok) {
          setJob({ ...IDLE_JOB, err: `${messageWithNextStep(reply.error, 'Could not check setup jobs.')} A setup may still be running; check the Jobs list.` })
          return
        }
        const jobs = (reply.result as { jobs?: JobRecord[] } | undefined)?.jobs ?? []
        const active = jobs.find((item) => item.kind === setupKind && (item.state === 'queued' || item.state === 'running'))
        if (active) {
          const name = setupKind === 'setup_matte' ? 'background-removal setup' : 'captions install'
          await runJob(async () => ({ job_id: active.job_id }), `could not start ${name}`, 0, true)
        } else setJob(IDLE_JOB)
      } catch {
        clearTimeout(deadline)
        if (current && mountedRef.current) setJob({ ...IDLE_JOB, err: 'Could not check setup jobs. A setup may still be running; check the Jobs list.' })
      }
    })()
    return () => { current = false; clearTimeout(deadline); controller.abort(); activeJobRef.current = null }
  }, [setupKind])

  useEffect(() => events.onEvent((event) => {
    if (event.type === 'doctor_updated' && refusedRequirementRef.current === 'vc_runtime'
      && event.report.cards.some((card) => card.id === 'vc-runtime' && card.status === 'ok')) {
      refusedRequirementRef.current = null
      setJob((current) => current.busy ? current : { ...current, err: null })
    }
    if (event.type !== 'job_progress') return
    if (!mountedRef.current || event.job_id !== activeJobRef.current) return
    setJob((current) => current.busy
      ? { ...current, pct: Math.round(event.progress * 100), msg: event.message ?? current.msg }
      : current)
  }), [])

  const failStatusRead = (message = STATUS_READ_ERROR) => {
    activeJobRef.current = null
    if (mountedRef.current) {
      setJob({ busy: false, pct: null, msg: null, err: message })
    }
  }

  const runJob = async (
    start: () => Promise<SetupStart>,
    startError: string,
    maxPolls = SETUP_JOB_MAX_POLLS,
    knownActive = false,
  ) => {
    if (activeJobRef.current) return
    refusedRequirementRef.current = null
    setJob({ busy: true, pct: 0, msg: null, err: null })
    let started: SetupStart
    try {
      started = await start()
    } catch {
      if (mountedRef.current) {
        setJob({ busy: false, pct: null, msg: null, err: `${startError}: server unreachable` })
      }
      return
    }
    if (!mountedRef.current) return
    if (!started) {
      setJob({ busy: false, pct: null, msg: null, err: startError })
      return
    }
    if ('refused' in started) {
      refusedRequirementRef.current = started.requirement ?? null
      // The engine refused before starting (e.g. a missing prerequisite): its words.
      setJob({ busy: false, pct: null, msg: null, err: started.refused || startError })
      return
    }

    const jobId = started.job_id
    const setupName = /captions/i.test(startError) ? 'Captions setup'
      : /background.removal/i.test(startError) ? 'Background removal setup' : 'Tool download'
    activeJobRef.current = jobId
    let readFailures = 0
    let statusReadable = knownActive
    for (let poll = 0; ; poll += 1) {
      if (poll === maxPolls && mountedRef.current) {
        setJob((current) => ({ ...current, err: statusReadable ? setupStillRunningText(setupName, jobId) : `Could not check ${setupName.toLowerCase()}. It may still be running (job ${jobId}); check the Jobs list before starting another.` }))
      }
      await new Promise((resolve) => setTimeout(resolve, SETUP_JOB_POLL_MS))
      if (!mountedRef.current || activeJobRef.current !== jobId) return

      let response
      const statusController = new AbortController()
      const statusDeadline = setTimeout(() => statusController.abort(), 15000)
      try {
        response = await callVerb('jobs.status', { job_id: jobId }, statusController.signal)
      } catch {
        statusReadable = false
        readFailures += 1
        if (readFailures < SETUP_JOB_MAX_READ_FAILURES) continue
        setJob((current) => ({ ...current, err: `${STATUS_READ_ERROR}. The setup may still be running (job ${jobId}); check the Jobs list.` }))
        continue
      } finally {
        clearTimeout(statusDeadline)
      }
      if (!response.ok) {
        if (response.error?.code === 'not_found') {
          failStatusRead('This setup is no longer running. Check again, and start it again if it is still needed.')
          onChanged()
          return
        }
        statusReadable = false
        readFailures += 1
        if (readFailures < SETUP_JOB_MAX_READ_FAILURES) continue
        setJob((current) => ({ ...current, err: `${messageWithNextStep(response.error, STATUS_READ_ERROR)} The setup may still be running (job ${jobId}); check the Jobs list.` }))
        continue
      }

      statusReadable = true
      const recovered = readFailures > 0
      readFailures = 0
      if (!mountedRef.current || activeJobRef.current !== jobId) return
      const record = response.result as JobRecord
      const recordMessage = (record as JobRecord & { message?: string }).message
      const message = typeof recordMessage === 'string' ? recordMessage : null
      setJob((current) => ({
        ...current,
        err: recovered ? (poll >= maxPolls ? setupStillRunningText(setupName, jobId) : null) : current.err,
        pct: Math.round(record.progress * 100),
        msg: message ?? current.msg,
      }))
      if (record.state === 'done') {
        activeJobRef.current = null
        if (!mountedRef.current) return
        const warning = record.completion === 'done_with_warnings'
          ? setupWarningText(record.result)
          : null
        setJob({ busy: false, pct: 100, msg: 'done', err: warning })
        onChanged()
        return
      }
      if (record.state === 'failed') {
        // The engine's reason and its next step, as on every failed-job surface.
        failStatusRead(setupFailureText(record))
        // A canceled or failed staged repair may have restored the previous
        // tools after a scan of the replacement. Refresh the displayed card.
        onChanged()
        return
      }
    }

  }

  return { job, runJob }
}
