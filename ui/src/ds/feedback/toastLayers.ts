// Which toasts are drawn under an open dialog and which over it.
//
// The rule (release 0.6.200, round 2: two persistent export errors hid the right side of the "Make a copy" dialog):
//   - a modal dialog and its scrim are above the notices that were already on screen when it opened; those stay readable
//     again as soon as the dialog closes;
//   - a notice raised while the dialog is open (the result of the dialog's own action) stays above it, where it can be read.
// Layer order, from the tokens (tokens.css, base.css): behind-toast (--z-scrim - 1) < scrim --z-scrim < dialog --z-modal <
// popover and menu --z-modal + 1 < toast --z-toast < tooltip --z-toast + 1.
// Pure, so the rule is tested without a browser.

/** The ids that count as "already there" while a dialog is open. Call on every change of the dialog state or of the visible toasts. */
export function olderBehindDialog(previous: ReadonlySet<string>, dialogOpen: boolean, visibleIds: readonly string[]): ReadonlySet<string> {
  if (!dialogOpen) return previous.size === 0 && !FIRST_SEEN.has(previous) ? previous : new Set()
  // The first call with an open dialog: everything visible now was there before it. Later calls keep that set (a toast
  // that arrives afterwards is never added), and forget a toast that has left.
  if (previous.size === 0 && !FIRST_SEEN.has(previous)) return mark(new Set(visibleIds))
  const next = new Set([...previous].filter((id) => visibleIds.includes(id)))
  return next.size === previous.size ? previous : mark(next)
}

// A set that was produced while a dialog is open is marked, so an empty one (every older toast was dismissed) is not
// mistaken for "the dialog just opened" and does not swallow the toasts raised since.
const FIRST_SEEN = new WeakSet<ReadonlySet<string>>()
function mark(set: Set<string>): Set<string> {
  FIRST_SEEN.add(set)
  return set
}

export function splitToasts<T extends { id: string }>(visible: readonly T[], older: ReadonlySet<string>): { front: T[]; behind: T[] } {
  return { front: visible.filter((item) => !older.has(item.id)), behind: visible.filter((item) => older.has(item.id)) }
}
