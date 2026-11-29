// The rules of the toast stack as a plain state machine with an injectable clock
// (the same shape as base/tipTiming.ts), so they are tested without a browser.
// The stack component (Toast.tsx) only draws what this holds.
//
// What the contract says (DESIGN-SYSTEM.md "Toast") and what this adds:
// - at most three toasts are visible, the newest at the bottom;
// - a toast leaves by itself after its time, EXCEPT an error and a toast with an
//   action: those stay until the person dismisses them (nothing silent);
// - the pointer or keyboard focus on a toast pauses its clock (WCAG 2.2.1);
// - ADDED: the same message again (a person pressing a greyed control five times)
//   is the same toast: its counter goes up and its clock restarts, it does not
//   stack five copies;
// - ADDED: when the stack is full a transient toast makes room by replacing the
//   oldest transient one; a toast that must be dismissed is never pushed out. If
//   all three visible ones must be dismissed, the newcomer waits (a sticky one
//   until a place frees, a transient one only as long as its own time: a hint
//   that waited that long is stale and is dropped).
// - ADDED: the time grows with the length of the words, so a long sentence is
//   not gone before it can be read.

export type ToastTone = 'info' | 'success' | 'warning' | 'error'

export interface ToastAction {
  label: string
  onClick: () => void
}

export interface ToastInput {
  tone?: ToastTone
  title?: string
  text: string
  /** One next step: drawn as a button, activating it also dismisses the toast. A toast with an action stays until dismissed. */
  action?: ToastAction
  /** The same key is the same toast (default: tone, title and text). */
  key?: string
  /** Stay until dismissed. An error and a toast with an action always do. */
  sticky?: boolean
  /** Time on screen in ms for a transient toast (default: from the length of the words). */
  durationMs?: number
  /** `data-*` attributes for the toast, its text, its action and its dismiss button: the hooks today's tests and agents read. */
  attrs?: ToastAttributes
}

export type DataAttributes = Record<`data-${string}`, string | true>
export interface ToastAttributes {
  toast?: DataAttributes
  text?: DataAttributes
  action?: DataAttributes
  dismiss?: DataAttributes
}

export interface ToastItem {
  id: string
  key: string
  tone: ToastTone
  title?: string
  text: string
  action?: ToastAction
  sticky: boolean
  durationMs: number
  /** How many times this same message was raised while it was on screen (1 = once). */
  count: number
  attrs?: ToastAttributes
}

export interface ToastSnapshot {
  /** Oldest first: the last one is drawn at the bottom. */
  visible: readonly ToastItem[]
  /** Waiting for a place. */
  pending: number
}

export interface ToastClock {
  now(): number
  set(run: () => void, ms: number): unknown
  clear(id: unknown): void
}

export const realClock: ToastClock = {
  now: () => Date.now(),
  set: (run, ms) => setTimeout(run, ms),
  clear: (id) => clearTimeout(id as ReturnType<typeof setTimeout>),
}

export const TOAST_MAX_VISIBLE = 3
/** The contract's time for a short message. */
export const TOAST_BASE_MS = 6_000
const READ_BASE_MS = 2_000
const READ_PER_CHAR_MS = 67 // about 15 characters a second
export const TOAST_MAX_MS = 20_000
/** After the pointer or focus leaves, a toast stays at least this long (it must not vanish under the hand that just left it). */
export const TOAST_RESUME_FLOOR_MS = 2_000

export function toastDuration(input: Pick<ToastInput, 'title' | 'text' | 'durationMs'>): number {
  if (typeof input.durationMs === 'number' && input.durationMs > 0) return input.durationMs
  const characters = (input.title?.length ?? 0) + input.text.length
  return Math.min(TOAST_MAX_MS, Math.max(TOAST_BASE_MS, READ_BASE_MS + READ_PER_CHAR_MS * characters))
}

export function toastKey(input: Pick<ToastInput, 'tone' | 'title' | 'text' | 'key'>): string {
  return input.key ?? `${input.tone ?? 'info'}|${input.title ?? ''}|${input.text}`
}

interface Entry {
  item: ToastItem
  timer: unknown | null
  /** When the running timer fires (ms on the clock); meaningful while not paused. */
  deadline: number
  remaining: number
  paused: Set<string>
}

export interface ToastQueue {
  show(input: ToastInput): string
  dismiss(id: string): void
  clear(): void
  /** `who` is 'pointer' or 'focus': the clock runs again when nobody holds it. */
  pause(id: string, who: string): void
  resume(id: string, who: string): void
  snapshot(): ToastSnapshot
  subscribe(listener: () => void): () => void
  dispose(): void
}

export function createToastQueue(options: { clock?: ToastClock; maxVisible?: number } = {}): ToastQueue {
  const clock = options.clock ?? realClock
  const maxVisible = options.maxVisible ?? TOAST_MAX_VISIBLE
  let visible: Entry[] = []
  let pending: Entry[] = []
  let serial = 0
  let current: ToastSnapshot = { visible: [], pending: 0 }
  const listeners = new Set<() => void>()

  const emit = () => {
    current = { visible: visible.map((entry) => entry.item), pending: pending.length }
    for (const listener of [...listeners]) listener()
  }
  const stop = (entry: Entry) => {
    if (entry.timer !== null) clock.clear(entry.timer)
    entry.timer = null
  }
  const arm = (entry: Entry, ms: number) => {
    stop(entry)
    entry.remaining = ms
    entry.deadline = clock.now() + ms
    if (entry.item.sticky) return
    entry.timer = clock.set(() => { entry.timer = null; remove(entry.item.id) }, ms)
  }
  const place = (entry: Entry) => {
    visible.push(entry)
    arm(entry, entry.item.durationMs)
  }
  const fill = () => {
    while (visible.length < maxVisible && pending.length > 0) {
      place(pending.shift()!)
    }
  }
  function remove(id: string) {
    const inVisible = visible.find((entry) => entry.item.id === id)
    if (inVisible) { stop(inVisible); visible = visible.filter((entry) => entry !== inVisible) }
    else pending = pending.filter((entry) => entry.item.id !== id)
    fill()
    emit()
  }

  return {
    show(input) {
      const tone = input.tone ?? 'info'
      const key = toastKey({ ...input, tone })
      const same = visible.find((entry) => entry.item.key === key) ?? pending.find((entry) => entry.item.key === key)
      if (same) {
        same.item = { ...same.item, count: same.item.count + 1 }
        if (visible.includes(same) && same.paused.size === 0) arm(same, same.item.durationMs)
        emit()
        return same.item.id
      }
      const sticky = Boolean(input.sticky) || tone === 'error' || Boolean(input.action)
      const item: ToastItem = {
        id: `toast-${++serial}`, key, tone, title: input.title, text: input.text, action: input.action,
        sticky, durationMs: toastDuration(input), count: 1, attrs: input.attrs,
      }
      const entry: Entry = { item, timer: null, deadline: 0, remaining: item.durationMs, paused: new Set() }
      if (visible.length < maxVisible) place(entry)
      else {
        // A full stack: a transient newcomer or a sticky one may replace the oldest transient toast nobody holds.
        const room = visible.find((candidate) => !candidate.item.sticky && candidate.paused.size === 0)
        if (room) { stop(room); visible = visible.filter((candidate) => candidate !== room); place(entry) }
        else {
          pending.push(entry)
          // A transient hint that waits as long as its own time is stale: it goes without ever showing.
          if (!sticky) entry.timer = clock.set(() => { entry.timer = null; remove(item.id) }, item.durationMs)
        }
      }
      emit()
      return item.id
    },
    dismiss: remove,
    clear() {
      for (const entry of [...visible, ...pending]) stop(entry)
      visible = []
      pending = []
      emit()
    },
    pause(id, who) {
      const entry = visible.find((candidate) => candidate.item.id === id)
      if (!entry || entry.item.sticky) { entry?.paused.add(who); return }
      if (entry.paused.size === 0) {
        entry.remaining = Math.max(0, entry.deadline - clock.now())
        stop(entry)
      }
      entry.paused.add(who)
    },
    resume(id, who) {
      const entry = visible.find((candidate) => candidate.item.id === id)
      if (!entry) return
      entry.paused.delete(who)
      if (entry.paused.size === 0 && !entry.item.sticky && entry.timer === null) arm(entry, Math.max(entry.remaining, TOAST_RESUME_FLOOR_MS))
    },
    snapshot: () => current,
    subscribe(listener) { listeners.add(listener); return () => { listeners.delete(listener) } },
    dispose() {
      for (const entry of [...visible, ...pending]) stop(entry)
      visible = []
      pending = []
      listeners.clear()
    },
  }
}
