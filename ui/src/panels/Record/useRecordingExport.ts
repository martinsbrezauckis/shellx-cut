//! Async screen-record export status and cancellation UI.

import { useCallback, useEffect, useRef, useState } from 'react'
import { callVerb } from '../../lib/client'
import { withAuthorizedOutputPath } from '../../lib/exportDestination'
import { RECORDING_EXPORT_FAILURE_NOTICE } from './recordingUiModel'
import { useRecordingJobPolling, type RecordingJobStatus } from './useRecordingJobPolling'

export interface FinishedRecording { source: string; plan: string }
export interface RecordingExportJob {
  id: string
  format: 'mp4' | 'gif'
  startedAt: number
  ownerKey: string
  projectKey: string
}

interface DeliveryOwner { ownerKey: string | null; projectKey: string | null }

const ADMISSION_UNKNOWN =
  'Could not confirm that exporting started. Check Jobs before trying again; a second attempt may create a duplicate.'
const OUTPUT_PATH_HINT =
  'pick another file with "Choose file", or Clear it to use the default export folder'

function failureReason(error: unknown): string {
  if (error instanceof TypeError) return 'server unreachable'
  return error instanceof Error && error.message ? error.message : 'server unreachable'
}

function elapsed(startedAt: number): string {
  const seconds = Math.floor((Date.now() - startedAt) / 1000)
  return `${Math.floor(seconds / 60)}:${(seconds % 60).toString().padStart(2, '0')}`
}

interface Props {
  capture: FinishedRecording | null
  projectKey: string | null
  ownerKey: string | null
  format: 'mp4' | 'gif'
  outputPath: string | null
}

/// Queue a fenced export, then tell the user exactly whether it is queued,
/// rendering, saved, cancelled, or failed. The server owns the output lease
/// after the immediate response, so the temporary UI authorization may end.
export function useRecordingExport({ capture, projectKey, ownerKey, format, outputPath }: Props) {
  const [job, setJob] = useState<RecordingExportJob | null>(null)
  const [submitting, setSubmitting] = useState<DeliveryOwner | null>(null)
  const [notice, setNotice] = useState<{ owner: DeliveryOwner; text: string } | null>(null)
  const admittedRef = useRef<RecordingExportJob | null>(null)
  const pendingRef = useRef(false)
  const cancelRef = useRef(false)
  const liveRef = useRef(true)
  const ownerRef = useRef<DeliveryOwner>({ ownerKey, projectKey })
  if (ownerRef.current.ownerKey !== ownerKey || ownerRef.current.projectKey !== projectKey) {
    ownerRef.current = { ownerKey, projectKey }
  }
  // An owner round trip retires the displayed notice, while an admitted job
  // can still be reconciled when its project is active again.
  const owner = ownerRef.current

  useEffect(() => {
    liveRef.current = true
    return () => { liveRef.current = false }
  }, [])

  const showJobNote = useCallback((job: RecordingExportJob, text: string) => {
    const currentOwner = ownerRef.current
    if (admittedRef.current === job && job.ownerKey === currentOwner.ownerKey
      && job.projectKey === currentOwner.projectKey) setNotice({ owner: currentOwner, text })
  }, [])

  const isCurrent = useCallback((job: RecordingExportJob) => liveRef.current && admittedRef.current === job
      && job.projectKey === ownerRef.current.projectKey, [])
  const onStatus = useCallback((job: RecordingExportJob, status: RecordingJobStatus) => {
    if (status === 'mismatch') return
    if (status === 'unknown') {
      showJobNote(job, 'Export status unknown; checking again…')
      return
    }
    if (status.state === 'done' || status.state === 'failed') {
      if (status.state === 'done') {
        const result = status.result as { elapsed_ms?: number } | undefined
        const duration = typeof result?.elapsed_ms === 'number' ? ` (${(result.elapsed_ms / 1000).toFixed(1)}s)` : ''
        showJobNote(job, `Saved ${job.format.toUpperCase()}.${duration}`)
      } else if (status.outcome === 'cancelled' || status.error?.code === 'job_cancelled' || status.error?.code === 'render_cancelled') {
        showJobNote(job, `Export canceled after ${elapsed(job.startedAt)}.`)
      } else showJobNote(job, RECORDING_EXPORT_FAILURE_NOTICE)
      admittedRef.current = null
      setJob(null)
      return
    }
    const verb = status.state === 'queued' ? 'Queued' : 'Rendering'
    const phase = typeof status.message === 'string' && status.message.trim()
      ? status.message.trim() : `${verb} ${job.format.toUpperCase()}…`
    showJobNote(job, `${phase} · ${elapsed(job.startedAt)}`)
  }, [showJobNote])
  const wakeRef = useRecordingJobPolling({ job, projectKey, kind: 'screen_record_export', isCurrent, onStatus })

  const exportClip = useCallback(async () => {
    if (!capture || !ownerKey || !projectKey || pendingRef.current || admittedRef.current) return
    const intentCurrent = () => liveRef.current && ownerRef.current === owner
    const assertActive = () => {
      if (!intentCurrent()) throw new Error('recording changed before export started')
    }
    if (!intentCurrent()) return
    const showIntentNote = (text: string) => {
      if (intentCurrent()) setNotice({ owner, text })
    }
    pendingRef.current = true
    setSubmitting(owner)
    showIntentNote(`Queueing ${format.toUpperCase()} export…`)
    const path = outputPath ?? undefined
    let submitted = false
    try {
      const response = await withAuthorizedOutputPath(path, () => {
        assertActive()
        submitted = true
        return callVerb('screen_record.export', {
          source: capture.source,
          plan: capture.plan,
          format,
          path,
          expected_origin_path_sha256: projectKey,
        })
      }, { assertActive, origin: projectKey })
      if (!liveRef.current) return
      if (!response.ok) {
        showIntentNote(`export failed: ${response.error?.message ?? 'error'}`)
        return
      }
      const id = (response.result as { job_id?: unknown } | undefined)?.job_id
      if (typeof id !== 'string' || !id.trim() || id !== id.trim()) {
        showIntentNote(ADMISSION_UNKNOWN)
        return
      }
      const admitted = { id, format, startedAt: Date.now(), ownerKey, projectKey }
      admittedRef.current = admitted
      setJob(admitted)
    } catch (error) {
      if (submitted) showIntentNote(ADMISSION_UNKNOWN)
      else if (intentCurrent()) {
        const reason = failureReason(error)
        showIntentNote(path ? `export failed: ${reason} — ${OUTPUT_PATH_HINT}` : `export failed: ${reason}`)
      }
    } finally {
      pendingRef.current = false
      if (liveRef.current) setSubmitting(null)
    }
  }, [capture, format, outputPath, owner, ownerKey, projectKey])

  const cancelExport = useCallback(async () => {
    const admitted = admittedRef.current
    if (!admitted || admitted.projectKey !== owner.projectKey || admitted.ownerKey !== owner.ownerKey
      || ownerRef.current !== owner || cancelRef.current) return
    cancelRef.current = true
    showJobNote(admitted, `Canceling ${admitted.format.toUpperCase()} export…`)
    const unconfirmed = () => {
      if (liveRef.current && ownerRef.current === owner) showJobNote(admitted, 'Export cancellation not confirmed; checking export status…')
    }
    try {
      const response = await callVerb('jobs.cancel', { job_id: admitted.id, expected_origin_path_sha256: admitted.projectKey })
      if (!response.ok) unconfirmed()
    } catch {
      unconfirmed()
    } finally {
      cancelRef.current = false
      wakeRef.current?.()
    }
  }, [owner, showJobNote])

  const exportCancelable = !!job && job.projectKey === projectKey && job.ownerKey === ownerKey
  const exportRunning = exportCancelable || submitting === owner
  const pending = job ?? submitting
  const exportBlocked: 'project' | 'delivery' | null = pending && !exportRunning
    ? pending.projectKey === projectKey ? 'delivery' : 'project'
    : null
  return { exportJob: job, exportRunning, exportCancelable, exportBlocked,
    exportNote: notice?.owner === owner ? notice.text : '', exportClip, cancelExport }
}
