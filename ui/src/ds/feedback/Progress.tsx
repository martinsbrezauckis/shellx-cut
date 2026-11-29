// Progress and busy (design contract "Progress and busy", 8.5): that work is
// running, how far, and a way to stop it.
//
//   <Progress value={42} label="Exporting" phase="Encoding audio" onCancel={stop} />
//   <Progress label="Preparing the proxy" />          indeterminate: ALWAYS has words
//   <JobRow title="Interview.mov" phase="Waiting" tone="queued" />
//
// The spinner is `Spinner` of the base layer (it takes an icon's place in a
// button or a row). A control that started its own work shows `busy` (spinner in
// the icon place, aria-busy) through the availability hook; a REGION that waits
// shows Loading / Skeleton (Loading.tsx).
//
// Colour is a fixed meaning: running = orange, done = green, failed = red,
// queued = grey, info = blue. The meaning is also in words (phase) and in the
// percent, never in colour alone.
//
// role="progressbar" sits on the bar only (a Cancel button inside a progressbar
// would be a child of a presentational role). aria-valuenow is left out while the
// work has no known length. Reduced motion: the moving segment becomes a still,
// half-strength full bar and the words carry the state.
//
// Cancel is the greyable control of the family: `cancelAvailability` greys it with
// the rule's reason ("The export is finishing"), `cancelBusy` shows it working.

import { CircleAlert, CircleCheck, Clock } from 'lucide-react'
import type { HTMLAttributes, ReactNode, Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, Spinner, useStableId } from '../base'
import { Button } from '../controls'

export type ProgressTone = 'running' | 'done' | 'failed' | 'queued' | 'info'
export type ProgressSize = 'sm' | 'md' | 'lg'

interface ProgressCommon extends Omit<HTMLAttributes<HTMLDivElement>, 'children' | 'title'> {
  ref?: Ref<HTMLDivElement>
  tone?: ProgressTone
  /** sm 4 px (in rows), md 6 px (default), lg 8 px (dialogs). */
  size?: ProgressSize
  /** What is running, left of the bar. */
  label?: string
  /** Show the full label over multiple lines, including long paths. */
  wrapLabel?: boolean
  /** The step now ("Encoding audio"), next to the label. */
  phase?: string
  /** Only the bar (the words are elsewhere or in a row): then `label` or `phase` still names it for assistive technology. */
  bare?: boolean
  /** Draws Cancel; the words of the button. */
  onCancel?: () => void
  cancelLabel?: string
  /** Extra attributes for the Cancel button (`data-cut-*` hooks): the part `cancel`. */
  cancelProps?: Record<`data-${string}`, string | true | undefined>
  /** Greys Cancel with the rule's reason (tooltip). */
  cancelAvailability?: ControlAnswer
  /** Cancel is working (spinner, repeats ignored). */
  cancelBusy?: boolean
  /** The word after the number in the spoken value ("Encoding, 42 percent"). */
  percentWord?: string
}

/** Known length: value 0 to 100. Unknown length: no value, and words are required. */
export type ProgressProps = ProgressCommon & (
  | { value: number }
  | { value?: undefined; label: string }
  | { value?: undefined; phase: string }
)

/** A value outside 0..100 is held to the ends; anything that is not a number means "length unknown". */
export function progressPercent(value: number | undefined): number | null {
  if (typeof value !== 'number' || !Number.isFinite(value)) return null
  return Math.min(100, Math.max(0, value))
}

function CancelButton({ onCancel, label, availability, busy, extra }: { onCancel: () => void; label: string; availability?: ControlAnswer; busy?: boolean; extra?: Record<string, unknown> }) {
  return (
    <Button
      variant="quiet"
      size="sm"
      {...extra}
      availability={availability}
      busy={busy}
      onClick={onCancel}
      data-ds-progress-cancel=""
      data-cut-part="cancel"
      className="ds-progress__cancel"
    >
      {label}
    </Button>
  )
}

export function Progress({
  value, tone = 'running', size = 'md', label, phase, bare, wrapLabel, onCancel, cancelLabel = 'Cancel', cancelAvailability, cancelBusy, cancelProps,
  percentWord = 'percent', className, ...rest
}: ProgressProps) {
  const labelId = useStableId('ds-progress')
  const percent = progressPercent(value)
  const words = label ?? phase
  const spoken = percent === null ? words : `${words ? `${words}, ` : ''}${Math.round(percent)} ${percentWord}`
  return (
    <div {...rest} className={cx('ds-progress', `ds-progress--${size}`, `ds-progress--${tone}`, percent === null && 'ds-progress--indeterminate', bare && 'ds-progress--bare', wrapLabel && 'ds-progress--wrap-label', className)}>
      {bare && !onCancel ? null : (
        <div className="ds-progress__head">
          {bare ? null : (
            <span className="ds-progress__words">
              {label ? <span className="ds-progress__label" id={labelId} title={label}>{label}</span> : null}
              {phase ? <span className="ds-progress__phase" title={phase}>{phase}</span> : null}
            </span>
          )}
          {!bare && percent !== null ? <b className="ds-progress__percent">{Math.round(percent)}%</b> : null}
          {onCancel ? <CancelButton onCancel={onCancel} label={cancelLabel} availability={cancelAvailability} busy={cancelBusy} extra={cancelProps} /> : null}
        </div>
      )}
      <div
        className="ds-progress__bar"
        role="progressbar"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={percent === null ? undefined : Math.round(percent)}
        aria-valuetext={spoken}
        aria-labelledby={label && !bare ? labelId : undefined}
        aria-label={label && !bare ? undefined : words}
        aria-busy={tone === 'running' ? true : undefined}
      >
        <span className="ds-progress__fill" style={percent === null ? undefined : { width: `${percent}%` }} />
      </div>
    </div>
  )
}

const JOB_ICON: Record<ProgressTone, ReactNode> = {
  running: <Spinner size="md" />,
  done: <CircleCheck className="ds-icon ds-job__glyph ds-job__glyph--done" aria-hidden="true" focusable="false" />,
  failed: <CircleAlert className="ds-icon ds-job__glyph ds-job__glyph--failed" aria-hidden="true" focusable="false" />,
  queued: <Clock className="ds-icon ds-job__glyph" aria-hidden="true" focusable="false" />,
  info: <Spinner size="md" />,
}

export interface JobRowProps extends Omit<HTMLAttributes<HTMLDivElement>, 'title'> {
  ref?: Ref<HTMLDivElement>
  /** The job's name. */
  title: string
  phase?: string
  /** 0 to 100; absent = length unknown (the phase says what happens). */
  value?: number
  tone?: ProgressTone
  icon?: ReactNode
  onCancel?: () => void
  cancelLabel?: string
  cancelAvailability?: ControlAnswer
  cancelBusy?: boolean
  cancelProps?: Record<`data-${string}`, string | true | undefined>
  percentWord?: string
}

/** A job in a list (render queue, background tasks): icon, title, phase, bar, Cancel. */
export function JobRow({ title, phase, value, tone = 'running', icon, onCancel, cancelLabel = 'Cancel', cancelAvailability, cancelBusy, cancelProps, percentWord, className, ...rest }: JobRowProps) {
  const percent = progressPercent(value)
  return (
    <div {...rest} className={cx('ds-job', `ds-job--${tone}`, className)} data-ds-job={tone}>
      <span className="ds-job__icon">{icon ?? JOB_ICON[tone]}</span>
      <span className="ds-job__title" title={title}>{title}</span>
      {onCancel ? <CancelButton onCancel={onCancel} label={cancelLabel} availability={cancelAvailability} busy={cancelBusy} extra={cancelProps} /> : <span />}
      {phase ? <span className="ds-job__phase" title={phase}>{phase}</span> : null}
      {percent !== null ? <b className="ds-job__percent">{Math.round(percent)}%</b> : null}
      {percent !== null
        ? <Progress bare size="sm" tone={tone} value={percent} label={title} percentWord={percentWord} />
        : <Progress bare size="sm" tone={tone} label={phase ?? title} percentWord={percentWord} />}
    </div>
  )
}
