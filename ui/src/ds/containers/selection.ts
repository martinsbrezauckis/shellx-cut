// The selection model of a multi-select list, pure (no React, no DOM) so it is the same in every list and a test
// can drive it. `order` is the ids in the order the person SEES them (the visible, filtered, paged rows), `selected`
// the chosen ids, `anchor` the id the last choice started from.
//
// Two models, because two exist in the product:
//   'toggle'    a checkbox on the row (the Library today): a plain choice toggles that one id; Shift adds the range from
//               the anchor to the id (it never removes); the anchor becomes the id.
//   'explorer'  the file-manager convention (Premiere, Resolve, Finder, Explorer): a plain choice selects only that id;
//               Ctrl/Cmd toggles one id; Shift selects the range from the anchor (replacing); Ctrl+Shift adds the range.
//               Shift keeps the anchor, so the range can be moved.
// 'single' lists never need this: the id is the selection.
// An id that is not in `order` (filtered away) cannot start or end a range: the choice then acts as a plain one.

export interface ChoiceMods { shift: boolean; toggle: boolean }
export type SelectionModel = 'toggle' | 'explorer'
export interface Selection { selected: Set<string>; anchor: string | null }

export function applyChoice(
  order: readonly string[],
  selected: ReadonlySet<string>,
  anchor: string | null,
  id: string,
  mods: ChoiceMods,
  model: SelectionModel = 'explorer',
): Selection {
  const next = new Set(selected)
  const range = (): string[] | null => {
    if (!mods.shift || anchor === null) return null
    const a = order.indexOf(anchor)
    const b = order.indexOf(id)
    if (a < 0 || b < 0) return null
    const [lo, hi] = a < b ? [a, b] : [b, a]
    return order.slice(lo, hi + 1)
  }
  const span = range()
  if (model === 'toggle') {
    if (span) for (const item of span) next.add(item)
    else if (next.has(id)) next.delete(id)
    else next.add(id)
    return { selected: next, anchor: id }
  }
  if (span) {
    if (!mods.toggle) next.clear()
    for (const item of span) next.add(item)
    return { selected: next, anchor }
  }
  if (mods.toggle) {
    if (next.has(id)) next.delete(id)
    else next.add(id)
    return { selected: next, anchor: id }
  }
  return { selected: new Set([id]), anchor: id }
}
