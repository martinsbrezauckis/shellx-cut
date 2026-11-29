import type { LibItem } from '../../lib/client'
import { messageWithNextStep } from '../../lib/jobFailureText'

export type TypeFilter = 'all' | 'video' | 'audio' | 'image'
export type SortKey = 'added' | 'recent' | 'name' | 'uses'
export type ViewMode = 'grid' | 'list'
export type LibraryCollection = 'all' | 'recent' | 'favorites' | 'missing'

export const SORT_KEYS: SortKey[] = ['added', 'recent', 'name', 'uses']

export const TYPE_TABS: { key: TypeFilter; label: string }[] = [
  { key: 'all', label: 'All' },
  { key: 'video', label: 'Video' },
  { key: 'audio', label: 'Audio' },
  { key: 'image', label: 'Image' },
]

export function libraryDetailItem<T extends { id: string }>(
  visible: readonly T[],
  selected: readonly T[],
  activeId: string | null,
): T | null {
  if (selected.length === 1) return selected[0]
  if (selected.length > 1) return null
  return visible.find((item) => item.id === activeId) ?? null
}

export function sortKeyFromInput(value: string, fallback: SortKey): SortKey {
  for (const option of SORT_KEYS) {
    if (option === value) return option
  }
  return fallback
}

export function shortDur(ms?: number): string {
  if (!ms || ms <= 0) return ''
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)}s`
  const m = Math.floor(ms / 60_000)
  const s = Math.round((ms % 60_000) / 1000)
  return `${m}:${String(s).padStart(2, '0')}`
}

export function posterSrc(it: LibItem): string | null {
  // media_ok:false = the resolved source is gone (computed by library.list);
  // a poster request could only 404, so callers render the kind glyph instead.
  if (it.media_ok === false) return null
  if (it.type === 'image' && it.blob) return `/api/library-blob/${it.blob}`
  return `/api/library-poster?id=${encodeURIComponent(it.id)}`
}

/** What the results area shows (DECISIONS.md S1): the items, or exactly one of the places that tell the person how to begin. */
export type ResultsPlace = 'items' | 'loading' | 'error' | 'library-empty' | 'filtered-empty' | 'favorites-empty' | 'missing-empty'

export interface ResultsPlaceInput {
  loading: boolean
  /** The list could not be read (not an action that failed: those are notes). */
  loadError: boolean
  /** Items on the page now. */
  itemCount: number
  /** Items of the whole query. */
  total: number
  /** The first list has arrived at least once. */
  hasLoaded: boolean
  collection: LibraryCollection
  /** A type, folder, tag or search is set. */
  otherFilter: boolean
}

export function resultsPlace(input: ResultsPlaceInput): ResultsPlace {
  if (input.loadError) return 'error'
  if (input.itemCount > 0) return 'items'
  if (input.loading || !input.hasLoaded) return 'loading'
  if (input.otherFilter) return 'filtered-empty'
  if (input.collection === 'favorites') return 'favorites-empty'
  if (input.collection === 'missing') return 'missing-empty'
  if (input.collection === 'recent') return 'filtered-empty'
  return input.total === 0 ? 'library-empty' : 'filtered-empty'
}

/** The filters, count, Grid/List, pager and Details pane exist while there is something to filter, or a filter to clear. */
export function showsBrowseTools(place: ResultsPlace, hasLoaded: boolean): boolean {
  return hasLoaded && place !== 'library-empty'
}

// What failed, apart from the advice that follows it; an engine next step replaces that advice.
export const COPY_FAILED_STATEMENT = 'A copy could not be stored.'
export const SOME_NOT_ADDED_STATEMENT = 'Some files could not be added.'
export const LIBRARY_WORDS = {
  empty: 'Add media to reuse it in any project.',
  emptyBrowser: 'Importing files needs the desktop app.',
  filtered: 'Nothing matches these filters.',
  favorites: 'Pin an item to see it here.',
  missing: 'No media is missing.',
  loadFailed: 'The Library could not be loaded.',
  loading: 'Loading the Library…',
  detailsNone: 'Choose an item to see its details.',
  addFiles: 'Add files…',
  clearFilters: 'Clear filters',
  tryAgain: 'Try again',
  notRecorded: 'Not recorded',
  folderTaken: 'A folder with that name already exists.',
  folderNotRemoved: 'The folder could not be removed. Try again.',
  copyFailed: `${COPY_FAILED_STATEMENT} Try again.`,
  copyStored: 'Stored a copy in the Library.',
  someNotAdded: `${SOME_NOT_ADDED_STATEMENT} Check that they are media files.`,
  relinkFailed: 'This source could not be relinked. Choose the same file again.',
} as const

export const addedFilesSentence = (count: number): string => `Added ${count} ${count === 1 ? 'file' : 'files'} to the Library.`
export const detailsSelectedSentence = (count: number): string => `${count} items selected.`
export const addedToProjectSentence = (name: string): string => `Added "${name}" to the project.`
export const notAddedToProjectStatement = (name: string): string => `${name} could not be added to the project.`
export const notAddedToProjectSentence = (name: string): string => `${notAddedToProjectStatement(name)} Try again.`
export const notPlacedSentence = (name: string): string => `${name} could not be placed on the timeline. Try again.`
export const folderRenamedSentence = (name: string): string => `Renamed folder to "${name}".`
export const folderRemovedSentence = (name: string): string => `Removed folder "${name}". Its items moved to All.`

/** "Moved 3 of 5 items to "x"." and, only when some failed, " 2 could not be moved." (the same shape for tags and remove). */
export function bulkResultSentence(done: string, count: number, ok: number, failedVerb: string): string {
  const failed = count - ok
  return `${done.replace('{ok}', String(ok)).replace('{n}', String(count))}${failed > 0 ? ` ${failed} could not be ${failedVerb}.` : ''}`
}

/** One Library operation at a time (today's single slot). `id` is the item id, 'add' for Add files, 'selection' for a bulk run. */
export type LibraryWorkKind = 'add-to-project' | 'insert' | 'portable' | 'relink' | 'add-files' | 'bulk-add' | 'bulk'
export interface LibraryWorking { id: string; what: LibraryWorkKind }

/** The busy word on the button that started the work (own work, shown as busy by the shared control). */
export const WORK_WORDS: Record<LibraryWorkKind, string> = {
  'add-to-project': 'Adding',
  insert: 'Inserting',
  portable: 'Copying',
  relink: 'Relinking',
  'add-files': 'Adding files',
  'bulk-add': 'Adding',
  bulk: 'Working',
}

export const isWorkingOn = (working: LibraryWorking | null, id: string, what: LibraryWorkKind): boolean =>
  working !== null && working.id === id && working.what === what

/** The item menu and the card strip draw the same facts: kind of source, and which actions apply. */
export function itemFacts(item: LibItem, hasProject: boolean) {
  const sourceMissing = item.media_ok === false
  const linkedOnline = !sourceMissing && !!item.src_path && !item.blob
  const linkedMissing = sourceMissing && !!item.src_path && !item.blob
  return {
    sourceMissing,
    /** Add to project and Insert at playhead are drawn only with a project open (one line above the grid says why). */
    showProjectActions: hasProject,
    /** Keep a copy: a linked source that is online. */
    showKeepCopy: linkedOnline,
    /** Relink: a linked source that is missing (the desktop rule is applied where it is drawn). */
    showRelink: linkedMissing,
  }
}

/** A refused Library action: the notice a person reads and the engine detail kept on it.
 *  With a next step from the engine the notice is the Library's statement of what failed (without
 *  its own advice), then the engine's message and step. Without one it is the full Library sentence
 *  as before. The code and message always stay in `detail`. */
export function libraryFailureNotice(
  statement: string,
  sentence: string,
  error: { code?: string | null; message?: string | null; suggested_action?: string | null } | null | undefined,
  detailFallback: string,
): { message: string; detail: string } {
  const detail = `${error?.code ?? 'failed'}: ${error?.message ?? detailFallback}`
  const message = error?.suggested_action?.trim()
    ? `${statement} ${messageWithNextStep(error, detailFallback)}`
    : sentence
  return { message, detail }
}
