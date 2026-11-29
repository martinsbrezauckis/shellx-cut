// Pure key logic of every roving group of the controls family (Toolbar, Segmented
// control, Tabs, Radio group). One definition, so the four widgets move the same
// way and the logic can be tested without a browser.
//
// A roving group is ONE tab stop: Tab enters it on the current item and leaves it;
// the arrow keys move the focus inside it. A greyed item (aria-disabled) is still
// an item: it can be focused, so its reason is reachable by keyboard. Whether the
// focus move also SELECTS the item (tabs, segmented, radio) is decided by the
// caller: a greyed item is focused but never selected (GREYING.md section 6).

export type Orientation = 'horizontal' | 'vertical'

export interface RovingKeyOptions {
  orientation?: Orientation
  /** Wrap from the last item to the first and back (radio groups and segmented controls do; a toolbar does not). */
  wrap?: boolean
  /** Reading direction: in right-to-left text the horizontal arrows swap. */
  rtl?: boolean
}

/** The index the focus moves to for `key`, or null when the key is not a move key
 * of this group (it then goes on to whoever listens: Tab, letters, Escape). */
export function nextRovingIndex(key: string, current: number, count: number, options: RovingKeyOptions = {}): number | null {
  if (count <= 0) return null
  const { orientation = 'horizontal', wrap = false, rtl = false } = options
  const forward = orientation === 'horizontal' ? (rtl ? 'ArrowLeft' : 'ArrowRight') : 'ArrowDown'
  const backward = orientation === 'horizontal' ? (rtl ? 'ArrowRight' : 'ArrowLeft') : 'ArrowUp'
  const last = count - 1
  const here = current < 0 ? 0 : Math.min(current, last)
  if (key === 'Home') return 0
  if (key === 'End') return last
  if (key === forward) return current < 0 ? 0 : here < last ? here + 1 : wrap ? 0 : last
  if (key === backward) return current < 0 ? last : here > 0 ? here - 1 : wrap ? last : 0
  return null
}

/** The key is one that nextRovingIndex may act on (the caller prevents the
 * default scroll only for these). */
export function isRovingKey(key: string, orientation: Orientation = 'horizontal'): boolean {
  return key === 'Home' || key === 'End' || (orientation === 'horizontal' ? key === 'ArrowLeft' || key === 'ArrowRight' : key === 'ArrowUp' || key === 'ArrowDown')
}

/** Which item holds the tab stop: the selected one, else the first. -1 items = no stop. */
export function tabStopIndex(selected: number, count: number): number {
  if (count <= 0) return -1
  return selected >= 0 && selected < count ? selected : 0
}

/** Elements of a group that take part in the roving focus: drawn (not hidden). */
export function visibleItems(items: readonly HTMLElement[]): HTMLElement[] {
  return items.filter((item) => item.getClientRects().length > 0)
}

/** True for an element whose own typing must not be taken as a move (a text field inside a toolbar). */
export function isTypingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  if (target.isContentEditable) return true
  const tag = target.tagName
  if (tag === 'TEXTAREA' || tag === 'SELECT') return true
  if (tag !== 'INPUT') return false
  const type = (target as HTMLInputElement).type
  return !['checkbox', 'radio', 'button', 'submit', 'reset', 'range', 'color', 'file', 'image'].includes(type)
}

/** Radio group: any of the four arrows moves (down / right forward, up / left back), wrapping. 0 = not a move key. */
export function radioStep(key: string): -1 | 0 | 1 {
  if (key === 'ArrowDown' || key === 'ArrowRight') return 1
  if (key === 'ArrowUp' || key === 'ArrowLeft') return -1
  return 0
}
