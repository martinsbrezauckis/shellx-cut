// The question asked before "Restore this point" acts, as pure steps so the rule is testable
// without a browser: pressing the button only remembers the point (nothing changes), Cancel / Escape / the close
// button forget it, and only Restore runs the revert, once, for that point.
// Callers: Review/index.tsx, Autopilot/index.tsx, Recipes/index.tsx, RestorePointDialog.tsx. The engine verb (project.revert) is untouched.

export interface RestoreWords { title: string; body: string; confirm: string; cancel: string }

export const RESTORE_QUESTION = 'Restore this point?'
export const RESTORE_BODY = 'The timeline goes back to this point. Undo returns to what you have now.'
export const RESTORE_CONFIRM_LABEL = 'Restore'
export const RESTORE_CANCEL_LABEL = 'Cancel'
export const RESTORE_POINT_WORDS: RestoreWords = { title: RESTORE_QUESTION, body: RESTORE_BODY, confirm: RESTORE_CONFIRM_LABEL, cancel: RESTORE_CANCEL_LABEL }

// Taking back a whole Autopilot or recipe run: project.revert to the run's checkpoint. The engine records a restore as ONE
// history step (app/core/src/store.rs `revert`; the record carries the effect detail `history_step`): one Undo gives back exactly
// the timeline from before the restore; Redo restores again. The saved point changes the timeline only:
// comments the run marked addressed, files it rendered, media it imported and project settings stay, so the sentence says so.
const RUN_BODY = 'The timeline goes back to the point before the run. Undo returns to what you have now. Files the run rendered and media it added stay.'
export const AUTOPILOT_RESTORE_WORDS: RestoreWords = { title: 'Undo this Autopilot run?', body: RUN_BODY, confirm: 'Undo run', cancel: 'Cancel' }
// Removing ONE item from the Library (library.remove). Not a project edit (project_state none, no op is recorded), so Undo cannot bring it
// back; the verb deletes the item's tags, pin and folder entry and its stored copy when no other item uses it (library_mutations.rs).
export const LIBRARY_REMOVE_WORDS: RestoreWords = {
  title: 'Remove this item from the Library?',
  body: 'Its tags, pin and folder are lost, and so is any copy kept in the Library. The original file is not deleted. Undo cannot bring it back.',
  confirm: 'Remove', cancel: 'Cancel',
}
/** The words for removing `count` items at once (the bulk bar); one item reads like the single Remove. */
export function libraryRemoveWords(count: number): RestoreWords {
  if (count === 1) return LIBRARY_REMOVE_WORDS
  return {
    title: `Remove ${count} items from the Library?`,
    body: 'Their tags, pins and folders are lost, and so is any copy kept in the Library. The original files are not deleted. Undo cannot bring them back.',
    confirm: 'Remove', cancel: 'Cancel',
  }
}
export const RECIPE_RESTORE_WORDS: RestoreWords = { title: 'Undo this recipe run?', body: RUN_BODY, confirm: 'Undo run', cancel: 'Cancel' }

/** What is waiting for an answer (a point's id, a library item), or null when no question is open. */
export type PendingRestore<T = string> = T | null

export const askRestore = <T = string>(subject: T): PendingRestore<T> => subject
export const cancelRestore = (): PendingRestore<never> => null

/** Answer yes: runs `act` once for the pending subject and closes the question. Nothing pending runs nothing. */
export function confirmRestore<T = string>(pending: PendingRestore<T>, act: (subject: T) => void): PendingRestore<T> {
  if (pending) act(pending)
  return null
}
