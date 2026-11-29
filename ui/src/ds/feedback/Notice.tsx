// Notice (design contract "Notice", 8.5): something the person must know, drawn in
// the place it concerns. The toast, the banner and the inline note share this one
// anatomy: a stripe, an icon, a title (what happened), the words (what it affects
// and what to do), the next step as buttons, an optional dismiss.
//
//   <Notice tone="error" title="The export stopped" actions={<Button>Try again</Button>}>
//     The folder is full. Free space on that drive, then try again.
//   </Notice>
//
// Tones: neutral (a plain note: no colour meaning), info, success, warning (the
// design's "review": needs a look, nothing is blocked), error (failed or blocked),
// running (work in progress: the spinner), live (a recording runs: red dot).
// Forms: inline (default), compact (one row), banner (full width, no radius),
// panel (stacked, for a narrow rail or panel: the buttons go under the words).
//
// An error on an ACTION is a Notice beside the button; the button never turns red
// and stays ready for a retry (state model). The words say what failed and what to
// do next; the component cannot check that, the writer must.
//
// Not interactive itself: no hover, no focus, no greyed state. Its buttons are
// normal Buttons passed in `actions` (the controls family); the dismiss is the
// controls family's IconButton.
// A top-bar note is `tone="neutral" form="compact" truncate`: it shrinks, its words
// end in an ellipsis and the full text is the tooltip; it is never hidden by the
// window width (the defect `topbar-notes-invisible-below-1700`).

import { CircleAlert, CircleCheck, Info, TriangleAlert, X } from 'lucide-react'
import type { ComponentProps, HTMLAttributes, ReactNode, Ref } from 'react'
import { cx, Spinner } from '../base'
import { IconButton } from '../controls'

export type NoticeTone = 'neutral' | 'info' | 'success' | 'warning' | 'error' | 'running' | 'live'
export type NoticeForm = 'inline' | 'compact' | 'banner' | 'panel'
/** polite = role status (default); assertive = role alert, only for a failure that appears without the person's action; off = no live role (a note that is simply there). */
export type NoticeLive = 'polite' | 'assertive' | 'off'

/** The dismiss button: `onDismiss` draws it; its name and attributes make no sense without it, so `dismissLabel` or `dismissProps` alone is a type error. */
export type NoticeDismiss =
  | { onDismiss?: undefined; dismissLabel?: undefined; dismissProps?: undefined }
  | { onDismiss: () => void; dismissLabel?: string; dismissProps?: Omit<ComponentProps<typeof IconButton>, 'label' | 'icon' | 'glyph' | 'children'> & Record<`data-${string}`, string | true | undefined> }

export type NoticeProps = NoticeBaseProps & NoticeDismiss

export interface NoticeBaseProps extends Omit<HTMLAttributes<HTMLDivElement>, 'title'> {
  ref?: Ref<HTMLDivElement>
  tone?: NoticeTone
  form?: NoticeForm
  /** What happened, short and strong. */
  title?: string
  /** Replaces the tone's icon; `false` draws none. */
  icon?: ReactNode | false
  /** The next step(s): Buttons of the controls family. */
  actions?: ReactNode
  /** One line: the words end in an ellipsis (the full text stays in the page for assistive technology and in `title`). */
  truncate?: boolean
  live?: NoticeLive
}

const TONE_ICON = {
  neutral: Info,
  info: Info,
  success: CircleCheck,
  warning: TriangleAlert,
  error: CircleAlert,
} as const

function ToneIcon({ tone }: { tone: NoticeTone }) {
  if (tone === 'running') return <Spinner size="md" />
  if (tone === 'live') return <span className="ds-notice__dot" aria-hidden="true" />
  const Glyph = TONE_ICON[tone]
  return <Glyph className="ds-icon" aria-hidden="true" focusable="false" />
}

export function Notice({
  tone = 'info', form = 'inline', title, icon, actions, onDismiss, dismissLabel = 'Dismiss message', dismissProps,
  truncate, live = 'polite', className, children, ...rest
}: NoticeProps) {
  const role = live === 'assertive' ? 'alert' : live === 'polite' ? 'status' : undefined
  return (
    <div
      role={role}
      {...rest}
      className={cx('ds-notice', `ds-notice--${tone}`, `ds-notice--${form}`, truncate && 'ds-notice--truncate', className)}
      data-ds-notice={tone}
    >
      {icon === false ? null : <span className="ds-notice__icon">{icon ?? <ToneIcon tone={tone} />}</span>}
      <div className="ds-notice__body">
        {title ? <strong className="ds-notice__title">{title}</strong> : null}
        {children ? <span className="ds-notice__text" title={truncate && typeof children === 'string' ? children : undefined}>{children}</span> : null}
      </div>
      {actions ? <div className="ds-notice__actions">{actions}</div> : null}
      {onDismiss ? (
        <IconButton
          size="xs"
          {...dismissProps}
          data-cut-part="dismiss"
          label={dismissLabel}
          icon={<X className="ds-icon ds-icon--sm" aria-hidden="true" focusable="false" />}
          className={cx('ds-notice__dismiss', dismissProps?.className)}
          onClick={onDismiss}
          data-ds-notice-dismiss=""
        />
      ) : null}
    </div>
  )
}
