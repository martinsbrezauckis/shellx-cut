// Text field (design 8.3 "Text field") and the search field (variant `search`).
// A native <input> with the field skin. Wired as the base layer's input-like example:
// the hook gives the input readOnly while greyed (it stays focusable and copyable), the
// typing keys explain, and the reason line is drawn beside it.
//
// Without `label`, `help` or `errorText` it is the bare input (a screen that keeps its
// own <label> and row loses nothing); with one of them it sits in the Field shell.
// Sizes: sm 28 (inspector), md 32 (default), lg 40 (dialogs, command palette).
// Variants: default, mono (paths, ids), search (leading glyph, a clear button, Escape clears).
//
// THE CLEAR BUTTON is the same in every variant (dsfix1): with `onClear` and a value the field draws it at its end (same place and look as in
// the search variant), named by `clearLabel` (its accessible name and tooltip), carrying `clearProps` (the caller's stable id); a click calls
// `onClear` and puts the focus back in the field. It is never drawn while the field is greyed or read-only. A field given `onClear` always has the
// room for the button (no shift when it appears). Escape clears only in the search variant. A property that would show a control is never
// silently dropped by a variant: it is drawn or it is a type error.

import { Search, X } from 'lucide-react'
import { useEffect, useRef, type ButtonHTMLAttributes, type ChangeEvent, type FocusEvent, type InputHTMLAttributes, type KeyboardEvent, type ReactNode, type Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, mergeIds, useControlAvailability, useMergedRefs, useStableId, type ReasonNext, textTraits } from '../base'
import { IconButton } from '../controls'
import { Field, fieldDescribedBy } from './Field'
import { useProjectSessionFence } from './ProjectSessionFence'

export interface TextFieldProps extends Omit<InputHTMLAttributes<HTMLInputElement>, 'size'> {
  ref?: Ref<HTMLInputElement>
  size?: 'sm' | 'md' | 'lg'
  variant?: 'default' | 'mono' | 'search'
  /** Visible label (draws the Field shell). Without it, name the input with aria-label. */
  label?: string
  /** The text is prose (a person writes words): the system keeps its spelling and capital-letter help. Default: exact text, with no system help (textTraits.ts). */
  prose?: boolean
  help?: ReactNode
  invalid?: boolean
  errorText?: string
  /** Field shell: label on the left (96 px column). */
  inline?: boolean
  availability?: ControlAnswer
  /** Where the reason shows. Default: inline in a Field, else the tooltip. */
  reasonPlace?: 'tooltip' | 'inline'
  onNext?: ReasonNext
  /** Every variant: with a value, a clear button calls this (the field is controlled by its caller); in the search variant Escape does too. */
  onClear?: () => void
  /** The clear button's name. Default "Clear". */
  clearLabel?: string
  /** Props for the clear button (keeps a data-cut-* id). */
  clearProps?: Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'title' | 'disabled' | 'aria-label' | 'children'>
}

export function TextField({
  size = 'md', variant = 'default', label, prose, help, invalid, errorText, inline, availability, reasonPlace, onNext, onClear, clearLabel = 'Clear', clearProps,
  className, id, readOnly, onChange, onBlur, onKeyDown, ref, ...rest
}: TextFieldProps) {
  const fence = useProjectSessionFence()
  const editSession = useRef<number | null>(null)
  const stale = () => Boolean(fence && fence.current() !== (editSession.current ?? fence.rendered))
  const inputRef = useRef<HTMLInputElement | null>(null)
  const mergedRef = useMergedRefs<HTMLInputElement>(ref, inputRef)
  // Inline rows own their blur save. Blank space in a native web view may not
  // move focus. Window capture finishes the focused row before document-level
  // drawer/popover dismissal can remove it; synthetic presses do not finish it.
  useEffect(() => {
    if (!onBlur) return
    const outside = (event: PointerEvent) => {
      const input = inputRef.current
      if (event.isTrusted && input === document.activeElement && !input?.contains(event.target as Node)) input?.blur()
    }
    window.addEventListener('pointerdown', outside, true)
    return () => window.removeEventListener('pointerdown', outside, true)
  }, [onBlur])
  const generated = useStableId('ds-text')
  const inputId = id ?? generated
  const framed = Boolean(label || help || errorText)
  const search = variant === 'search'
  const av = useControlAvailability(
    { availability, reason: reasonPlace ?? (framed ? 'inline' : 'tooltip'), kind: 'text', onNext },
    {
      ...textTraits(prose),
      ...rest,
      id: inputId,
      ref: mergedRef,
      readOnly,
      type: search ? 'search' : rest.type,
      onChange: (event: ChangeEvent<HTMLInputElement>) => {
        if (editSession.current === null) editSession.current = fence?.rendered ?? null
        if (!stale()) onChange?.(event)
      },
      onBlur: (event: FocusEvent<HTMLInputElement>) => {
        const blocked = stale()
        editSession.current = null
        if (!blocked && !event.currentTarget.readOnly && !event.currentTarget.disabled) onBlur?.(event)
      },
      'aria-describedby': mergeIds(rest['aria-describedby'], fieldDescribedBy(inputId, { help, error: invalid && errorText })),
      onKeyDown: (event: KeyboardEvent<HTMLInputElement>) => {
        if (stale()) { event.preventDefault(); return }
        onKeyDown?.(event)
        if (event.key === 'Enter') editSession.current = null
        if (event.defaultPrevented) return
        if (search && event.key === 'Escape' && onClear && String(rest.value ?? '') !== '') {
          event.preventDefault()
          event.stopPropagation()
          if (!stale()) onClear()
        }
      },
    },
  )
  const input = (
    <input
      {...av.props}
      aria-invalid={invalid || undefined}
      className={cx('ds-input', `ds-input--${size}`, variant === 'mono' && 'ds-input--mono', 'ds-focusable', 'ds-greyable', 'ds-greyable--filled', className)}
    />
  )
  // The button: with a value, never while greyed or read-only. A click clears and the focus goes back to the field.
  const clearable = Boolean(onClear) && String(rest.value ?? '') !== '' && !av.greyed && !readOnly
  const clearButton = clearable ? (
    <IconButton
      size="xs" {...clearProps} label={clearLabel} data-cut-part="clear" icon={<X aria-hidden="true" focusable="false" />}
      className={cx('ds-search__clear', clearProps?.className)}
      onClick={(event) => { if (stale()) return; clearProps?.onClick?.(event); if (event.defaultPrevented) return; onClear?.(); inputRef.current?.focus({ preventScroll: true }) }}
    />
  ) : null
  const control = search ? (
    <span className="ds-search">
      <Search className="ds-icon" aria-hidden="true" focusable="false" />
      {input}
      {clearButton}
    </span>
  ) : onClear ? (
    <span className="ds-clearable">{input}{clearButton}</span>
  ) : input
  if (!framed) return <>{control}{av.reason}{av.tooltip}</>
  return (
    <Field label={label} htmlFor={inputId} help={help} errorText={errorText} invalid={invalid} inline={inline} reason={av.reason}>
      {control}
      {av.tooltip}
    </Field>
  )
}
