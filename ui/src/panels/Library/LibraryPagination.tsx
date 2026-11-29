import { Pagination } from '../../ds/containers'

export interface LibraryPaginationProps {
  offset: number
  limit: number
  total: number
  pageNumber: number
  pageCount: number
  hasNext: boolean
  loading: boolean
  onPrevious: () => void
  onNext: () => void
}

/**
 * The Library's pager on the shared Pagination: the hooks (`data-cut-library-page-*`) and the status sentence stay;
 * an end button is aria-disabled and described by the visible status (no sentence of its own).
 */
export function LibraryPagination({
  offset,
  limit,
  total,
  pageNumber,
  pageCount,
  loading,
  onPrevious,
  onNext,
}: LibraryPaginationProps) {
  const first = total === 0 ? 0 : offset + 1
  const last = Math.min(total, offset + limit)
  return (
    <Pagination
      className="lb-pagination"
      aria-label="Library pages"
      data-cut-library-pagination=""
      page={pageNumber}
      pages={pageCount}
      loading={loading}
      onPage={(page) => { if (page > pageNumber) onNext(); else onPrevious() }}
      labels={{ status: (page, pages) => `${first}–${last} of ${total} · Page ${page} of ${pages}` }}
      previousProps={{ 'data-cut-library-page-prev': '' }}
      nextProps={{ 'data-cut-library-page-next': '' }}
      statusProps={{ 'data-cut-library-page-status': '', 'aria-live': 'polite' }}
    />
  )
}
