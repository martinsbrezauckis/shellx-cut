// Textarea (design 8.3 "Textarea"): multi-line text (prompts, notes, captions).
// Same skin as the text field. Sizes: md (min 72 px, vertical resize) and chat (one row
// that grows with its text up to six rows: the composer). A character count appears when
// `maxLength` is set and `value` is given. Enter is a newline; Ctrl or Cmd + Enter calls
// `onSubmitKey` (the composer's send).

import { useLayoutEffect, useRef, type KeyboardEvent, type ReactNode, type Ref, type TextareaHTMLAttributes } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, mergeIds, useControlAvailability, useMergedRefs, useStableId, type ReasonNext, textTraits } from '../base'
import { Field, fieldDescribedBy } from './Field'

export const CHAT_MAX_ROWS = 6

export interface TextAreaProps extends TextareaHTMLAttributes<HTMLTextAreaElement> {
  ref?: Ref<HTMLTextAreaElement>
  size?: 'md' | 'chat'
  label?: string
  /** The text is prose (prompts, notes, captions): the system keeps its spelling and capital-letter help. Default: exact text (textTraits.ts). */
  prose?: boolean
  help?: ReactNode
  invalid?: boolean
  errorText?: string
  inline?: boolean
  availability?: ControlAnswer
  reasonPlace?: 'tooltip' | 'inline'
  onNext?: ReasonNext
  /** Ctrl or Cmd + Enter (composer contexts). */
  onSubmitKey?: () => void
}

export function TextArea({
  size = 'md', label, prose, help, invalid, errorText, inline, availability, reasonPlace, onNext, onSubmitKey, className, id, ref, onKeyDown, ...rest
}: TextAreaProps) {
  const generated = useStableId('ds-textarea')
  const areaId = id ?? generated
  const framed = Boolean(label || help || errorText)
  const element = useRef<HTMLTextAreaElement | null>(null)
  const merged = useMergedRefs<HTMLTextAreaElement>(ref, element)
  const av = useControlAvailability(
    { availability, reason: reasonPlace ?? (framed ? 'inline' : 'tooltip'), kind: 'text', onNext },
    {
      ...textTraits(prose),
      ...rest,
      id: areaId,
      ref: merged,
      rows: size === 'chat' ? rest.rows ?? 1 : rest.rows,
      'aria-describedby': mergeIds(rest['aria-describedby'], fieldDescribedBy(areaId, { help, error: invalid && errorText })),
      onKeyDown: (event: KeyboardEvent<HTMLTextAreaElement>) => {
        onKeyDown?.(event)
        if (event.defaultPrevented) return
        if (onSubmitKey && event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
          event.preventDefault()
          onSubmitKey()
        }
      },
    },
  )
  // The chat size grows with its text, up to CHAT_MAX_ROWS rows.
  const text = typeof rest.value === 'string' ? rest.value : undefined
  useLayoutEffect(() => {
    const area = element.current
    if (size !== 'chat' || !area) return
    area.style.height = 'auto'
    const line = Number.parseFloat(getComputedStyle(area).lineHeight)
    const chrome = area.offsetHeight - area.clientHeight
    const cap = Number.isFinite(line) ? line * CHAT_MAX_ROWS + chrome + Number.parseFloat(getComputedStyle(area).paddingTop) * 2 : Number.POSITIVE_INFINITY
    area.style.height = `${Math.min(area.scrollHeight + chrome, cap)}px`
  }, [size, text])
  const count = typeof rest.maxLength === 'number' && text !== undefined
    ? <span className="ds-textarea__count" aria-hidden="true">{text.length} / {rest.maxLength}</span>
    : null
  const control = (
    <>
      <textarea
        {...av.props}
        aria-invalid={invalid || undefined}
        className={cx('ds-textarea', size === 'chat' && 'ds-textarea--chat', 'ds-focusable', 'ds-greyable', 'ds-greyable--filled', className)}
      />
      {count}
    </>
  )
  if (!framed) return <>{control}{av.reason}{av.tooltip}</>
  return (
    <Field label={label} htmlFor={areaId} help={help} errorText={errorText} invalid={invalid} inline={inline} reason={av.reason}>
      {control}
      {av.tooltip}
    </Field>
  )
}
