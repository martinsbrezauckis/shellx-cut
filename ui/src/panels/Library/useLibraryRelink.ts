import { useCallback, type Dispatch, type SetStateAction } from 'react'
import { availabilitySentence, useAvailability } from '../../lib/availability'
import { callVerb, type LibItem } from '../../lib/client'
import { pickLibraryRelinkMedia } from '../../lib/tauri'
import { LIBRARY_WORDS, type LibraryWorking } from './model'

interface LibraryRelinkOptions {
  working: LibraryWorking | null
  setWorking: Dispatch<SetStateAction<LibraryWorking | null>>
  /** Another operation holds the slot: the click is refused after the click with the neutral notice. */
  refuseBusy: () => void
  setError: (message: string | null, detail?: string) => void
  flash: (message: string) => void
  reload: () => void
}

export function useLibraryRelink({
  working,
  setWorking,
  refuseBusy,
  setError,
  flash,
  reload,
}: LibraryRelinkOptions) {
  const relinkAvailability = useAvailability('shell.desktop')
  return useCallback(
    async (item: LibItem) => {
      if (!item.src_path || item.blob || item.media_ok !== false) return
      if (working) { refuseBusy(); return }
      if (relinkAvailability.state === 'absent') {
        setError(availabilitySentence('shell.desktop'))
        return
      }
      const path = await pickLibraryRelinkMedia()
      if (!path) return
      setWorking({ id: item.id, what: 'relink' })
      setError(null)
      const result = await callVerb('library.relink', { id: item.id, path })
      setWorking(null)
      if (result.ok) {
        flash(`Relinked "${item.name}".`)
      } else {
        const recovery = result.error?.suggested_action
        // The engine's words are plain; its code never reaches the person.
        setError(`${result.error?.message ?? LIBRARY_WORDS.relinkFailed}${recovery ? `. ${recovery}` : ''}`, result.error?.code)
      }
      reload()
    },
    [working, flash, refuseBusy, relinkAvailability.state, reload, setError, setWorking],
  )
}
