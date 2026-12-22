import { useCallback, type Dispatch, type SetStateAction } from 'react'
import { callVerb, type LibItem } from '../../lib/client'
import { libraryFailureNotice } from './model'

interface ItemMutationOptions {
  tagDraft: string
  newFolder: string
  setTagging: (id: string | null) => void
  setNewFolder: (name: string) => void
  setSelected: Dispatch<SetStateAction<Set<string>>>
  reload: () => void
  setErr: (message: string | null, detail?: string) => void
}

/** A rejected request has no reply: it may have reached the engine. Keep the person's draft and current view. */
function unknownOutcome(action: string): string {
  return `${action} may have gone through, but Cut could not confirm it. Check Library before trying again.`
}

/** Single-item Library writes share one rule: report refusal and preserve unfinished input. */
export function useLibraryItemMutations({
  tagDraft, newFolder, setTagging, setNewFolder, setSelected, reload, setErr,
}: ItemMutationOptions) {
  const toggleFavorite = useCallback(async (it: LibItem) => {
    setErr(null)
    const r = await callVerb('library.favorite', { id: it.id, on: !it.favorite }).catch(() => {
      setErr(unknownOutcome('Favorite change'), 'request outcome unknown')
      return null
    })
    if (!r) return
    if (!r.ok) {
      const n = libraryFailureNotice('Favorite could not be changed.', 'Favorite could not be changed. Try again.', r.error, 'could not change favorite')
      setErr(n.message, n.detail)
      return
    }
    void reload()
  }, [reload, setErr])

  const moveTo = useCallback(async (it: LibItem, dest: string) => {
    setErr(null)
    const r = await callVerb('library.move', { id: it.id, folder: dest }).catch(() => {
      setErr(unknownOutcome('Move'), 'request outcome unknown')
      return null
    })
    if (!r) return
    if (!r.ok) {
      const n = libraryFailureNotice('Item could not be moved.', 'Item could not be moved. Try again.', r.error, 'could not move item')
      setErr(n.message, n.detail)
      return
    }
    void reload()
  }, [reload, setErr])

  const remove = useCallback(async (it: LibItem) => {
    setErr(null)
    const r = await callVerb('library.remove', { id: it.id }).catch(() => {
      setErr(unknownOutcome('Removal'), 'request outcome unknown')
      return null
    })
    if (!r) return
    if (!r.ok || !r.result?.removed) {
      const n = libraryFailureNotice('Item could not be removed.', 'Item could not be removed. Try again.', r.error, 'item was not removed')
      setErr(n.message, n.detail)
      return
    }
    setSelected((s) => { const n = new Set(s); n.delete(it.id); return n })
    void reload()
  }, [reload, setErr, setSelected])

  const saveTags = useCallback(async (it: LibItem, draftOverride?: string) => {
    const rawDraft = draftOverride ?? tagDraft
    const tags = rawDraft.split(',').map((t) => t.trim()).filter(Boolean)
    setErr(null)
    const r = await callVerb('library.tag', { id: it.id, tags }).catch(() => {
      setErr(unknownOutcome('Tag change'), 'request outcome unknown')
      return null
    })
    if (!r) return
    if (!r.ok) {
      const n = libraryFailureNotice('Tags could not be saved.', 'Tags could not be saved. Try again.', r.error, 'could not save tags')
      setErr(n.message, n.detail)
      return
    }
    setTagging(null)
    void reload()
  }, [tagDraft, reload, setErr, setTagging])

  const addFolder = useCallback(async () => {
    const name = newFolder.trim()
    if (!name) return
    setErr(null)
    const r = await callVerb('library.folder_add', { name }).catch(() => {
      setErr(unknownOutcome('Folder creation'), 'request outcome unknown')
      return null
    })
    if (!r) return
    if (!r.ok) {
      const n = libraryFailureNotice('Folder could not be added.', 'Folder could not be added. Try again.', r.error, 'could not add folder')
      setErr(n.message, n.detail)
      return
    }
    setNewFolder('')
    void reload()
  }, [newFolder, reload, setErr, setNewFolder])

  return { toggleFavorite, moveTo, remove, saveTags, addFolder }
}
