import { displayPath } from '../base/pathText'
// Path field (design 8.3 "Path field"): shows a file or folder and lets the person
// choose another with the system's picker. Read-only mono text (copyable, the full
// path is its tooltip) plus a "Choose" button. The component never opens a system
// dialog itself (the shared layer does not know the app's native routes): the site
// passes `onChoose`, which opens the picker and returns the chosen path (or nothing
// when the person cancelled). While the picker is open the button is busy.
//
// When the picker cannot be used (the browser build, a running job) the site passes
// `availability`: the button is greyed and says why (GREYING.md); the shown path stays.
// An empty value shows `placeholder` (what is expected, the site's words).

import { FolderOpen } from 'lucide-react'
import { useCallback, useRef, useState, type ButtonHTMLAttributes, type InputHTMLAttributes, type ReactNode, type Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, mergeIds, useStableId, type ReasonNext, textTraits } from '../base'
import { Button } from '../controls'
import { Field, fieldDescribedBy } from './Field'

export interface PathFieldProps extends Omit<InputHTMLAttributes<HTMLInputElement>, 'value' | 'onChange' | 'size' | 'type' | 'readOnly' | 'children'> {
  ref?: Ref<HTMLInputElement>
  /** The current path; empty shows the placeholder. */
  value: string
  /** Opens the system picker; returns the chosen path, or nothing when cancelled. */
  onChoose: () => Promise<string | null | undefined | void> | string | null | undefined | void
  /** Called with the path `onChoose` returned. */
  onChange?: (path: string) => void
  /** Show this instead of the whole path (the folder's name); the full path stays the tooltip. */
  displayValue?: string
  /** The button's text. Default "Choose…". */
  chooseLabel?: string
  /** What the button's accessible name adds, e.g. "Choose output folder" (default: the label or chooseLabel). */
  chooseAriaLabel?: string
  size?: 'sm' | 'md'
  label?: string
  help?: ReactNode
  invalid?: boolean
  errorText?: string
  inline?: boolean
  /** The picker cannot be used now: the button is greyed with the reason. */
  availability?: ControlAnswer
  reasonPlace?: 'tooltip' | 'inline'
  onNext?: ReasonNext
  /** Props for the Choose button (keeps a data-cut-* id). */
  chooseProps?: ButtonHTMLAttributes<HTMLButtonElement>
}

export function PathField({
  ref, value, onChoose, onChange, displayValue, chooseLabel = 'Choose…', chooseAriaLabel, size = 'md', label, help, invalid, errorText, inline,
  availability, reasonPlace, onNext, chooseProps, className, id, ...rest
}: PathFieldProps) {
  const generated = useStableId('ds-path')
  const inputId = id ?? generated
  const framed = Boolean(label || help || errorText)
  const [busy, setBusy] = useState(false)
  const running = useRef(false)
  const choose = useCallback(async () => {
    if (running.current) return
    running.current = true
    setBusy(true)
    try {
      const chosen = await onChoose()
      if (typeof chosen === 'string' && chosen !== '') onChange?.(chosen)
    } finally {
      running.current = false
      setBusy(false)
    }
  }, [onChoose, onChange])
  const shown = displayPath(displayValue ?? value)
  const control = (
    <span className={cx('ds-path', `ds-path--${size}`, className)}>
      <input
        {...textTraits()}
        {...rest}
        ref={ref}
        id={inputId}
        type="text"
        readOnly
        aria-readonly="true"
        value={shown}
        title={value ? displayPath(value) : undefined}
        aria-invalid={invalid || undefined}
        aria-describedby={mergeIds(rest['aria-describedby'], fieldDescribedBy(inputId, { help, error: invalid && errorText }))}
        className={cx('ds-input', `ds-input--${size}`, 'ds-input--mono', 'ds-path__text', 'ds-focusable')}
      />
      <Button
        size={size === 'sm' ? 'sm' : 'md'}
        icon={<FolderOpen aria-hidden="true" focusable="false" />}
        {...chooseProps}
        data-cut-part="browse"
        aria-label={chooseAriaLabel}
        availability={availability}
        busy={busy}
        reasonPlace={reasonPlace ?? (framed ? 'inline' : 'tooltip')}
        onNext={onNext}
        className="ds-path__choose"
        onClick={() => { void choose() }}
      >
        {chooseLabel}
      </Button>
    </span>
  )
  if (!framed) return <>{control}</>
  return (
    <Field label={label} htmlFor={inputId} help={help} errorText={errorText} invalid={invalid} inline={inline} reason={undefined}>
      {control}
    </Field>
  )
}
