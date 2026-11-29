// Failed-job rows of the status bar: one row per failed job the person has not
// dismissed, in the same pill style as the retry row. The row names what
// failed and why; "Details" opens Health and Recovery, where the full text
// stays listed after the row is dismissed. Work a kill or power cut stopped
// (`jobs.interrupted`) uses the same row with its full text.

import { Icon } from '../icons'
import { Button, IconButton } from '../ds/controls/index'
import type { FailedJobNotices } from '../lib/failedJobNotices'
import { interruptedKey } from '../lib/interruptedJobNotices'
import { usePublishedUiNotices, type UiNotice } from '../lib/uiNotices'
import { Hint } from '../components/Hint'

export interface FailedJobRowsProps {
  failed: FailedJobNotices
  /** How many notes the bar has room for whole (at least one); the rest are counted in "+N more failed", which is always shown. */
  maxRows?: number
  onDismiss: (jobId: string) => void
  onOpenDetails: () => void
}

/** The `ui.state.notices` entries for the rows shown and the "+N more failed" count. */
export function failedJobUiNotices(failed: FailedJobNotices): UiNotice[] {
  const rows: UiNotice[] = failed.shown.map((job) => ({ kind: 'failed_job', job_id: job.job_id, job_kind: job.kind }))
  return failed.hidden > 0 ? [...rows, { kind: 'failed_jobs_more', count: failed.hidden }] : rows
}

/** The newest notes that fit stay; the others join the count of failures already past the limit. */
export function fitFailedRows(failed: FailedJobNotices, maxRows: number): FailedJobNotices {
  const room = Math.max(1, maxRows)
  if (failed.shown.length <= room) return failed
  return { shown: failed.shown.slice(failed.shown.length - room), hidden: failed.hidden + failed.shown.length - room }
}

export function FailedJobRows({ failed: all, maxRows = 3, onDismiss, onOpenDetails }: FailedJobRowsProps) {
  const failed = fitFailedRows(all, maxRows)
  usePublishedUiNotices('failed-jobs', failedJobUiNotices(failed))
  return (
    <>
      {failed.shown.map((job) => (
        <Hint
          key={job.job_id}
          className="sb-job sb-job--failed"
          role="status"
          data-cut-job-failed-row={job.job_id}
          data-cut-job-failed-kind={job.kind}
          tip={`${job.title}. ${job.text}`}
        >
          <span className="sb-job-dot sb-job-dot--failed" />
          <span className="sb-job-failed-title" data-cut-job-failed-title>{job.title}</span>
          <span className="sb-job-failed-text" data-cut-job-failed-text>{job.text}</span>
          {/* An interrupted job's row holds its whole text; Health lists project jobs only. */}
          {interruptedKey(job.job_id) === null ? <Button
            variant="quiet"
            size="sm"
            data-cut-job-failed-details={job.job_id}
            tooltip={`${job.title}. ${job.text}`}
            aria-label={`Read the full message for ${job.title.toLowerCase()}`}
            onClick={onOpenDetails}
          >
            Details
          </Button> : null}
          <IconButton
            size="xs"
            icon={<Icon name="close" size={14} />}
            label={`Dismiss: ${job.title.toLowerCase()}`}
            // A row without Details has no other way to the whole text by keyboard: its dismiss button's tooltip carries it.
            {...(interruptedKey(job.job_id) === null ? {} : { tooltip: `${job.title}. ${job.text}` })}
            data-cut-job-failed-dismiss={job.job_id}
            onClick={() => onDismiss(job.job_id)}
          />
        </Hint>
      ))}
      {failed.hidden > 0 ? (
        <Button
          variant="quiet"
          size="sm"
          className="sb-job-failed-more"
          data-cut-job-failed-more={failed.hidden}
          tooltip="Open the list of failed jobs"
          onClick={onOpenDetails}
        >
          +{failed.hidden} more failed
        </Button>
      ) : null}
    </>
  )
}
