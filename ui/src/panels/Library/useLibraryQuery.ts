import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { callVerb, type LibItem, type VerbArgs } from '../../lib/client'
import { LIBRARY_WORDS, type LibraryCollection, type SortKey, type TypeFilter } from './model'

export const LIBRARY_PAGE_SIZE = 100

export interface LibraryQueryOptions {
  active: boolean
  type: TypeFilter
  folder: string | null
  tag: string | null
  search: string
  sort: SortKey
  collection: LibraryCollection
  /** Bounded identity lookup used by cross-surface reveal, never a path query. */
  ids?: string[]
}

export interface LibraryQueryState {
  items: LibItem[]
  folders: string[]
  tags: string[]
  loading: boolean
  /** The person's sentence; the engine's code stays in `errorDetail` (a data attribute). */
  error: string | null
  errorDetail: string | null
  total: number
  offset: number
  limit: number
  nextOffset: number | null
  pageNumber: number
  pageCount: number
  qDebounced: string
  queryKey: string
  /** Key of the last successful server response (not stale rows from a prior view). */
  loadedQueryKey: string | null
  reload: () => void
  previousPage: () => void
  nextPage: () => void
}

/**
 * Owns the Library's bounded server query, stale-response guard, debounce, and
 * page reset semantics. Keeping this out of the controller makes pagination
 * behavior independently reviewable and prevents the workspace component from
 * growing another large state machine.
 */
export function useLibraryQuery({
  active,
  type,
  folder,
  tag,
  search,
  sort,
  collection,
  ids,
}: LibraryQueryOptions): LibraryQueryState {
  const [qDebounced, setQDebounced] = useState('')
  const [page, setPage] = useState({ key: '', offset: 0 })
  const [reloadToken, setReloadToken] = useState(0)
  const [items, setItems] = useState<LibItem[]>([])
  const [folders, setFolders] = useState<string[]>([])
  const [tags, setTags] = useState<string[]>([])
  const [total, setTotal] = useState(0)
  const [limit, setLimit] = useState(LIBRARY_PAGE_SIZE)
  const [nextOffset, setNextOffset] = useState<number | null>(null)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [errorDetail, setErrorDetail] = useState<string | null>(null)
  const [loadedQueryKey, setLoadedQueryKey] = useState<string | null>(null)
  const requestSeq = useRef(0)
  const exactIdsKey = Array.from(new Set(ids ?? [])).filter(Boolean).sort().join('\u0000')
  const exactIds = useMemo(() => exactIdsKey ? exactIdsKey.split('\u0000') : [], [exactIdsKey])

  useEffect(() => {
    const timer = setTimeout(() => setQDebounced(search.trim()), 220)
    return () => clearTimeout(timer)
  }, [search])

  const queryKey = useMemo(
    () => [
      collection,
      type,
      folder ?? '',
      tag ?? '',
      qDebounced,
      sort,
      exactIdsKey,
    ].join('\u0000'),
    [collection, type, folder, tag, qDebounced, sort, exactIdsKey],
  )
  const offset = page.key === queryKey ? page.offset : 0

  useEffect(() => {
    if (page.key !== queryKey) setPage({ key: queryKey, offset: 0 })
  }, [page.key, queryKey])

  useEffect(() => {
    if (!active) return
    const seq = ++requestSeq.current
    setLoading(true)
    setError(null)
    setErrorDetail(null)
    const args: VerbArgs['library.list'] = {
      sort,
      offset,
      limit: exactIds.length || LIBRARY_PAGE_SIZE,
    }
    if (exactIds.length) {
      // Exact reveal supersedes user filters so a registered item cannot stay
      // hidden behind an old search/folder/favorite view.
      args.ids = exactIds
    } else {
      if (type !== 'all') args.type = type
      if (folder != null) args.folder = folder
      if (tag) args.tag = tag
      if (qDebounced) args.q = qDebounced
      if (collection === 'favorites' || collection === 'missing') {
        args.collection = collection
      }
    }

    void callVerb('library.list', args).then((result) => {
      if (seq !== requestSeq.current) return
      if (!result.ok || !result.result) {
        setError(LIBRARY_WORDS.loadFailed)
        setErrorDetail(`${result.error?.code ?? 'failed'}: ${result.error?.message ?? 'library.list failed'}`)
        setLoading(false)
        return
      }
      const value = result.result
      // A removal can empty the last page. Move to the new last page and let the
      // next request populate it instead of leaving an apparently empty library.
      if (offset > 0 && value.items.length === 0 && value.total > 0) {
        const lastOffset = Math.floor((value.total - 1) / value.limit) * value.limit
        setPage({ key: queryKey, offset: lastOffset })
        return
      }
      setItems(value.items)
      setFolders(value.folders)
      setTags(value.tags ?? [])
      setTotal(value.total)
      setLimit(value.limit)
      setNextOffset(value.next_offset ?? null)
      setLoadedQueryKey(queryKey)
      setLoading(false)
      document.dispatchEvent(new CustomEvent('cut:library-changed'))
    }).catch((cause: unknown) => {
      if (seq !== requestSeq.current) return
      setError(LIBRARY_WORDS.loadFailed)
      setErrorDetail(`failed: ${cause instanceof Error ? cause.message : 'library.list failed'}`)
      setLoading(false)
    })
    return () => {
      if (requestSeq.current === seq) requestSeq.current += 1
    }
  }, [
    active,
    collection,
    exactIds,
    folder,
    offset,
    qDebounced,
    queryKey,
    reloadToken,
    sort,
    tag,
    type,
  ])

  const reload = useCallback(() => setReloadToken((value) => value + 1), [])
  const previousPage = useCallback(() => {
    setPage((current) => ({
      key: queryKey,
      offset: Math.max(0, (current.key === queryKey ? current.offset : 0) - LIBRARY_PAGE_SIZE),
    }))
  }, [queryKey])
  const nextPage = useCallback(() => {
    if (nextOffset == null) return
    setPage({ key: queryKey, offset: nextOffset })
  }, [nextOffset, queryKey])
  const pageCount = Math.max(1, Math.ceil(total / Math.max(1, limit)))
  const pageNumber = total === 0 ? 1 : Math.floor(offset / Math.max(1, limit)) + 1

  return {
    items,
    folders,
    tags,
    loading,
    error,
    errorDetail,
    total,
    offset,
    limit,
    nextOffset,
    pageNumber,
    pageCount,
    qDebounced,
    queryKey,
    loadedQueryKey,
    reload,
    previousPage,
    nextPage,
  }
}
