// Pagination (design "Pagination"): move through pages of results (the Library). A <nav> with Previous, the
// status ("Page 2 of 9") and Next.
//
//   <Pagination page={2} pages={9} onPage={(p) => load(p)} loading={busy} detail="51-100 of 432" data-cut-library-pagination />
//
// Both buttons are the controls family's Button, so they go through the shared availability layer (no `disabled`; never a dead press):
//   - at the first page Previous, at the last page Next: still focusable, `aria-disabled`, they do nothing; the
//     status line beside them is the permanent, visible reason ("Page 1 of 9") and both buttons point to it with
//     aria-describedby, so no sentence of the component's own is needed (a reason sentence only ever comes from a
//     rule). The focus stays where the person put it when they reach the end.
//   - `availability` greys the whole pager by a rule (its sentence is the tooltip); `loading` is the pager's own
//     work: aria-busy, the spinner in the status, repeats ignored.
// The status line is a polite live region, so a page change is announced once.
// Default texts (all props): nav name "Pages", "Previous", "Next", status "Page {page} of {pages}".
// `detail` is the caller's extra words in the status (a range and a total); `buttonProps` gives the two buttons
// their `data-cut-*` hooks (today's data-cut-library-page-prev / -next).

import { ChevronLeft, ChevronRight } from 'lucide-react'
import type { ButtonHTMLAttributes, HTMLAttributes, ReactNode, Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability'
import { cx, mergeIds, Spinner, useStableId } from '../base'
import { Button } from '../controls'

export interface PaginationLabels {
  nav: string
  previous: string
  next: string
  status: (page: number, pages: number) => string
}

export const DEFAULT_PAGINATION_LABELS: PaginationLabels = {
  nav: 'Pages',
  previous: 'Previous',
  next: 'Next',
  status: (page, pages) => `Page ${page} of ${pages}`,
}

type StepProps = Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'children' | 'onClick' | 'title' | 'disabled'> & Record<`data-${string}`, string | number | boolean | undefined>

export interface PaginationProps extends Omit<HTMLAttributes<HTMLElement>, 'children'> {
  ref?: Ref<HTMLElement>
  /** The current page, counted from 1. */
  page: number
  /** The number of pages (at least 1). */
  pages: number
  onPage: (page: number) => void
  /** The pager's own work runs (a page is loading). */
  loading?: boolean
  /** A rule's answer for the whole pager. */
  availability?: ControlAnswer
  /** Extra words in the status, after the page ("51-100 of 432"). */
  detail?: ReactNode
  labels?: Partial<PaginationLabels>
  previousProps?: StepProps
  nextProps?: StepProps
  /** Attributes for the status element (today's data-cut-library-page-status). */
  statusProps?: HTMLAttributes<HTMLSpanElement> & Record<`data-${string}`, string | number | boolean | undefined>
}

/** A pager step turns the page only when it is not at an end and the pager is not loading (the one rule of its click). */
export function runPagerStep({ atEnd, busy, onPress }: { atEnd: boolean; busy: boolean; onPress: () => void }): boolean {
  if (atEnd || busy) return false
  onPress()
  return true
}

/** One step: the controls family's Button. At an end it stays focusable (`aria-disabled`) and is described by the visible status. */
function Step({ direction, label, atEnd, statusId, availability, busy, onPress, extra }: {
  direction: 'previous' | 'next'
  label: string
  atEnd: boolean
  statusId: string
  availability?: ControlAnswer
  busy: boolean
  onPress: () => void
  extra?: StepProps
}) {
  const Glyph = direction === 'previous' ? ChevronLeft : ChevronRight
  const glyph = <Glyph className="ds-icon" aria-hidden="true" focusable="false" />
  return (
    <Button
      size="sm"
      {...extra}
      availability={availability}
      icon={direction === 'previous' ? glyph : undefined}
      iconRight={direction === 'next' ? glyph : undefined}
      aria-describedby={mergeIds(extra?.['aria-describedby'], atEnd ? statusId : undefined)}
      aria-disabled={atEnd || busy ? true : undefined}
      onClick={() => { runPagerStep({ atEnd, busy, onPress }) }}
      className={cx('ds-pager__step', `ds-pager__step--${direction}`, extra?.className)}
      data-cut-part={direction}
      data-ds-pager-end={atEnd ? '' : undefined}
    >
      {label}
    </Button>
  )
}

export function Pagination({ page, pages, onPage, loading = false, availability, detail, labels, previousProps, nextProps, statusProps, className, ref, ...rest }: PaginationProps) {
  const text = { ...DEFAULT_PAGINATION_LABELS, ...labels }
  const total = Math.max(1, Math.floor(pages))
  const current = Math.min(total, Math.max(1, Math.floor(page)))
  const statusId = useStableId('ds-pager-status')
  return (
    <nav {...rest} ref={ref} className={cx('ds-pager', className)} aria-label={rest['aria-label'] ?? text.nav} aria-busy={loading || undefined}>
      <Step direction="previous" label={text.previous} atEnd={current <= 1} statusId={statusId} availability={availability} busy={loading} onPress={() => onPage(current - 1)} extra={previousProps} />
      <span {...statusProps} id={statusId} className="ds-pager__status" aria-live="polite" data-ds-pager-page={current}>
        {loading ? <Spinner size="sm" /> : null}
        <span className="ds-pager__page">{text.status(current, total)}</span>
        {detail ? <span className="ds-pager__detail">{detail}</span> : null}
      </span>
      <Step direction="next" label={text.next} atEnd={current >= total} statusId={statusId} availability={availability} busy={loading} onPress={() => onPage(current + 1)} extra={nextProps} />
    </nav>
  )
}
