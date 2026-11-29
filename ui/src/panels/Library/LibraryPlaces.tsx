import { Icon } from '../../icons'
import { Button } from '../../ds/controls'
import { EmptyState, Loading } from '../../ds/feedback'
import { LIBRARY_WORDS, type ResultsPlace } from './model'

export interface LibraryPlacesProps {
  place: ResultsPlace
  /** The desktop build can choose files; the browser build says so instead of offering the button. */
  desktop: boolean
  /** Adding files runs now (the starting action's own work). */
  adding: boolean
  /** The engine's code of a failed list read, kept in a data attribute and never shown. */
  loadErrorDetail: string | null
  onBrowse: () => void
  onClearFilters: () => void
  onRetry: () => void
}

const emptyHook = { 'data-cut-library-empty': '' } as const

/**
 * What the results area shows when there is no item to draw: one sentence and, where there is one, the starting action
 * (GREYING.md section 4). Never a wall of controls over nothing. For `items` it draws nothing.
 */
export function LibraryPlaces({ place, desktop, adding, loadErrorDetail, onBrowse, onClearFilters, onRetry }: LibraryPlacesProps) {
  switch (place) {
    case 'loading':
      return <Loading label={LIBRARY_WORDS.loading} data-cut-library-loading />
    case 'error':
      return (
        <EmptyState
          {...emptyHook}
          variant="error"
          data-cut-library-error=""
          data-cut-library-error-detail={loadErrorDetail ?? undefined}
          text={LIBRARY_WORDS.loadFailed}
          action={<Button data-cut-action="library-load-retry" onClick={onRetry}>{LIBRARY_WORDS.tryAgain}</Button>}
        />
      )
    case 'library-empty':
      return (
        <EmptyState
          {...emptyHook}
          data-cut-library-empty-kind="library"
          text={desktop ? LIBRARY_WORDS.empty : LIBRARY_WORDS.emptyBrowser}
          action={desktop ? (
            <Button
              variant="cut"
              data-cut-action="library-empty-add"
              busy={adding}
              icon={<Icon name="import" size={14} />}
              onClick={onBrowse}
            >
              {adding ? 'Adding files' : LIBRARY_WORDS.addFiles}
            </Button>
          ) : undefined}
        />
      )
    case 'filtered-empty':
      return (
        <EmptyState
          {...emptyHook}
          data-cut-library-empty-kind="filtered"
          variant="no-selection"
          text={LIBRARY_WORDS.filtered}
          action={<Button data-cut-action="library-clear-filters" onClick={onClearFilters}>{LIBRARY_WORDS.clearFilters}</Button>}
        />
      )
    case 'favorites-empty':
      return <EmptyState {...emptyHook} data-cut-library-empty-kind="favorites" text={LIBRARY_WORDS.favorites} />
    case 'missing-empty':
      return <EmptyState {...emptyHook} data-cut-library-empty-kind="missing" text={LIBRARY_WORDS.missing} />
    default:
      return null
  }
}
