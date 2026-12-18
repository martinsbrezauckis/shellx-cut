// statusbar — bottom status bar (status-bar contract).
// Connection, setup and folder, live and failed jobs, render checks,
// playhead/selection and build. barFit keeps whole recovery actions visible.
// Connection state comes from the shared event singleton. Active jobs use the
// same jobs.list-seeded tracker as the topbar, so reloading mid-render keeps the
// cancellation controls visible instead of waiting for a future progress event.
// Callers: App.tsx. Dependencies: lib/events, lib/client types, statusbar.css.

import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from 'react'
import { Icon } from '../icons'
import { Badge, Button, Chip, IconButton } from '../ds/controls/index'
import { toast } from '../ds/feedback/index'
import { callVerb, type Project, type RenderReceipt } from '../lib/client'
import { messageWithNextStep } from '../lib/jobFailureText'
import { envHealthLevel, optionalExtrasNote, type DoctorReport } from '../lib/doctor'
import { events, type ConnectionState } from '../lib/events'
import { folderName } from '../lib/exportDestination'
import { outputFolderLabel, outputFolderTitle } from '../lib/outputFolderStatus'
import { useOutputFolderStatus, useOutputFolderSync } from '../lib/useOutputFolder'
import { activeJobLabel, activeJobProgress } from '../lib/jobPresentation'
import { useTimeDisplay } from '../lib/timedisplay'
import { formatClock } from '../panels/Timeline/layout'
import { noteDismissFailureToast, useTopbarJobs } from '../topbar/useTopbarJobs'
import { FailedJobRows } from './FailedJobRows'
import { fitBar, type BarFit } from './barFit'
import { receiptSummary } from './receiptSummary'
import './statusbar.css'
import { Hint } from '../components/Hint'
import { cx } from '../ds/base'

export interface StatusBarProps {
  project: Project | null
  receipts: RenderReceipt[]
  playheadMs: number
  selectedClipIds: string[]
  opsCount: number
  clipboardNotice?: string | null
  /** The environment doctor report drives the environment chip's color/label. */
  doctor: DoctorReport | null
  /** Open the Settings>Environment drawer (the chip's click). */
  onOpenEnvironment: (category?: 'overview' | 'general' | 'health-recovery') => void
}

/** Build identity: vite mode + package version baked at build time. The
 *  version comes from `__APP_VERSION__` (vite `define` reads package.json — see
 *  vite.config.ts), so it can never drift from the package version (H2). */
const BUILD_ID = `cut-ui ${import.meta.env.MODE === 'production' ? `v${__APP_VERSION__}` : import.meta.env.MODE}`

// Same severity as the topbar Setup dot. The words carry the state even without color.
function envHealth(doctor: DoctorReport | null) {
  switch (envHealthLevel(doctor)) {
    case 'unknown':
      return { icon: <Icon name="spinner" />, label: 'Checking setup…' }
    case 'missing':
      return { icon: <Icon name="error" tone="danger" />, label: 'Video setup needed' }
    case 'degraded':
      return { icon: <Icon name="warning" tone="warn" />, label: 'Setup needs attention' }
    case 'ok':
      return { icon: <Icon name="success" tone="success" />, label: 'Setup ready' }
  }
}

export default function StatusBar({ project, receipts, playheadMs, selectedClipIds, opsCount, clipboardNotice, doctor, onOpenEnvironment }: StatusBarProps) {
  const [connection, setConnection] = useState<ConnectionState>('connecting')
  const [jobCancelErrors, setJobCancelErrors] = useState<Record<string, string>>({})
  const [jobCancelPending, setJobCancelPending] = useState<Record<string, true>>({})
  useOutputFolderSync()
  const outputFolder = useOutputFolderStatus()
  const outputDir = outputFolder?.dir ?? null
  const { jobList, retryJobList, failedJobs, removeJob, dismissFailedJob } = useTopbarJobs()
  const barRef = useRef<HTMLElement | null>(null)
  const probeRef = useRef<HTMLSpanElement | null>(null)
  const [barTick, setBarTick] = useState(0)
  const [fit, setFit] = useState<BarFit | null>(null)
  const timeMode = useTimeDisplay() // keep the bar's readout in lockstep with the timeline toggle
  const fps = project?.settings.fps ?? 30

  const cancelJob = async (jobId: string) => {
    if (jobCancelPending[jobId]) return
    setJobCancelErrors((previous) => {
      const next = { ...previous }
      delete next[jobId]
      return next
    })
    setJobCancelPending((previous) => ({ ...previous, [jobId]: true }))
    try {
      const r = await callVerb('jobs.cancel', { job_id: jobId })
      if (!r.ok) {
        const reason = messageWithNextStep(r.error, 'The program did not say why.')
        setJobCancelErrors((previous) => ({ ...previous, [jobId]: reason }))
        toast.show({ tone: 'error', title: 'This task could not be stopped.', text: reason, action: { label: 'Try again', onClick: () => void cancelJob(jobId) }, key: `job-cancel-${jobId}` })
        return
      }
      removeJob(jobId)
    } catch {
      const reason = 'The program could not be reached.'
      setJobCancelErrors((previous) => ({ ...previous, [jobId]: reason }))
      toast.show({ tone: 'error', title: 'This task could not be stopped.', text: reason, action: { label: 'Try again', onClick: () => void cancelJob(jobId) }, key: `job-cancel-${jobId}` })
    } finally {
      setJobCancelPending((previous) => {
        const next = { ...previous }
        delete next[jobId]
        return next
      })
    }
  }

  // Connection state remains local; active jobs are seeded and folded by the
  // shared tracker above so an already-running job survives a UI reload.
  useEffect(() => {
    const offStatus = events.onStatus(setConnection)
    return offStatus
  }, [])

  // Fit the notes to the bar: its width and its own parts are measured; the decision (barFit.ts) depends on those and never on itself.
  useEffect(() => {
    const bar = barRef.current
    if (!bar) return undefined
    const watch = new ResizeObserver(() => setBarTick((tick) => tick + 1))
    watch.observe(bar)
    void document.fonts?.ready.then(() => setBarTick((tick) => tick + 1))
    return () => watch.disconnect()
  }, [])
  const env = envHealth(doctor)
  const extras = optionalExtrasNote(doctor)
  const lastReceipt = receipts.length ? receipts[receipts.length - 1] : null
  const summary = lastReceipt && receiptSummary(lastReceipt)
  const verdict = summary?.tone === 'pass' ? <Icon name="success" tone="success" />
    : summary?.tone === 'fail' ? <Icon name="error" tone="danger" />
      : <Icon name="warning" tone="warn" />
  useLayoutEffect(() => {
    const bar = barRef.current
    const probe = probeRef.current
    if (!bar || !probe || failedJobs.shown.length === 0) {
      setFit((previous) => (previous === null ? previous : null))
      return
    }
    const style = getComputedStyle(bar)
    const gap = Number.parseFloat(style.columnGap) || 16
    const inner = bar.clientWidth - (Number.parseFloat(style.paddingLeft) || 0) - (Number.parseFloat(style.paddingRight) || 0)
    const width = (selector: string) => [...bar.querySelectorAll<HTMLElement>(selector)].reduce((sum, el) => sum + el.getBoundingClientRect().width, 0)
    const others = bar.querySelectorAll('.sb-job:not(.sb-job--failed)').length
    // never leave: connection, setup chip, the folder chip at its readable minimum, running and retry pills, a copy notice
    const fixed = width('.sb-conn') + width('.sb-env') + 150 + width('.sb-job:not(.sb-job--failed)') + (clipboardNotice ? 260 : 0)
    const fixedItems = 3 + others + (clipboardNotice ? 1 : 0)
    // Measure the proportional labels even when barFit has hidden a note or the receipt.
    // Each note also needs Details (except interrupted jobs), dismiss and the gaps.
    const rows = failedJobs.shown.map((job, i) => probe.children[i].getBoundingClientRect().width
      + (job.job_id.startsWith('interrupted:') ? 0 : 72 + 6) + 24 + 12)
    const receipt = probe.children[rows.length].getBoundingClientRect().width
    const next = fitBar({ inner, gap, fixed, fixedItems, rows, beyond: failedJobs.hidden, more: 120, readouts: [receipt, 100, 84, 120] })
    setFit((previous) => (previous && previous.rows === next.rows && previous.readouts === next.readouts && previous.text === next.text ? previous : next))
  }, [barTick, failedJobs.hidden, failedJobs.shown, jobList.length, retryJobList.length, jobCancelPending, clipboardNotice, connection, doctor, outputDir, summary?.text])

  // Use the connected endpoint rather than an assumed default because cutd can
  // bind a caller-selected address.
  const connLabel = connection === 'open' ? 'connected'
    : connection === 'connecting' ? 'reconnecting…' : 'disconnected'

  return (
    <footer ref={barRef} className={cx('sb', failedJobs.shown.length > 0 && 'sb--note')} data-readouts={fit && failedJobs.shown.length > 0 ? fit.readouts : undefined} style={fit && failedJobs.shown.length > 0 ? ({ '--note-text': `${fit.text}px` } as CSSProperties) : undefined} data-panel="statusbar" data-cut-panel="statusbar">
      <span className="sb-conn" data-cut-connection={connection}>
        <span className={`sb-dot sb-dot--${connection}`} />
        {connLabel}
      </span>

      <Chip
        className="sb-env"
        icon={env.icon}
        data-cut-env-chip
        data-cut-env-essential-ok={doctor ? doctor.essential_ok : 'unknown'}
        tooltip={`Open Settings for video tools, captions, optional services, and app information.${extras ? ` ${extras}` : ''}`}
        onClick={() => onOpenEnvironment('overview')}
      >
        {env.label}
      </Chip>

      <Button
        variant="quiet"
        size="sm"
        className={outputFolder && !outputFolder.usable ? 'sb-output sb-output--unusable' : 'sb-output'}
        data-cut-output-chip
        data-cut-output-dir={outputDir ?? ''}
        data-cut-output-usable={outputFolder ? String(outputFolder.usable) : ''}
        tooltip={outputFolderTitle(outputFolder)}
        icon={<Icon name="folder" size={14} />}
        onClick={() => onOpenEnvironment('general')}
      >
        <span className="sb-output-label">export folder:</span>
        {outputFolder && !outputFolder.usable && <span className="sb-output-warn">not usable:</span>}
        <span className="sb-output-path">{outputFolderLabel(outputFolder && outputFolder.dir ? { ...outputFolder, usable: true } : outputFolder, folderName)}</span>
      </Button>

      {jobList.map((j) => {
        const label = j.display_name || activeJobLabel(j.kind)
        const cancelPending = Boolean(jobCancelPending[j.job_id])
        const progress = cancelPending ? 'stopping safely…' : activeJobProgress(j)
        return (
          <Hint key={j.job_id} className="sb-job" data-cut-job={j.job_id} tip={`${label} · ${progress} · ${j.job_id}`}>
            <Badge status="running"><span className="sb-job-label">{label}</span> · {progress}</Badge>
            <IconButton
              size="xs"
              className={`sb-job-cancel${jobCancelErrors[j.job_id] ? ' sb-job-cancel--error' : ''}`}
              data-cut-job-cancel={j.job_id}
              data-cut-job-cancel-error={jobCancelErrors[j.job_id] || undefined}
              data-cut-job-cancel-pending={cancelPending ? 'true' : undefined}
              busy={cancelPending}
              icon={<Icon name="close" size={14} />}
              label={cancelPending ? `Stopping ${label.toLowerCase()}` : jobCancelErrors[j.job_id] ? `Retry canceling ${label.toLowerCase()}` : `Cancel ${label.toLowerCase()}`}
              onClick={() => void cancelJob(j.job_id)}
            />
          </Hint>
        )
      })}

      {retryJobList.map((j) => {
        const retryTask = j.kind === 'screen_record_export'
          ? 'recording export'
          : j.kind === 'verify-rerun'
            ? 'output check'
            : 'task'
        return (
          <Hint key={j.job_id} className="sb-job sb-job--retry" data-cut-job-retry-row={j.job_id} tip={`Failed ${retryTask} · attempt ${j.attempt}`}>
            <Badge status="error">Failed {retryTask}</Badge>
            <Button
              variant="quiet"
              size="sm"
              data-cut-job-retry-review={j.job_id}
              tooltip={`Review failed ${retryTask}`}
              aria-label={`Review failed ${retryTask}`}
              onClick={() => onOpenEnvironment('health-recovery')}
            >
              Review
            </Button>
          </Hint>
        )
      })}

      {failedJobs.shown.length > 0 && (
        <span ref={probeRef} className="sb-probe" aria-hidden="true">
          {failedJobs.shown.map(job => <Badge key={job.job_id} status="error">{job.title}</Badge>)}
          {summary ? <Chip variant="info" icon={verdict}>{summary.text}</Chip> : <Badge>No renders yet</Badge>}
        </span>
      )}
      <FailedJobRows
        failed={failedJobs}
        maxRows={fit ? fit.rows : failedJobs.shown.length}
        onDismiss={(jobId) => {
          void Promise.resolve(dismissFailedJob(jobId)).then((result) => {
            if (result && !result.ok) toast.show(noteDismissFailureToast(jobId, result.kind))
          })
        }}
        onOpenDetails={() => onOpenEnvironment('health-recovery')}
      />

      <span className="sb-spacer" />

      {lastReceipt && summary ? (
        <Chip
          className="sb-receipt"
          icon={verdict}
          data-cut-last-receipt={lastReceipt.render_id}
          data-cut-receipt-pass={lastReceipt.pass}
          data-cut-receipt-tofix={summary.toFix}
          data-cut-receipt-waived={summary.waived > 0 ? summary.waived : undefined}
          tooltip="Open Render history & checks in Review"
          onClick={() => document.dispatchEvent(new CustomEvent('cut:open-receipts'))}
        >
          {summary.text}
        </Chip>
      ) : (
        <Badge className="sb-receipt" data-cut-last-receipt="none">No renders yet</Badge>
      )}

      <span className="sb-pos" data-cut-pos>
        {selectedClipIds.length > 0 ? `${selectedClipIds.length} sel · ` : ''}
        {formatClock(playheadMs, fps, timeMode)}
      </span>
      {clipboardNotice ? <span className="sb-note" data-cut-clipboard-notice>{clipboardNotice}</span> : null}

      <span className="sb-pos sb-ops">{project ? `${opsCount} ops` : 'no project'}</span>
      <span className="sb-build" data-cut-build>{BUILD_ID}</span>
    </footer>
  )
}
