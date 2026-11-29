// The Transcript header's "find phrase" control. With room for its whole hint it is the inline
// field; without room it is a search button that opens the same field over the header row (Escape
// or leaving it closes it, the text is kept). The room is measured, never guessed: the header's
// inner width minus the other items (the view switch, Tools, a pass note).

import { useCallback, useLayoutEffect, useRef, useState, type ButtonHTMLAttributes } from 'react'
import { IconButton } from '../../ds/controls'
import { TextField } from '../../ds/inputs'
import { Icon } from '../../icons'
import { searchIsInline, searchRoomPx } from './transcriptSearchRoom'

interface TranscriptSearchFieldProps {
  query: string
  note: string | null
  onQueryChange: (value: string) => void
  onSearch: () => void
}

export function TranscriptSearchField({ query, note, onQueryChange, onSearch }: TranscriptSearchFieldProps) {
  const slot = useRef<HTMLSpanElement>(null)
  const button = useRef<HTMLButtonElement>(null)
  const over = useRef<HTMLSpanElement>(null)
  const [inline, setInline] = useState(true)
  const [open, setOpen] = useState(false)

  const measure = useCallback(() => {
    const own = slot.current
    const header = own?.parentElement
    if (!own || !header) return
    const style = getComputedStyle(header)
    const gap = parseFloat(style.columnGap) || 0
    const inner = header.clientWidth - (parseFloat(style.paddingLeft) || 0) - (parseFloat(style.paddingRight) || 0)
    const others = Array.from(header.children).filter((child) => child !== own && !child.classList.contains('tx__header-spacer'))
    const room = searchRoomPx(inner, others.map((child) => (child as HTMLElement).offsetWidth), gap, header.children.length)
    setInline(searchIsInline(room))
  }, [])

  useLayoutEffect(() => {
    measure()
    const header = slot.current?.parentElement
    if (!header || typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver(measure)
    observer.observe(header)
    return () => observer.disconnect()
  }, [measure])

  const field = (
    <TextField
      size="sm"
      variant="search"
      className="tx__search-input"
      data-cut-transcript-search
      aria-label="Find phrase"
      placeholder="find phrase…"
      value={query}
      autoFocus={!inline}
      onChange={(e) => onQueryChange(e.target.value)}
      onKeyDown={(e) => { if (e.key === 'Enter') onSearch() }}
      onClear={() => { onQueryChange(''); over.current?.querySelector('input')?.focus() }}
      clearLabel="Clear search"
      clearProps={{ 'data-cut-action': 'transcript-search-clear' } as ButtonHTMLAttributes<HTMLButtonElement>}
    />
  )
  const noteText = note && <span className="tx__search-note" data-cut-search-note>{note}</span>
  const close = () => { setOpen(false); button.current?.focus() }

  if (inline) return <span className="tx__search" ref={slot}>{field}{noteText}</span>
  return (
    <span className="tx__search tx__search--collapsed" ref={slot}>
      <IconButton
        ref={button}
        size="sm"
        label="Find phrase"
        icon={<Icon name="search" />}
        pressed={query !== ''}
        data-cut-action="transcript-search-open"
        onClick={() => setOpen(true)}
      />
      {open && (
        <span
          ref={over}
          className="tx__search-over"
          data-cut-transcript-search-over
          onBlur={(e) => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOpen(false) }}
          onKeyDown={(e) => { if (e.key === 'Escape' && !e.defaultPrevented) { e.stopPropagation(); close() } }}
        >
          {field}{noteText}
        </span>
      )}
    </span>
  )
}
