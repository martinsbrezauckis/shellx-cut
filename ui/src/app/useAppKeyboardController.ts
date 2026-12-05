import { useEffect, type Dispatch, type SetStateAction } from 'react'
import { shouldIgnoreGlobalShortcut } from '../lib/dom'
import { matchesFixedAction } from '../lib/keymap'
import { explainIfUnavailable } from '../lib/availability/controlRegistry'
import type { RequestLayout } from './useRecordingWorkspaceNavigation'

interface AppKeyboardControllerArgs {
  setLayout: RequestLayout
  setCommentsOpen: Dispatch<SetStateAction<boolean>>
  onUndo: () => void
  onRedo: () => void
}

/** Owns global app-shell keyboard shortcuts; mutation callbacks stay in App. */
export function useAppKeyboardController({ setLayout, setCommentsOpen, onUndo, onRedo }: AppKeyboardControllerArgs) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (shouldIgnoreGlobalShortcut(e)) return
      if (e.key === '\\' && !e.ctrlKey && !e.metaKey && !e.altKey) {
        e.preventDefault()
        setLayout((l) => ({ ...l, workspaceMode: 'edit', railCollapsed: !l.railCollapsed }))
      } else if (matchesFixedAction(e, 'comments.toggle')) {
        e.preventDefault()
        if (!setLayout((l) => ({ ...l, workspaceMode: 'edit' }))) return
        setCommentsOpen((v) => !v)
      } else if (!e.ctrlKey && !e.metaKey && !e.altKey && (e.key === 'r' || e.key === 'R')) {
        if (!setLayout((l) => ({ ...l, workspaceMode: 'edit', railCollapsed: false, railPinned: true, reviewCollapsed: false }))) return
        setTimeout(() => document.querySelector<HTMLElement>('[data-cut-panel="review"]')?.focus(), 0)
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [setCommentsOpen, setLayout])

  useEffect(() => {
    const onUndoRedo = (e: KeyboardEvent) => {
      if (shouldIgnoreGlobalShortcut(e)) return
      if (!(e.ctrlKey || e.metaKey)) return
      const isZ = e.key === 'z' || e.key === 'Z'
      const isY = e.key === 'y' || e.key === 'Y'
      // A visible, greyed Undo/Redo says its reason instead (GREYING.md section 6);
      // when the button is not on screen the engine answers as before.
      if (isZ && !e.shiftKey) {
        e.preventDefault()
        if (explainIfUnavailable('undo')) return
        onUndo()
      } else if ((isZ && e.shiftKey) || (isY && !e.shiftKey)) {
        e.preventDefault()
        if (explainIfUnavailable('redo')) return
        onRedo()
      }
    }
    window.addEventListener('keydown', onUndoRedo)
    return () => window.removeEventListener('keydown', onUndoRedo)
  }, [onRedo, onUndo])
}
