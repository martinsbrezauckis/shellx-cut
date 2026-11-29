// Which tabs of a horizontal strip are drawn when they do not all fit (pure, so it is tested without a browser).
//
// Rule: the strip draws only WHOLE tabs. The tabs that are not drawn live in the "More tabs" menu. The chosen tab (and a tab the
// keyboard walked onto) is always drawn. The drawn set is the longest PREFIX of the tabs that fits; when the chosen tab is not in
// that prefix, the prefix gives up its last tabs until the chosen tab fits beside it, and the chosen tab follows them. While the
// chosen tab lies inside the prefix the set does not depend on it, so choosing among drawn tabs never moves anything.

export interface TabsFitInput {
  /** The natural width of every tab, in tab order (px). */
  widths: readonly number[]
  /** The space between two tabs (px). */
  gap: number
  /** The width the strip may use (px), More button already taken off when it is drawn. */
  available: number
  /** Indexes that must be drawn (the chosen tab, a tab the keyboard walked onto). */
  required: readonly number[]
}

const span = (widths: readonly number[], indexes: readonly number[], gap: number) =>
  indexes.reduce((sum, index) => sum + widths[index], 0) + gap * Math.max(0, indexes.length - 1)

/** True when every tab fits into `total` (no More button is needed). */
export function allTabsFit(widths: readonly number[], gap: number, total: number): boolean {
  return span(widths, widths.map((_, index) => index), gap) <= total + 0.01
}

/** The indexes of the drawn tabs, ascending. */
export function chooseShownTabs({ widths, gap, available, required }: TabsFitInput): number[] {
  const count = widths.length
  const need = [...new Set(required.filter((index) => index >= 0 && index < count))].sort((a, b) => a - b)
  const prefix: number[] = []
  for (let index = 0; index < count; index += 1) {
    if (span(widths, [...prefix, index], gap) > available + 0.01) break
    prefix.push(index)
  }
  if (need.every((index) => prefix.includes(index))) return prefix
  // Some required tab lies outside the prefix: keep as much of the prefix as fits beside the required tabs.
  const head = prefix.filter((index) => !need.includes(index))
  while (head.length > 0 && span(widths, [...head, ...need], gap) > available + 0.01) head.pop()
  return [...head, ...need].sort((a, b) => a - b)
}
