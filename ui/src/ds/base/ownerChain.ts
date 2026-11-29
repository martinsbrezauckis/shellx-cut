// The owner chain of floating layers (dsfix1, defect 9). A layer that is opened from within another overlay (a Select's list from a
// button in a Popover, a Menu from a button in a Popover, a colour picker, a fly-out, a nested Popover) is drawn in the layer root, far
// from its owner in the DOM. So that a press in it is never taken for a press OUTSIDE the overlay it belongs to, every floating surface
// records the element that opened it (useFloatingPosition does it for all of them). "Inside X" then means: the pressed element is in X,
// or in a layer whose owner chain leads into X. One rule for Popover, Menu, Select, ColorField and whatever floats next; no selector per
// kind of layer. Pure DOM, no React.

const owners = new Map<Element, Element>()

/** The floating element `floating` was opened from `anchor`. Returns the undo. */
export function registerOwner(floating: Element, anchor: Element): () => void {
  owners.set(floating, anchor)
  return () => { if (owners.get(floating) === anchor) owners.delete(floating) }
}

/** True when `target` is inside one of `roots`, or inside a layer whose owner chain leads into one of them. */
export function isInsideOwned(target: Node | null, roots: readonly (Element | null | undefined)[]): boolean {
  let at: Node | null = target
  const seen = new Set<Element>()
  while (at) {
    if (roots.some((root) => root?.contains(at))) return true
    let next: Element | null = null
    for (const [floating, anchor] of owners) {
      if (seen.has(floating) || !floating.contains(at)) continue
      seen.add(floating)
      next = anchor
      break
    }
    at = next
  }
  return false
}

/** For tests: how many layers have an owner on record. */
export function ownerCount(): number { return owners.size }
