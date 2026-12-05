import { useCallback, useEffect, type Dispatch, type SetStateAction } from 'react'
import { callVerb, currentEditorProjectOrigin, type LibItem } from '../../lib/client'
import { messageWithNextStep } from '../../lib/jobFailureText'
import { bulkResultSentence, notAddedToProjectSentence, type LibraryWorking } from './model'

interface BulkOptions {
  selectedItems: LibItem[]
  pendingBulk: number | null
  setPendingBulk: Dispatch<SetStateAction<number | null>>
  hasProject: boolean
  working: LibraryWorking | null
  setWorking: Dispatch<SetStateAction<LibraryWorking | null>>
  bulkTagDraft: string
  setBulkTagOpen: (open: boolean) => void
  setBulkTagDraft: (draft: string) => void
  clearSelection: () => void
  reload: () => void
  flash: (message: string) => void
  setErr: (message: string | null, detail?: string) => void
  refuseBusy: () => void
  onAddedToProject: () => void
}

/** The bulk bar's four runs: each iterates the selection, reports one plain sentence, clears the selection and reloads once. */
export function useLibraryBulkActions({
  selectedItems, pendingBulk, setPendingBulk, hasProject, working, setWorking, bulkTagDraft, setBulkTagOpen, setBulkTagDraft, clearSelection, reload, flash, setErr, refuseBusy, onAddedToProject,
}: BulkOptions) {
  // A refresh can empty the selection while the question is open. Close it before it can offer a no-op.
  useEffect(() => {
    if (pendingBulk !== null && selectedItems.length === 0) setPendingBulk(null)
  }, [pendingBulk, selectedItems.length, setPendingBulk])

  const bulkMove = useCallback(async (dest: string) => {
    let ok = 0
    for (const it of selectedItems) {
      const moveResult = await callVerb('library.move', { id: it.id, folder: dest })
      if (moveResult.ok) ok++
    }
    flash(bulkResultSentence(`Moved {ok} of {n} items to ${dest ? `"${dest}"` : 'All'}.`, selectedItems.length, ok, 'moved'))
    clearSelection()
    void reload()
  }, [selectedItems, clearSelection, reload, flash])

  const bulkAddTags = useCallback(async () => {
    const add = bulkTagDraft.split(',').map((t) => t.trim()).filter(Boolean)
    if (add.length) {
      let ok = 0
      for (const it of selectedItems) {
        // ADD to existing tags (library.tag replaces the set), de-duped.
        const merged = Array.from(new Set([...it.tags, ...add]))
        const tagResult = await callVerb('library.tag', { id: it.id, tags: merged })
        if (tagResult.ok) ok++
      }
      flash(bulkResultSentence('Tagged {ok} of {n} items.', selectedItems.length, ok, 'tagged'))
    }
    setBulkTagOpen(false)
    setBulkTagDraft('')
    clearSelection()
    void reload()
  }, [bulkTagDraft, selectedItems, clearSelection, reload, flash])

  const bulkAddToProject = useCallback(async () => {
    if (!hasProject) return
    if (working) { refuseBusy(); return }
    const origin = currentEditorProjectOrigin()
    setWorking({ id: 'selection', what: 'bulk-add' })
    let n = 0
    let firstFailure: string | null = null
    for (const it of selectedItems) {
      const r = await callVerb('library.add_to_project', { id: it.id, expected_project_origin_sha256: origin })
      if (r.ok) n++
      else if (!firstFailure) firstFailure = `${it.name}: ${messageWithNextStep(r.error, notAddedToProjectSentence(it.name))}`
    }
    setWorking(null)
    if (n > 0) {
      if (!firstFailure) flash(bulkResultSentence(`Added {ok} of {n} items to the project.`, selectedItems.length, n, 'added'))
      onAddedToProject()
    }
    if (firstFailure) setErr(`${n ? `Added ${n} of ${selectedItems.length} items to the project. ` : ''}${firstFailure}${selectedItems.length - n > 1 ? ` And ${selectedItems.length - n - 1} more items were not added.` : ''}`)
    clearSelection()
    void reload()
  }, [hasProject, working, selectedItems, onAddedToProject, clearSelection, reload, refuseBusy, flash, setErr])

  // The question is asked by the panel (LibraryRemoveQuestion) before this runs; this is only the removal.
  const bulkRemove = useCallback(async () => {
    let ok = 0
    for (const it of selectedItems) {
      const removeResult = await callVerb('library.remove', { id: it.id })
      if (removeResult.ok) ok++
    }
    flash(bulkResultSentence('Removed {ok} of {n} items from the Library.', selectedItems.length, ok, 'removed'))
    clearSelection()
    void reload()
  }, [selectedItems, clearSelection, reload, flash])

  return { bulkMove, bulkAddTags, bulkAddToProject, bulkRemove }
}
