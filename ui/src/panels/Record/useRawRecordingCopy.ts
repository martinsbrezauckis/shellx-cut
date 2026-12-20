import { useCallback, useEffect, useRef, useState } from 'react'
import { callVerb } from '../../lib/client'
import { withAuthorizedOutputPath } from '../../lib/exportDestination'
import { availabilitySentence, useAvailability } from '../../lib/availability'
import { pickExportOutput } from '../../lib/tauri'
import { firstPathStart } from '../../lib/safeSystemText'
import { humanFailureMessage, isAgentInstruction } from '../../lib/userActionFeedback'
import { useRecordingJobPolling, type RecordingJobStatus } from './useRecordingJobPolling'

interface CopyJob { id: string; projectKey: string; ownerKey: string }
interface CopyOwner { projectKey: string | null; ownerKey: string | null }
interface CopyNotice { owner: CopyOwner; text: string }

const CONTROL_OR_ESCAPE = /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/
const OS_ERROR_DETAIL = /\(os error \d+\)/i

function isDirtySystemDetail(value: string | null | undefined): boolean {
  const trimmed = value?.trim() ?? ''
  if (!trimmed) return false
  return firstPathStart(trimmed) >= 0 || CONTROL_OR_ESCAPE.test(trimmed) || OS_ERROR_DETAIL.test(trimmed)
}

function copyFailureNote(error: {
  code?: string | null
  message?: string | null
  cause?: string | null
  suggested_action?: string | null
  requirement?: { id?: string } | null
} | null | undefined): string {
  const sanitized = error
    ? {
        ...error,
        message: isDirtySystemDetail(error.message) ? 'Cut could not copy the recording' : error.message,
        cause: isDirtySystemDetail(error.cause) ? null : error.cause,
        suggested_action: isDirtySystemDetail(error.suggested_action) ? null : error.suggested_action,
      }
    : error
  const action = sanitized?.suggested_action?.trim() ?? ''
  if (action && isAgentInstruction(action)) {
    const cleaned = action
      .replace(
        /Pass a different path to screen_record\.copy_raw so the source recording is kept\./i,
        "Keep the original file in this project's export folder, then choose a new destination.",
      )
      .replace(
        /Restore the original recording file, then call screen_record\.copy_raw again\./i,
        'Restore the original recording file, then try saving a copy again.',
      )
      .replace(
        /Pass raw_path[^.]*screen_record\.copy_raw\./i,
        'Finish saving the recording first, then try saving a copy again.',
      )
      .replace(
        /Check access and free space in the source and destination folders, then call screen_record\.copy_raw again\./i,
        'Check access and free space in the source and destination folders, then try saving a copy again.',
      )
      .replace(
        /Call screen_record\.copy_raw again if you still want a copy\./i,
        'Try saving a copy again if you still want a copy.',
      )
    if (!isAgentInstruction(cleaned)) {
      return humanFailureMessage({ ...sanitized, suggested_action: cleaned }, 'Cut could not copy the recording')
    }
  }
  return humanFailureMessage(sanitized, 'Cut could not copy the recording')
}

/** Post-Stop Save a copy; the first raw MP4 has already been saved. */
export function useRawRecordingCopy(rawPath: string | null, projectKey: string | null, takeKey: string | null = null) {
  const chooser = useAvailability('shell.desktop')
  const [job, setJob] = useState<CopyJob | null>(null)
  const [submitting, setSubmitting] = useState(false)
  const [notice, setNotice] = useState<CopyNotice | null>(null)
  const pendingRef = useRef(false)
  const admittedRef = useRef<CopyJob | null>(null)
  const cancelRef = useRef(false)
  const liveRef = useRef(true)
  const projectRef = useRef(projectKey)
  const ownerKey = projectKey && rawPath ? JSON.stringify([projectKey, takeKey, rawPath]) : null
  const ownerRef = useRef<CopyOwner>({ projectKey, ownerKey })
  if (ownerRef.current.projectKey !== projectKey || ownerRef.current.ownerKey !== ownerKey) {
    ownerRef.current = { projectKey, ownerKey }
  }
  const owner = ownerRef.current
  projectRef.current = projectKey

  useEffect(() => {
    liveRef.current = true
    return () => { liveRef.current = false }
  }, [])

  const isCurrent = useCallback((job: CopyJob) => liveRef.current && admittedRef.current === job
      && job.projectKey === projectRef.current, [])
  const showJobNote = useCallback((job: CopyJob, text: string) => {
    const current = ownerRef.current
    if (admittedRef.current === job && job.projectKey === current.projectKey && job.ownerKey === current.ownerKey) {
      setNotice({ owner: current, text })
    }
  }, [])
  const onStatus = useCallback((job: CopyJob, status: RecordingJobStatus) => {
    if (status === 'unknown' || status === 'mismatch') {
      showJobNote(job, 'Copy status unknown; checking again…')
      return
    }
    if (status.state === 'done' || status.state === 'failed') {
      if (status.state === 'done') showJobNote(job, 'Copy saved.')
      else showJobNote(job, status.outcome === 'cancelled' || status.error?.code === 'job_cancelled'
        ? 'Copy canceled.' : copyFailureNote(status.error))
      admittedRef.current = null
      setJob(null)
      return
    }
    const fallback = status.state === 'queued' ? 'Copy queued…' : 'Saving copy…'
    showJobNote(job, typeof status.message === 'string' && status.message.trim() ? status.message.trim() : fallback)
  }, [showJobNote])
  const wakeRef = useRecordingJobPolling({ job, projectKey, kind: 'screen_record_copy_raw', isCurrent, onStatus })

  const saveCopy = useCallback(async () => {
    if (!rawPath || !ownerKey || !projectKey || pendingRef.current || admittedRef.current) return
    const intentCurrent = () => liveRef.current && ownerRef.current === owner
    const showIntentNote = (text: string) => {
      if (intentCurrent()) setNotice({ owner, text })
    }
    if (chooser.state === 'absent') { showIntentNote(availabilitySentence('shell.desktop')); return }
    pendingRef.current = true
    setSubmitting(true)
    showIntentNote('Choosing where to save the copy…')
    const assertActive = () => {
      if (!intentCurrent()) throw new Error('recording changed before copy started')
    }
    let submitted = false
    try {
      const path = await pickExportOutput({ title: 'Save a copy of the raw recording', defaultPath: 'raw_recording-copy.mp4', filters: [{ name: 'MP4 video', extensions: ['mp4'] }] })
      if (!liveRef.current) return
      if (!intentCurrent()) return
      if (!path) {
        showIntentNote('Copy canceled. The original MP4 is saved.')
        return
      }
      showIntentNote('Queueing raw MP4 copy…')
      const reply = await withAuthorizedOutputPath(path, () => {
        assertActive()
        submitted = true
        return callVerb('screen_record.copy_raw', { source: rawPath, path, expected_origin_path_sha256: projectKey })
      }, { assertActive, origin: projectKey })
      if (!liveRef.current) return
      if (!reply.ok) {
        showIntentNote(copyFailureNote(reply.error))
        return
      }
      const id = (reply.result as { job_id?: unknown } | undefined)?.job_id
      if (typeof id !== 'string' || !id.trim() || id !== id.trim()) {
        showIntentNote('Could not confirm that copying started. Check Jobs before trying again; a second attempt may create a duplicate.')
        return
      }
      const admitted = { id, projectKey, ownerKey }
      admittedRef.current = admitted
      setJob(admitted)
    } catch (error) {
      if (!liveRef.current) return
      if (submitted) {
        showIntentNote('Could not confirm that copying started. Check Jobs before trying again; a second attempt may create a duplicate.')
      } else if (!intentCurrent()) {
        return
      } else {
        showIntentNote('Could not save copy. Check access and try again.')
      }
    } finally {
      pendingRef.current = false
      if (liveRef.current) setSubmitting(false)
    }
  }, [rawPath, ownerKey, projectKey, owner, chooser.state])

  const cancelCopy = useCallback(async () => {
    const admitted = admittedRef.current
    if (!admitted || admitted.projectKey !== projectRef.current || admitted.ownerKey !== ownerRef.current.ownerKey || cancelRef.current) return
    cancelRef.current = true
    showJobNote(admitted, 'Canceling copy…')
    try {
      const reply = await callVerb('jobs.cancel', { job_id: admitted.id, expected_origin_path_sha256: admitted.projectKey })
      if (liveRef.current && admittedRef.current === admitted && admitted.projectKey === projectRef.current && !reply.ok) {
        showJobNote(admitted, 'Copy cancellation not confirmed; checking copy status…')
      }
    } catch {
      if (liveRef.current && admittedRef.current === admitted && admitted.projectKey === projectRef.current) {
        showJobNote(admitted, 'Copy cancellation not confirmed; checking copy status…')
      }
    } finally {
      cancelRef.current = false
      wakeRef.current?.()
    }
  }, [showJobNote])

  const blockedNote = job && job.ownerKey !== ownerKey
    ? job.projectKey !== projectKey
      ? 'A previous project copy is unresolved. Return to that project to check its status.'
      : 'A previous recording copy is still being checked. Wait before copying this recording.'
    : ''
  return { jobId: job?.id ?? null, running: !!job || submitting,
    cancelable: !!job && job.projectKey === projectKey && job.ownerKey === ownerKey,
    note: blockedNote || (notice?.owner === owner ? notice.text : ''), saveCopy, cancelCopy }
}
