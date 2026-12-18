// Transcript word control. Editors drag across words in running text and seek
// to one word with a click, Enter or Space. Button and Chip have fixed heights and
// truncate text. InlineWord inherits the line's type and lets the panel own the
// range, mouseup and source or timeline destination. Removed text remains in the
// source flow with the original pointer path and a separate Restore action.
import { cloneElement, type MouseEvent, type ReactElement, type ComponentProps } from 'react'
import { cx, useTooltip } from '../base'

export interface InlineWordProps {
  children: string
  label: string
  className?: string
  selected?: boolean
  active?: boolean
  pending?: boolean
  muted?: boolean
  ignored?: boolean
  filler?: boolean
  removed?: boolean
  onMouseDown: (event: MouseEvent) => void
  onMouseEnter: () => void
  onActivate: () => void
  [name: `data-${string}`]: string | number | undefined
}

export function InlineWord({
  children, label, className, selected = false, active, pending, muted, ignored, filler, removed,
  onMouseDown, onMouseEnter, onActivate, ...data
}: InlineWordProps) {
  const pointer = { onMouseDown, onMouseEnter }
  if (removed) {
    return <del {...data} {...pointer} className={cx('ds-word', 'ds-word--removed', className)}>{children} </del>
  }
  const description = [
    filler && 'Filler word.',
    muted && 'Muted. Select and choose Unmute to restore sound.',
    ignored && 'Ignored for captions and reels. Select and choose Unignore to include it.',
    pending && 'Cut pending.',
  ].filter(Boolean).join(' ')
  const button = (
    <button
      {...data} {...pointer} type="button" role="button"
      className={cx('ds-word', 'ds-focusable', 'ds-focusable--inset',
        filler && 'ds-word--filler', muted && 'ds-word--muted', ignored && 'ds-word--ignored', className)}
      aria-label={label}
      aria-description={description || undefined}
      data-cut-hint={description || undefined}
      aria-pressed={selected}
      aria-current={active ? 'time' : undefined}
      aria-busy={pending || undefined}
      onClick={event => {
        event.stopPropagation()
        // Pointer activation already ran on mouseup. Accept assistive clicks.
        if (event.detail === 0) onActivate()
      }}
      onKeyDown={event => {
        if (event.key !== 'Enter' && event.key !== ' ') return
        event.preventDefault()
        event.stopPropagation()
        onActivate()
      }}
    >{children}</button>
  )
  return <>{description ? <WordHint text={description}>{button}</WordHint> : button}{' '}</>
}

// Keep the description available before the tooltip opens, without reading it twice.
function WordHint({ text, children }: { text: string; children: ReactElement<ComponentProps<'button'>> }) {
  const tip = useTooltip({ label: text, describe: false })
  return <>{cloneElement(children, {
    ...tip.anchorProps,
    onKeyDown: event => { tip.anchorProps.onKeyDown(event); children.props.onKeyDown?.(event) },
  })}{tip.node}</>
}
