// Dedicated, server-paged cross-project media workspace. Mounted by LibraryWorkspace.

import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { callVerb, type CutError, type LibItem, type Project } from '../../lib/client'
import { libraryIdFromAssetHash } from '../../lib/mediaPath'
import type { SourceNavigationState } from '../../app/useSourceNavigationController'
import { Availability, AvailabilityGroup, availabilitySentence, greyAnswer, useAvailability } from '../../lib/availability'
import { pickMedia } from '../../lib/tauri'
import LibraryBrowseControl from './LibraryBrowseControl'
import { Icon } from '../../icons'
import { Button, Checkbox, IconButton } from '../../ds/controls'
import { Notice } from '../../ds/feedback'
import { publishUserActionMessage } from '../../lib/userActionFeedback'
import { LibraryBulkBar } from './LibraryBulkBar'
import { LibraryCard } from './LibraryCard'
import { LibraryCollections } from './LibraryCollections'
import LibraryContextMenuLayer, { type LibraryCardMenuState, type LibraryContextMenuController, type LibraryFolderMenuState } from './LibraryContextMenuLayer'
import { LibraryDetails } from './LibraryDetails'
import { LibraryFilters } from './LibraryFilters'
import { LibraryFolders } from './LibraryFolders'
import { LibraryPagination } from './LibraryPagination'
import { LibraryPlaces } from './LibraryPlaces'
import { LibraryRow } from './LibraryRow'
import { insertLibraryItemAtPlayhead } from './libraryPlacement'
import {
  addedFilesSentence, addedToProjectSentence, COPY_FAILED_STATEMENT, notAddedToProjectStatement, SOME_NOT_ADDED_STATEMENT, folderRemovedSentence, folderRenamedSentence,
  libraryDetailItem, libraryFailureNotice, LIBRARY_WORDS, notAddedToProjectSentence, resultsPlace, showsBrowseTools,
  type LibraryCollection, type LibraryWorking, type SortKey, type TypeFilter, type ViewMode,
} from './model'
import { useLibraryQuery } from './useLibraryQuery'
import { useLibraryKeyboardNavigation } from './useLibraryKeyboardNavigation'
import { useLibraryBulkActions } from './useLibraryBulkActions'
import { useLibraryRelink } from './useLibraryRelink'
import { useLibrarySourceReveal } from './useLibrarySourceReveal'
import { LibraryRemoveQuestion, returnFocus } from '../Review/restoreQuestions'
import { removeCancelFocusTargets, type RemoveAskedFrom } from './removeFocus'
import { askRestore, cancelRestore, confirmRestore, type PendingRestore } from '../Review/restoreConfirmModel'
import './library.css'
import { Hint } from '../../components/Hint'
export interface LibraryPanelProps {
  /** Current project, used to mark media already attached to this edit. */
  project: Project | null
  /** Called after add_to_project so the App refreshes the timeline/assets. */
  onAddedToProject: () => void
  /** True while the Library surface is active (drives a refresh on activation). */
  active: boolean
  /** Live editor playhead used by the workspace's explicit Insert action. */
  playheadMs?: number
  sourceNavigation?: SourceNavigationState | null
}

export default function LibraryPanel({ project, onAddedToProject, active, playheadMs = 0, sourceNavigation }: LibraryPanelProps) {
  const browseAvailability = useAvailability('shell.desktop')
  const hasProject = !!project
  const [actionErr, setActionErr] = useState<string | null>(null)
  const [actionErrDetail, setActionErrDetail] = useState<string | null>(null)
  // One Library operation at a time (today's single slot). The control that started it shows its own busy word; every
  // other action stays ready and a click while the slot is taken is refused after the click with a neutral notice.
  const [working, setWorking] = useState<LibraryWorking | null>(null)
  // A failure is shown in the person's words; the engine's code stays in a data attribute.
  const setErr = useCallback((message: string | null, detail?: string) => {
    setActionErr(message)
    setActionErrDetail(message ? detail ?? null : null)
  }, [])

  // Filters — ALL pushed to library.list server-side (scales past load-all-then-filter).
  const [type, setType] = useState<TypeFilter>('all')
  const [folder, setFolder] = useState<string | null>(null) // null = all folders
  const [tagFilter, setTagFilter] = useState<string | null>(null) // null = no tag filter
  const [q, setQ] = useState('')
  const [sort, setSort] = useState<SortKey>('added')
  const [collection, setCollection] = useState<LibraryCollection>('all')
  const revealedLibraryId = sourceNavigation?.destination === 'library' ? libraryIdFromAssetHash(project?.assets[sourceNavigation.assetId]?.hash) : null
  const {
    items,
    folders,
    tags: collectionTags,
    loading,
    error: queryError,
    total,
    offset,
    limit,
    nextOffset,
    pageNumber,
    pageCount,
    qDebounced,
    queryKey,
    loadedQueryKey,
    errorDetail: queryErrorDetail,
    reload: reloadQuery,
    previousPage,
    nextPage,
  } = useLibraryQuery({
    active,
    type,
    folder,
    tag: tagFilter,
    search: q,
    sort,
    collection,
    ids: revealedLibraryId ? [revealedLibraryId] : undefined,
  })
  const visibleItems = items
  const itemIds = useMemo(() => visibleItems.map((item) => item.id), [visibleItems])
  const keyboardNavigation = useLibraryKeyboardNavigation(itemIds)
  const err = actionErr

  useEffect(() => {
    setErr(null)
  }, [queryKey, setErr])

  // A reload keeps a failure the action just reported (the filter change above is what clears it); an action clears it when it starts.
  const reload = reloadQuery

  // Density + multi-select.
  const [view, setView] = useState<ViewMode>('list')
  const [selected, setSelected] = useState<Set<string>>(new Set())
  const [anchorId, setAnchorId] = useState<string | null>(null) // shift-range pivot

  // Posters that failed to render (non-media / no audio stream) → fall back to a glyph
  // instead of re-requesting forever.
  const [posterFail, setPosterFail] = useState<Set<string>>(new Set())
  useEffect(() => {
    setPosterFail(new Set())
  }, [items])

  // Add-by-path + new-folder + per-card / bulk tag editing.
  const [addCopy, setAddCopy] = useState(false)
  const [newFolder, setNewFolder] = useState('')
  const [tagging, setTagging] = useState<string | null>(null) // item id being tag-edited
  const [tagDraft, setTagDraft] = useState('')
  const [bulkTagOpen, setBulkTagOpen] = useState(false)
  const [bulkTagDraft, setBulkTagDraft] = useState('')

  // Folder rename / context menu + a per-card context menu.
  const [folderMenu, setFolderMenu] = useState<LibraryFolderMenuState | null>(null)
  const [renaming, setRenaming] = useState<string | null>(null) // folder name being renamed
  const [renameDraft, setRenameDraft] = useState('')
  const [cardMenu, setCardMenu] = useState<LibraryCardMenuState | null>(null)

  // A "done" note and a hint are toasts (the app shell's one host); a failure the person must act on stays drawn below.
  const showNote = useCallback((text: string, tone: 'success' | 'neutral') => {
    publishUserActionMessage(text, { source: 'library', tone: tone === 'success' ? 'success' : 'info' })
  }, [])
  const flash = useCallback((msg: string) => showNote(msg, 'success'), [showNote])
  // A click while another operation runs: said after the click, as a neutral notice (never a silent dead click).
  const refuseBusy = useCallback(() => {
    const answer = greyAnswer({ 'operation.running': true })
    if (answer.state !== 'ready') showNote(answer.reason, 'neutral')
  }, [showNote])

  useLibrarySourceReveal({ sourceNavigation, revealedLibraryId, loading, queryError, loadedQueryKey, queryKey, visibleItems, flash, setType, setFolder, setTagFilter, setQ, setSort, setCollection, setSelected, setAnchorId })

  const selectionFilterKey = `${queryKey}\u0000${offset}`
  const previousSelectionFilterKey = useRef(selectionFilterKey)
  const selectionClearedByFilter = useRef(false)

  useEffect(() => {
    if (previousSelectionFilterKey.current === selectionFilterKey) return
    previousSelectionFilterKey.current = selectionFilterKey
    if (selected.size === 0) return
    selectionClearedByFilter.current = true
    setSelected(new Set())
    setAnchorId(null)
    flash('Selection cleared because filters changed.')
  }, [selectionFilterKey, selected.size, flash])

  // ---- mutations (each reloads to stay truthful) ----
  // Browse for media with the native OS picker, without requiring path typing. Adds each
  // chosen file to the GLOBAL library; addCopy stores a managed blob copy.
  const browseAdd = useCallback(async () => {
    if (working) { refuseBusy(); return }
    if (browseAvailability.state === 'absent') {
      setErr(availabilitySentence('shell.desktop'))
      return
    }
    const paths = await pickMedia()
    if (!paths.length) return
    setWorking({ id: 'add', what: 'add-files' })
    setErr(null)
    let added = 0
    let firstErr: CutError | undefined
    let failed = false
    for (const path of paths) {
      const r = await callVerb('library.add', { path, copy: addCopy, source: 'user' })
      if (r.ok) added++
      else if (!failed) { failed = true; firstErr = r.error }
    }
    setWorking(null)
    if (added > 0) {
      flash(addedFilesSentence(added))
      void reload()
    }
    if (failed) {
      const n = libraryFailureNotice(SOME_NOT_ADDED_STATEMENT, LIBRARY_WORDS.someNotAdded, firstErr, 'could not add (is it a media file?)')
      setErr(n.message, n.detail)
    }
  }, [addCopy, browseAvailability.state, working, reload, refuseBusy, flash, setErr])

  const toggleFavorite = useCallback(
    async (it: LibItem) => {
      await callVerb('library.favorite', { id: it.id, on: !it.favorite })
      void reload()
    },
    [reload],
  )

  const makePortable = useCallback(
    async (it: LibItem) => {
      if (!it.src_path) return
      if (working) { refuseBusy(); return }
      setErr(null)
      setWorking({ id: it.id, what: 'portable' })
      const r = await callVerb('library.add', { path: it.src_path, copy: true, source: it.source })
      setWorking(null)
      if (r.ok) flash(LIBRARY_WORDS.copyStored)
      else {
        const n = libraryFailureNotice(COPY_FAILED_STATEMENT, LIBRARY_WORDS.copyFailed, r.error, 'could not store a copy')
        setErr(n.message, n.detail)
      }
      void reload()
    },
    [working, reload, refuseBusy, flash, setErr],
  )

  const relinkMissing = useLibraryRelink({
    working,
    setWorking,
    refuseBusy,
    setError: setErr,
    flash,
    reload,
  })

  const moveTo = useCallback(
    async (it: LibItem, dest: string) => {
      await callVerb('library.move', { id: it.id, folder: dest })
      void reload()
    },
    [reload],
  )

  const remove = useCallback(
    async (it: LibItem) => {
      await callVerb('library.remove', { id: it.id })
      setSelected((s) => { const n = new Set(s); n.delete(it.id); return n })
      void reload()
    },
    [reload],
  )

  // A single Remove (card strip, row, item menu) asks first; the bulk bar has its own question. Only Remove runs `remove`.
  const [pendingRemove, setPendingRemove] = useState<PendingRestore<LibItem>>(null)
  // What opened the question decides where focus returns after Cancel (removeFocus.ts).
  const removeAskedFrom = useRef<RemoveAskedFrom>('strip')
  const askRemove = useCallback((it: LibItem, from: RemoveAskedFrom = 'strip') => {
    removeAskedFrom.current = from
    setPendingRemove(askRestore(it))
  }, [])
  // The bulk bar's Remove asks with the same dialog, in the words of the count; Cancel keeps the selection.
  const [pendingBulk, setPendingBulk] = useState<PendingRestore<number>>(null)
  const answerRemove = (yes: boolean) => {
    if (pendingBulk !== null) {
      setPendingBulk(yes ? confirmRestore(pendingBulk, () => void bulkRemove()) : cancelRestore())
      returnFocus(yes ? ['[data-cut-library-card]', '[data-cut-panel="library"]'] : ['[data-cut-library-bulk-remove]', '[data-cut-library-card]'])
      return
    }
    const item = pendingRemove
    setPendingRemove(yes ? confirmRestore(pendingRemove, (it) => void remove(it)) : cancelRestore())
    returnFocus(yes ? ['[data-cut-library-card]', '[data-cut-panel="library"]'] : removeCancelFocusTargets(item?.id ?? '', removeAskedFrom.current))
  }

  const saveTags = useCallback(
    async (it: LibItem, draftOverride?: string) => {
      const rawDraft = draftOverride ?? tagDraft
      const tags = rawDraft.split(',').map((t) => t.trim()).filter(Boolean)
      await callVerb('library.tag', { id: it.id, tags })
      setTagging(null)
      void reload()
    },
    [tagDraft, reload],
  )

  const addFolder = useCallback(async () => {
    const name = newFolder.trim()
    if (!name) return
    await callVerb('library.folder_add', { name })
    setNewFolder('')
    void reload()
  }, [newFolder, reload])

  // Commit a folder RENAME → library.folder_rename {old, new}. Re-points every item
  // filed under it (engine-side). No-op on an empty/unchanged name; keeps the active
  // filter pointing at the renamed folder so the view doesn't jump.
  const commitRename = useCallback(async (oldName: string) => {
    const next = renameDraft.trim()
    setRenaming(null)
    if (!next || next === oldName) return
    const r = await callVerb('library.folder_rename', { old: oldName, new: next })
    if (r.ok && (r.result as { renamed?: boolean } | undefined)?.renamed) {
      if (folder === oldName) setFolder(next) // follow the rename
      flash(folderRenamedSentence(next))
    } else {
      setErr(LIBRARY_WORDS.folderTaken)
    }
    void reload()
  }, [renameDraft, folder, reload, flash, setErr])

  // Begin renaming a folder (shared by the visible pencil AND the right-click menu).
  const startRename = useCallback((name: string) => {
    setRenameDraft(name)
    setRenaming(name)
    setFolderMenu(null)
  }, [])

  // Remove a folder → library.folder_remove {name}. Its items are un-foldered (moved
  // to root, NOT deleted). Drop the filter back to "All" if it pointed here.
  const removeFolder = useCallback(async (name: string) => {
    const r = await callVerb('library.folder_remove', { name })
    if (r.ok && (r.result as { removed?: boolean } | undefined)?.removed) {
      if (folder === name) setFolder(null)
      flash(folderRemovedSentence(name))
    } else {
      setErr(LIBRARY_WORDS.folderNotRemoved)
    }
    void reload()
  }, [folder, reload, flash, setErr])

  const addToProject = useCallback(
    async (it: LibItem) => {
      if (!hasProject) return
      if (working) { refuseBusy(); return }
      setErr(null)
      setWorking({ id: it.id, what: 'add-to-project' })
      const r = await callVerb('library.add_to_project', { id: it.id })
      setWorking(null)
      if (r.ok) {
        flash(addedToProjectSentence(it.name))
        onAddedToProject()
      } else {
        const n = libraryFailureNotice(notAddedToProjectStatement(it.name), notAddedToProjectSentence(it.name), r.error, 'could not add to project')
        setErr(n.message, n.detail)
      }
      void reload()
    },
    [hasProject, working, onAddedToProject, reload, refuseBusy, flash, setErr],
  )

  const insertAtPlayhead = useCallback(
    async (it: LibItem) => {
      if (!hasProject) return
      if (working) { refuseBusy(); return }
      setWorking({ id: it.id, what: 'insert' })
      setErr(null)
      const placement = await insertLibraryItemAtPlayhead({ item: it, project, playheadMs })
      setWorking(null)
      if (placement.ok) {
        flash(placement.message)
      } else {
        setErr(placement.message, placement.detail)
      }
      if (placement.projectChanged) onAddedToProject()
      void reload()
    },
    [working, hasProject, onAddedToProject, playheadMs, project, reload, refuseBusy, flash, setErr],
  )

  // Close any open context menu on Escape (a full-screen backdrop handles click-away).
  useEffect(() => {
    if (!folderMenu && !cardMenu) return
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') { setFolderMenu(null); setCardMenu(null) } }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [folderMenu, cardMenu])

  // ---- multi-select ----
  const selCount = selected.size
  // Toggle one item; shift+click selects the contiguous range from the anchor to the
  // clicked item in the CURRENT (server-ordered) list — the standard file-manager gesture.
  const toggleSelect = useCallback(
    (id: string, shift: boolean) => {
      setSelected((prev) => {
        const next = new Set(prev)
        if (shift && anchorId) {
          const order = visibleItems.map((it) => it.id)
          const a = order.indexOf(anchorId)
          const b = order.indexOf(id)
          if (a >= 0 && b >= 0) {
            const [lo, hi] = a < b ? [a, b] : [b, a]
            for (let i = lo; i <= hi; i++) next.add(order[i])
            return next
          }
        }
        if (next.has(id)) next.delete(id)
        else next.add(id)
        return next
      })
      setAnchorId(id)
    },
    [anchorId, visibleItems],
  )
  const clearSelection = useCallback(() => { setSelected(new Set()); setAnchorId(null) }, [])
  // Keep selection truthful if an item disappears after an external library change.
  useEffect(() => {
    if (selectionClearedByFilter.current) {
      selectionClearedByFilter.current = false
      return
    }
    setSelected((prev) => {
      if (prev.size === 0) return prev
      const present = new Set(items.map((it) => it.id))
      const next = new Set([...prev].filter((id) => present.has(id)))
      return next.size === prev.size ? prev : next
    })
  }, [items])

  const selectedItems = useMemo(
    () => visibleItems.filter((it) => selected.has(it.id)),
    [selected, visibleItems],
  )

  const { bulkMove, bulkAddTags, bulkAddToProject, bulkRemove } = useLibraryBulkActions({
    selectedItems, pendingBulk, setPendingBulk, hasProject, working, setWorking, bulkTagDraft, setBulkTagOpen, setBulkTagDraft, clearSelection, reload, flash, setErr, refuseBusy, onAddedToProject,
  })

  const markPosterFail = useCallback((id: string) => {
    setPosterFail((s) => { if (s.has(id)) return s; const n = new Set(s); n.add(id); return n })
  }, [])

  const openTagEditor = useCallback((it: LibItem) => {
    setTagging(it.id)
    setTagDraft(it.tags.join(', '))
  }, [])

  const cancelTagEditor = useCallback(() => setTagging(null), [])

  const toggleTagFilter = useCallback((tag: string) => {
    if (collection === 'recent') setSort('added')
    setCollection('all')
    setTagFilter((cur) => (cur === tag ? null : tag))
  }, [collection])

  const openCardMenu = useCallback((x: number, y: number, id: string) => {
    setCardMenu({ x, y, id })
  }, [])

  const otherFilter = type !== 'all' || folder != null || tagFilter != null || qDebounced.trim() !== ''
  const anyFilter = collection !== 'all' || otherFilter
  const hasLoaded = loadedQueryKey !== null
  const place = resultsPlace({ loading, loadError: queryError !== null, itemCount: visibleItems.length, total, hasLoaded, collection, otherFilter })
  // The filters, count, Grid/List, pager and Details pane exist while there is an item to work on or a filter to clear.
  const tools = showsBrowseTools(place, hasLoaded)
  const desktop = browseAvailability.state !== 'absent'
  // In the browser build the empty Library says "Importing files needs the desktop app." once, in its empty state.
  const showAddBar = desktop || tools
  const clearFilters = useCallback(() => {
    if (collection === 'recent') setSort('added')
    setType('all'); setFolder(null); setTagFilter(null); setQ(''); setCollection('all')
  }, [collection])
  const projectLibraryIds = useMemo(() => new Set(Object.values(project?.assets ?? {})
    .map((asset) => libraryIdFromAssetHash(asset.hash))
    .filter((id): id is string => !!id)), [project])
  const cardMenuItem = cardMenu ? (visibleItems.find((it) => it.id === cardMenu.id) ?? null) : null
  const detailItem = libraryDetailItem(visibleItems, selectedItems, keyboardNavigation.activeId)
  const contextMenuController: LibraryContextMenuController = {
    hasProject, canRelink: desktop, folders, onStartRename: startRename,
    onCloseFolderMenu: () => setFolderMenu(null), onCloseCardMenu: () => setCardMenu(null),
    onRemoveFolder: removeFolder, onAddToProject: addToProject, onInsertAtPlayhead: insertAtPlayhead,
    onMoveTo: moveTo, onToggleFavorite: toggleFavorite, onEditTags: openTagEditor,
    onRelink: relinkMissing, onMakePortable: makePortable, onRemove: (it) => askRemove(it, 'menu'),
  }
  const itemProps = (it: LibItem) => ({
    item: it,
    inProject: projectLibraryIds.has(it.id),
    selected: selected.has(it.id),
    failedPoster: posterFail.has(it.id),
    hasProject,
    working,
    folders,
    tagDraft,
    activeTagFilter: tagFilter,
    editingTags: tagging === it.id,
    keyboardTabIndex: keyboardNavigation.tabIndexFor(it.id),
    onOpenMenu: openCardMenu,
    onKeyboardFocus: keyboardNavigation.onItemFocus,
    onKeyboardKeyDown: keyboardNavigation.onItemKeyDown,
    onPosterFail: markPosterFail,
    onToggleSelect: toggleSelect,
    onToggleFavorite: toggleFavorite,
    onAddToProject: addToProject,
    onInsertAtPlayhead: insertAtPlayhead,
    onMoveTo: moveTo,
    onEditTags: openTagEditor,
    onRelink: relinkMissing,
    onMakePortable: makePortable,
    onRemove: (it: LibItem) => askRemove(it, 'strip'),
    onTagDraftChange: setTagDraft,
    onSaveTags: saveTags,
    onCancelTagEditor: cancelTagEditor,
    onToggleTagFilter: toggleTagFilter,
  })
  return (
    <section className="panel library-panel library-panel--workspace" data-cut-panel="library" data-cut-library>
      <div className="lb-panel-body">
        <div className="lb-command-stack">
        {/* Add files + the managed-copy option (no path typing). */}
        {showAddBar && (
        <div className="lb-add" data-cut-library-add>
          <LibraryBrowseControl adding={working?.what === 'add-files'} onBrowse={() => void browseAdd()} showDesktopNote={tools} starting={tools} />
          <Availability rule="shell.desktop">
            <Checkbox
              className="lb-copy"
              data-cut-library-portable-toggle
              label="Keep a copy"
              tooltip="Store a managed copy in the Library folder so the original file can move"
              checked={addCopy}
              onChange={(e) => setAddCopy(e.target.checked)}
            />
          </Availability>
          <span className="lb-add-spacer" />
          {tools && (selCount > 0 ? (
            <span className="lb-count lb-count--sel">{selCount} selected</span>
          ) : (
            <span className="lb-count" data-cut-library-count={total}>{total}{anyFilter ? ' matching' : ' total'}</span>
          ))}
          {/* Density toggle: Grid or List. */}
          {tools && (
          <div className="lb-view" role="group" aria-label="View density">
            <IconButton
              size="xs"
              className="lb-view-btn"
              data-cut-library-view-grid
              data-cut-on={view === 'grid'}
              label="Grid view"
              pressed={view === 'grid'}
              icon={<Icon name="grid" size={16} />}
              onClick={() => setView('grid')}
            />
            <IconButton
              size="xs"
              className="lb-view-btn"
              data-cut-library-view-list
              data-cut-on={view === 'list'}
              label="List view"
              pressed={view === 'list'}
              icon={<Icon name="list" size={16} />}
              onClick={() => setView('list')}
            />
          </div>
          )}
        </div>
        )}

        {/* Type tabs + sort + search */}
        {tools && (
        <LibraryFilters
          type={type}
          sort={sort}
          search={q}
          activeTagFilter={tagFilter}
          onTypeChange={setType}
          onSortChange={(next) => {
            if (collection === 'recent') setCollection('all')
            setSort(next)
          }}
          onSearchChange={setQ}
          onClearTagFilter={() => setTagFilter(null)}
        />
        )}
        </div>

        <div className="lb-browser" data-cut-library-tools={tools ? 'on' : 'off'}>
          <aside className="lb-collection-rail" aria-label="Library collections">
            <p className="lb-collection-rail__eyebrow">Collections</p>
            <h2>Browse</h2>
            <LibraryCollections
              active={collection}
              tags={collectionTags}
              activeTag={tagFilter}
              allMediaActive={collection === 'all' && folder === null}
              onSelect={(next) => {
                if (next !== 'recent' && collection === 'recent') setSort('added')
                setCollection(next)
                setTagFilter(null)
                setFolder(null)
                if (next === 'recent') setSort('recent')
              }}
              onSelectTag={(tag) => {
                if (collection === 'recent') setSort('added')
                setCollection('all')
                setFolder(null)
                setTagFilter((current) => (current === tag ? null : tag))
              }}
            />
            <p className="lb-collection-rail__label">Folders</p>
            <LibraryFolders
              folders={folders}
              activeFolder={folder}
              renaming={renaming}
              renameDraft={renameDraft}
              newFolder={newFolder}
              onSelectFolder={(next) => {
                if (collection === 'recent') setSort('added')
                setCollection('all')
                setFolder(next)
              }}
              onOpenMenu={(x, y, name) => setFolderMenu({ x, y, name })}
              onStartRename={startRename}
              onRenameDraftChange={setRenameDraft}
              onCommitRename={commitRename}
              onCancelRename={() => setRenaming(null)}
              onNewFolderChange={setNewFolder}
              onAddFolder={addFolder}
              onRemoveFolder={(name) => { void removeFolder(name) }}
            />
          </aside>

          <main className="lb-results" aria-label="Library media">
        {/* No project open: Add to project and Insert at playhead are not drawn; this one line says why. */}
        {place === 'items' && !hasProject && (
          <div className="lb-project-line">
            <AvailabilityGroup id="library-project" conditions={{ 'project.none': true }} blocked="replace" onNext="surface" />
          </div>
        )}
        <div className="lb-results-scroll" data-cut-library-results-scroll>
        {err && (
          <Notice
            tone="error"
            live="assertive"
            data-cut-library-error
            data-cut-library-error-detail={actionErrDetail ?? undefined}
            onDismiss={() => setErr(null)}
            dismissLabel="Dismiss message"
            dismissProps={{ 'data-cut-library-error-dismiss': '' }}
          >
            {err}
          </Notice>
        )}
        <LibraryPlaces
          place={place}
          desktop={desktop}
          adding={working?.what === 'add-files'}
          loadErrorDetail={queryErrorDetail}
          onBrowse={() => void browseAdd()}
          onClearFilters={clearFilters}
          onRetry={reload}
        />

        {/* Grid/list body. data-cut-library-grid stays on both containers for legacy harnesses. */}
        {place === 'items' && (view === 'grid' ? (
          <div className="lb-grid" data-cut-library-grid>
            {visibleItems.map((it) => <LibraryCard key={it.id} {...itemProps(it)} />)}
          </div>
        ) : (
          <div className="lb-list" data-cut-library-grid data-cut-library-list>
            <div className="lb-list-head" data-cut-library-list-header>
              <Hint className="lb-list-h" aria-label="Selection" tip="Select">✓</Hint>
              <span className="lb-list-h">Media</span>
              <Button variant="quiet" size="sm" className="lb-list-h lb-list-h--sort" data-cut-library-list-sort-name tooltip="Sort by name" onClick={() => setSort('name')}>Name</Button>
              <span className="lb-list-h">Pin</span>
            </div>
            {visibleItems.map((it) => <LibraryRow key={it.id} {...itemProps(it)} />)}
          </div>
        ))}
        </div>
            {tools && (
            <LibraryPagination
              offset={offset}
              limit={limit}
              total={total}
              pageNumber={pageNumber}
              pageCount={pageCount}
              hasNext={nextOffset != null}
              loading={loading}
              onPrevious={previousPage}
              onNext={nextPage}
            />
            )}
          </main>

          {tools && (
          <LibraryDetails
            item={detailItem}
            selectedCount={selectedItems.length}
            failedPoster={detailItem ? posterFail.has(detailItem.id) : false}
            inProject={detailItem ? projectLibraryIds.has(detailItem.id) : false}
            onPosterFail={markPosterFail}
          />
          )}
        </div>
      </div>

      {/* Bulk action bar: it exists for the selection, so it is drawn only while items are selected. */}
      {selCount > 0 && (
        <LibraryBulkBar
          selectedCount={selCount}
          folders={folders}
          hasProject={hasProject}
          working={working}
          tagEditorOpen={bulkTagOpen}
          tagDraft={bulkTagDraft}
          onStartTagEdit={() => { setBulkTagDraft(''); setBulkTagOpen(true) }}
          onTagDraftChange={setBulkTagDraft}
          onSaveTags={bulkAddTags}
          onCancelTagEdit={() => setBulkTagOpen(false)}
          onMove={bulkMove}
          onAddToProject={bulkAddToProject}
          onRemove={() => setPendingBulk(askRestore(selCount))}
          onClearSelection={clearSelection}
        />
      )}

      <LibraryContextMenuLayer
        folderMenu={folderMenu}
        cardMenu={cardMenu}
        cardMenuItem={cardMenuItem}
        controller={contextMenuController}
      />

      <LibraryRemoveQuestion open={pendingRemove !== null || (pendingBulk !== null && selectedItems.length > 0)} count={pendingBulk !== null ? selectedItems.length : 1} onCancel={() => answerRemove(false)} onConfirm={() => answerRemove(true)} />
    </section>
  )
}
