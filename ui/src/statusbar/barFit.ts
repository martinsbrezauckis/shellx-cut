// What the status bar shows when notes compete for its one line (the order of giving way, lowest priority first to leave):
//   build id, operations count, playhead readout, receipts chip, then the notes after the newest one, then the folder chip's
//   path (it keeps its readable minimum), then the "+N more" count, then the newest note; the connection state and the setup
//   chip never leave. A note is whole (its title, its Details and dismiss buttons) or it is not shown; its reason text takes the
//   room that is left and ends in an ellipsis. Every note not shown is counted in "+N more failed", which is always visible.
//
// Pure: widths in, decision out, so it is unit-tested; the bar measures its own parts and calls it (index.tsx). The inputs never
// depend on the decision, so the answer cannot oscillate.

export interface BarFitInput {
  /** Bar width less its horizontal padding. */
  inner: number
  /** The gap between the bar's children. */
  gap: number
  /** Width of what never leaves: connection, setup chip, the folder chip at its minimum, running and retry pills, a copy notice. */
  fixed: number
  /** How many children `fixed` stands for (each costs one gap). */
  fixedItems: number
  /** Minimum width (title, actions, dismiss; reason text collapsed) of each note that could be shown, oldest first. */
  rows: readonly number[]
  /** Failures already counted past the limit of three. */
  beyond: number
  /** Width of the "+N more failed" button. */
  more: number
  /** Widths of the readouts in the order they stay: receipts chip, playhead readout, operations count, build id. */
  readouts: readonly number[]
}

export interface BarFit {
  /** How many of the newest notes are shown. */
  rows: number
  /** How many readouts stay (of the list above, from the first). */
  readouts: number
  /** Room for each shown note's reason text, in px. */
  text: number
}

export function fitBar(input: BarFitInput): BarFit {
  const { inner, gap, fixed, fixedItems, rows, beyond, more, readouts } = input
  if (rows.length === 0) return { rows: 0, readouts: readouts.length, text: 0 }
  const need = (n: number): number => {
    const newest = rows.slice(rows.length - n)
    const counted = rows.length - n + beyond > 0
    const items = fixedItems + n + (counted ? 1 : 0)
    return fixed + newest.reduce((sum, width) => sum + width, 0) + (counted ? more : 0) + items * gap
  }
  let shown = rows.length
  while (shown > 1 && need(shown) > inner) shown -= 1
  let left = inner - need(shown)
  let kept = 0
  for (const width of readouts) {
    if (left < width + gap) break
    left -= width + gap
    kept += 1
  }
  return { rows: shown, readouts: kept, text: Math.max(0, Math.floor(left / shown) - 6) }
}
