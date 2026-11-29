// The question before an Autopilot run or a recipe run is taken back (project.revert to the run's checkpoint), or one Library item is removed: the shared
// restoreDialogProps (one configuration) with that place's words and its own literal action ids. Callers: Autopilot/index.tsx, Recipes/index.tsx.
import { Button } from '../../ds/controls'
import { Dialog } from '../../ds/overlays'
import { restoreDialogProps, type RestoreAnswerProps } from './RestorePointDialog'
import { AUTOPILOT_RESTORE_WORDS, libraryRemoveWords, RECIPE_RESTORE_WORDS } from './restoreConfirmModel'

/** A question opened inside a drawer cannot rely on the dialog's own focus return (the drawer is still a blocking overlay, so the
 * dialog leaves focus alone). The place hands focus to its button after a Cancel, or to its neighbour after Restore (the button is gone); the first target that can really take focus wins. */
export function returnFocus(selector: string | string[]): void {
  setTimeout(() => {
    for (const one of Array.isArray(selector) ? selector : [selector]) {
      const target = document.querySelector<HTMLElement>(one)
      if (!target || target.closest('[inert]')) continue
      target.focus({ preventScroll: true })
      if (document.activeElement === target) return // a hidden or unfocusable target leaves focus where it was: try the next
    }
  }, 0)
}

export function AutopilotRestoreQuestion({ open, onCancel, onConfirm }: RestoreAnswerProps) {
  return (
    <Dialog
      {...restoreDialogProps({
        open, words: AUTOPILOT_RESTORE_WORDS, onCancel,
        footer: (
          <>
            <Button data-cut-action="autopilot-restore-cancel" onClick={onCancel}>{AUTOPILOT_RESTORE_WORDS.cancel}</Button>
            <Button variant="primary" data-cut-action="autopilot-restore-confirm" onClick={onConfirm}>{AUTOPILOT_RESTORE_WORDS.confirm}</Button>
          </>
        ),
      })}
      closeProps={{ 'data-cut-action': 'autopilot-restore-close' }}
    />
  )
}

export function RecipeRestoreQuestion({ open, onCancel, onConfirm }: RestoreAnswerProps) {
  return (
    <Dialog
      {...restoreDialogProps({
        open, words: RECIPE_RESTORE_WORDS, onCancel,
        footer: (
          <>
            <Button data-cut-action="recipe-restore-cancel" onClick={onCancel}>{RECIPE_RESTORE_WORDS.cancel}</Button>
            <Button variant="primary" data-cut-action="recipe-restore-confirm" onClick={onConfirm}>{RECIPE_RESTORE_WORDS.confirm}</Button>
          </>
        ),
      })}
      closeProps={{ 'data-cut-action': 'recipe-restore-close' }}
    />
  )
}

/** One Library item (the single Remove) or `count` selected items (the bulk bar's Remove): the same dialog, the words of the count. */
export function LibraryRemoveQuestion({ open, count = 1, onCancel, onConfirm }: RestoreAnswerProps & { count?: number }) {
  const words = libraryRemoveWords(count)
  return (
    <Dialog
      {...restoreDialogProps({
        open, words, onCancel,
        footer: (
          <>
            <Button data-cut-action="library-remove-cancel" onClick={onCancel}>{words.cancel}</Button>
            <Button variant="primary" data-cut-action="library-remove-confirm" onClick={onConfirm}>{words.confirm}</Button>
          </>
        ),
      })}
      closeProps={{ 'data-cut-action': 'library-remove-close' }}
    />
  )
}
