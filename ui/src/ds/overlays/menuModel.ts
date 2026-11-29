// The pure rules of a menu's keyboard and pointer behaviour (no DOM), so Node
// tests can run them: which item a key moves to, type-ahead, which key opens a
// context menu, the timing of a submenu that opens on hover, and the P5
// threshold of GREYING.md (a menu whose every item is greyed for one reason is
// not built).
//
// Conventions followed (WAI-ARIA menu pattern, and what the large editors do):
//   Arrow Down / Up   next / previous item, wrapping at the ends
//   Home / End        first / last item
//   a character       type-ahead on the item labels (a typed word keeps matching for TYPEAHEAD_RESET_MS)
//   Shift+F10, Menu   open the context menu at the focused element
//   Right / Left      open / close a submenu; on hover a submenu opens after SUBMENU_OPEN_MS
//                     and closes SUBMENU_CLOSE_MS after the pointer left both it and its item
// A greyed item is an ordinary stop for every one of these: it stays focusable
// so that it can explain itself (GREYING.md section 6).

import { greyedPart } from '../../lib/availability/greyRules'
import type { ControlAnswer, GreyAnswer } from '../../lib/availability/types'

export const TYPEAHEAD_RESET_MS = 700
export const SUBMENU_OPEN_MS = 150
export const SUBMENU_CLOSE_MS = 300

export type Move = 'next' | 'previous' | 'first' | 'last'

/** The index a move lands on, wrapping; -1 when there is no item. `current` -1 = nothing focused yet
 * (next lands on the first item, previous on the last). */
export function moveIndex(count: number, current: number, move: Move): number {
  if (count <= 0) return -1
  switch (move) {
    case 'first': return 0
    case 'last': return count - 1
    case 'next': return current < 0 ? 0 : (current + 1) % count
    case 'previous': return current < 0 ? count - 1 : (current - 1 + count) % count
  }
}

export interface TypeaheadState { text: string; at: number }
export const EMPTY_TYPEAHEAD: TypeaheadState = { text: '', at: Number.NEGATIVE_INFINITY }

/** A printable key (not a shortcut, not a control key). */
export function isTypeaheadKey(event: { key: string; ctrlKey?: boolean; metaKey?: boolean; altKey?: boolean }): boolean {
  return event.key.length === 1 && !event.ctrlKey && !event.metaKey && !event.altKey
}

export interface TypeaheadResult { state: TypeaheadState; index: number }

/** Add a typed character and find the item to focus. One repeated letter cycles through the items that start with
 * it (a second "s" goes from "Speed" to "Split"); a longer word narrows from the focused item on. -1 = no match
 * (the focus stays). Labels are compared case-insensitively on their first characters. */
export function typeahead(labels: readonly string[], current: number, state: TypeaheadState, key: string, now: number): TypeaheadResult {
  const fresh = now - state.at > TYPEAHEAD_RESET_MS
  const text = (fresh ? '' : state.text) + key.toLowerCase()
  const next: TypeaheadState = { text, at: now }
  const count = labels.length
  if (count === 0) return { state: next, index: -1 }
  const repeated = text.length > 1 && [...text].every((ch) => ch === text[0])
  const needle = repeated ? text[0] : text
  // One letter, or the same letter again, moves on to the next item that starts with it; a longer word may stay
  // on the focused item (it still matches).
  const from = repeated || text.length === 1 ? current + 1 : Math.max(current, 0)
  for (let step = 0; step < count; step += 1) {
    const index = (from + step) % count
    if (labels[index].trim().toLowerCase().startsWith(needle)) return { state: next, index }
  }
  return { state: next, index: -1 }
}

/** The key that opens a context menu at the focused element (the Menu key, or Shift+F10). */
export function isContextMenuKey(event: { key: string; shiftKey?: boolean; ctrlKey?: boolean; altKey?: boolean; metaKey?: boolean }): boolean {
  if (event.key === 'ContextMenu') return true
  return event.key === 'F10' && Boolean(event.shiftKey) && !event.ctrlKey && !event.altKey && !event.metaKey
}

// ---------------------------------------------------------------- submenu hover intent

export interface IntentClock {
  set(run: () => void, ms: number): unknown
  clear(handle: unknown): void
}
export const realIntentClock: IntentClock = {
  set: (run, ms) => setTimeout(run, ms),
  clear: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
}

export interface SubmenuIntent {
  /** The pointer is on the item that owns submenu `id`. */
  enterItem(id: string): void
  /** The pointer left that item. */
  leaveItem(id: string): void
  /** The pointer is on submenu `id`'s own panel / left it. */
  enterPanel(id: string): void
  leavePanel(id: string): void
  /** The pointer is on an ordinary item of the same menu: a submenu that is open closes after the delay. */
  enterOther(): void
  /** A submenu was opened or closed by the keyboard or a click: forget what is pending. */
  settle(openId: string | null): void
  cancel(): void
}

/** Hover intent of a menu's submenus: opens after SUBMENU_OPEN_MS on the item, stays open while the pointer is on
 * the item or its panel (so it can cross the gap between them), closes SUBMENU_CLOSE_MS after it left both. At
 * most one submenu of a menu is open: `onOpen(id)` replaces the open one. */
export function createSubmenuIntent(onOpen: (id: string) => void, onClose: () => void, clock: IntentClock = realIntentClock): SubmenuIntent {
  let open: string | null = null
  let timer: unknown = null
  let pendingOpen: string | null = null
  const cancel = () => {
    if (timer !== null) clock.clear(timer)
    timer = null
    pendingOpen = null
  }
  const scheduleClose = () => {
    cancel()
    if (open === null) return
    timer = clock.set(() => { timer = null; open = null; onClose() }, SUBMENU_CLOSE_MS)
  }
  return {
    enterItem(id) {
      // Moving inside the item keeps the pending open (it is not restarted by every pointer move).
      if (pendingOpen === id) return
      cancel()
      if (open === id) return
      pendingOpen = id
      timer = clock.set(() => { timer = null; pendingOpen = null; open = id; onOpen(id) }, SUBMENU_OPEN_MS)
    },
    leaveItem(id) {
      // Pending open for this item is dropped; an open one waits for the pointer to reach its panel.
      if (open === id) scheduleClose()
      else cancel()
    },
    enterPanel(id) { if (open === id) cancel() },
    leavePanel(id) { if (open === id) scheduleClose() },
    enterOther() { if (open !== null) scheduleClose(); else cancel() },
    settle(openId) { cancel(); open = openId },
    cancel,
  }
}

// ---------------------------------------------------------------- the P5 threshold

/** The one answer that greys EVERY given item, when they are all greyed for the same rule; otherwise null.
 * GREYING.md P5 (owner 2026-11-25): a menu whose every item would be grey for the same reason is not shown; the
 * place offers its starting action, or the trigger itself is greyed with that reason. Needs at least one item. */
export function commonGrey(answers: readonly (ControlAnswer | undefined)[]): GreyAnswer | null {
  if (answers.length === 0) return null
  let shared: GreyAnswer | null = null
  for (const answer of answers) {
    const grey = answer ? greyedPart(answer) : null
    if (!grey) return null
    if (shared === null) shared = grey
    else if (shared.rule !== grey.rule) return null
  }
  return shared
}
