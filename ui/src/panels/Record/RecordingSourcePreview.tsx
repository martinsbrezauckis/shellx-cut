import { Availability, useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { Notice } from '../../ds/feedback'
import { configLockConditions, type RecordLock } from './recordLock'
import { recordingNotice } from './recordingUiModel'
import type {
  ScreenRecordSourcePreviewStatus,
} from '../../lib/clientResults'
import {
  type RecordingSourcePreviewPresentation,
  type RecordingSourcePreviewTarget,
} from './recordingNativeSourcePreview'

interface RecordingSourcePreviewProps {
  preview: RecordingSourcePreviewPresentation
  status: ScreenRecordSourcePreviewStatus
  target: RecordingSourcePreviewTarget | null
  statusError: string | null
  /** Why the page cannot change now (a take is starting or running); null: it can. */
  lock?: RecordLock | null
  /** A preview call is in flight: a second press is ignored. */
  busy?: boolean
  onPause(): void
  onResume(): void
  onHide(): void
  onStop(): void
}

/**
 * Native preview status and lease controls. The start action lives in the
 * Studio plane; source selection remains exclusively in Screen & sound.
 */
export function RecordingSourcePreview({
  preview, status, target, statusError, lock = null, busy = false, onPause, onResume, onHide, onStop,
}: RecordingSourcePreviewProps) {
  const lockConditions = configLockConditions(lock)
  const pauseAnswer = useControl('record-source-preview-pause', lockConditions)
  const resumeAnswer = useControl('record-source-preview-resume', lockConditions)
  const hideAnswer = useControl('record-source-preview-hide', lockConditions)
  const stopAnswer = useControl('record-source-preview-stop', lockConditions)
  const quiet = busy ? 'quiet' as const : undefined
  const active = status.state === 'starting' || status.state === 'ready'
  const paused = status.state === 'paused'
  const ownsPreview = active || paused

  return (
    <section className="rec-source-preview" data-cut-record-source-preview data-cut-record-source-preview-state={preview.state} aria-label="Source preview">
      <header className="rec-source-preview__head">
        <strong>Source preview</strong>
        <small role="status" data-cut-record-source-preview-detail>{recordingNotice(preview.detail, 'The source preview is unavailable. Choose a source and try again.')}</small>
      </header>
      {target && <p className="rec-source-preview__target" data-cut-record-source-preview-target>{target.label}</p>}
      {statusError && <Notice tone="error" className="rec-source-preview__error" data-cut-record-source-preview-error>{recordingNotice(statusError, 'The source preview could not be changed. Check your source and try again.')}</Notice>}
      <Availability rule="record.source-preview">
      <div className="rec-source-preview__actions" aria-label="Source preview controls">
        {active && <Button size="sm" variant="quiet" data-cut-action="record-source-preview-pause" availability={pauseAnswer} busy={quiet} onClick={onPause}>Pause</Button>}
        {paused && <Button size="sm" variant="quiet" data-cut-action="record-source-preview-resume" availability={resumeAnswer} busy={quiet} onClick={onResume}>Resume</Button>}
        {ownsPreview && <>
          <Button size="sm" variant="quiet" data-cut-action="record-source-preview-hide" availability={hideAnswer} busy={quiet} onClick={onHide}>Hide</Button>
          <Button size="sm" variant="quiet" data-cut-action="record-source-preview-stop" availability={stopAnswer} busy={quiet} onClick={onStop}>Stop</Button>
        </>}
      </div>
      </Availability>
    </section>
  )
}
