// Where focus goes after the question "Remove this item from the Library?" is answered with Cancel, Escape or the
// close button: back to the control that opened it, so a keyboard user keeps their place.
// A menu's Remove item is gone by then, so the control that opened the menu (the item's "More actions" button) is the
// one to return to. The row's trash button is only drawn when the row is wide (library.css container queries), so it is
// the second choice after the menu button, and the item's own row the last. The first target that can take focus wins
// (returnFocus in Review/restoreQuestions.tsx).

/** What opened the single-item question: the item's menu, or the trash button on its row or card. */
export type RemoveAskedFrom = 'menu' | 'strip'

/** Selectors to try, in order, after the single-item question is cancelled. */
export function removeCancelFocusTargets(itemId: string, from: RemoveAskedFrom): string[] {
  const menuButton = `[data-cut-library-menu-button="${itemId}"]`
  const trash = `[data-cut-library-remove="${itemId}"]`
  const card = `[data-cut-library-card="${itemId}"]`
  return from === 'menu' ? [menuButton, trash, card] : [trash, menuButton, card]
}
