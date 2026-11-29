// Field shell (design 8.3 "Field shell"): the one frame around ANY input, in one
// fixed order: label, the control, help, error, then the control's reason line.
// The label is a real <label for>; help and error are linked to the control through
// aria-describedby (fieldDescribedBy gives the ids both sides use).
//
// Every input of this family wraps itself in a Field when it is given `label`,
// `help` or `errorText`; without them it draws the bare element, so a screen that
// keeps its own <label> and row layout (the Inspector) loses nothing. Field is also
// exported for compositions (a slider with its number field) that need the frame
// around something that is not one input.
//
// Variants: stacked (label above; forms, dialogs) and inline (label left, 96 px;
// inspector rows, settings). Nothing is written in English here: label, help and
// error text are the caller's.

import { CircleAlert } from 'lucide-react'
import type { HTMLAttributes, LabelHTMLAttributes, ReactNode } from 'react'
import { cx } from '../base'

export interface FieldProps extends Omit<HTMLAttributes<HTMLDivElement>, 'children'> {
  /** The visible label (a real <label for>). */
  label?: ReactNode
  /** The id of the control the label names. */
  htmlFor?: string
  /** Quiet text under the control. */
  help?: ReactNode
  /** Shown (with its icon) only while `invalid`. */
  errorText?: ReactNode
  invalid?: boolean
  /** Label on the left (96 px column) instead of above. */
  inline?: boolean
  /** More props for the <label> (the Number field's drag-to-scrub handlers). */
  labelProps?: LabelHTMLAttributes<HTMLLabelElement>
  /** The control's own inline Reason line (av.reason of useControlAvailability). */
  reason?: ReactNode
  children: ReactNode
}

/** The ids of the help and the error element of a field whose control has this id. */
export const fieldIds = (controlId: string) => ({ label: `${controlId}-label`, help: `${controlId}-help`, error: `${controlId}-error` })

/** The aria-describedby ids of the help and error that are drawn. */
export function fieldDescribedBy(controlId: string, drawn: { help?: unknown; error?: unknown }): string | undefined {
  const ids = fieldIds(controlId)
  const list = [drawn.help ? ids.help : '', drawn.error ? ids.error : ''].filter(Boolean)
  return list.length ? list.join(' ') : undefined
}

export function Field({ label, htmlFor, help, errorText, invalid, inline, reason, labelProps, className, children, ...rest }: FieldProps) {
  const ids = fieldIds(htmlFor ?? 'ds-field')
  const showError = Boolean(invalid && errorText)
  // Control, help, error, reason: one fixed order. Inline puts all four in the column right of the label.
  const body = (
    <>
      {children}
      {help ? <span id={htmlFor ? ids.help : undefined} className="ds-field__help">{help}</span> : null}
      {showError ? (
        <span id={htmlFor ? ids.error : undefined} className="ds-field__error" role="alert">
          <CircleAlert className="ds-icon ds-icon--sm" aria-hidden="true" focusable="false" />
          <span>{errorText}</span>
        </span>
      ) : null}
      {reason}
    </>
  )
  return (
    <div {...rest} className={cx('ds-field', inline && 'ds-field--inline', className)}>
      {label ? <label {...labelProps} className={cx('ds-field__label', labelProps?.className)} id={htmlFor ? ids.label : undefined} htmlFor={htmlFor}>{label}</label> : null}
      {inline ? <div className="ds-field__body">{body}</div> : body}
    </div>
  )
}
