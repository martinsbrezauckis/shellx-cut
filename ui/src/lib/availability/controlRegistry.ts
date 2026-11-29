// The answers of the controls and groups that are rendered right now and
// cannot run now. Filled ONLY by useControl / AvailabilityGroup (Greying.tsx)
// while they are mounted, so ui.state.controls, the shortcut and palette
// routes and the ui.* refusals read the very answer the person sees: there is
// no second table to keep in step. Ready, hidden and unmounted controls are
// never listed, which keeps ui.state small (only what is grey on screen).
//
// Same store pattern as lib/uiNotices.ts: one entry per mounted owner, a stable
// snapshot between changes for useSyncExternalStore, listeners on change.

import type { AvailabilityAnswer, ControlEntry } from './types'

const byOwner = new Map<object, ControlEntry>()
let snapshot: readonly ControlEntry[] = []
let signature = '[]'
const listeners = new Set<() => void>()

function publish(): void {
  const seen = new Set<string>()
  const next: ControlEntry[] = []
  for (const entry of byOwner.values()) {
    const key = JSON.stringify(entry)
    if (seen.has(key)) continue // two mounted copies with the same answer: one entry
    seen.add(key)
    next.push(entry)
  }
  next.sort((a, b) => a.id.localeCompare(b.id) || a.rule.localeCompare(b.rule))
  const nextSignature = JSON.stringify(next)
  if (nextSignature === signature) return
  signature = nextSignature
  snapshot = next.map(entry => ({ ...entry, ...(entry.next ? { next: { ...entry.next } } : {}) }))
  for (const listener of listeners) listener()
}

/** Hold `entry` for `owner` (null = ready: remove it). Returns the cleanup that
 * removes it again, for a React effect. A stale cleanup (the owner already
 * holds a newer entry) removes only what it set. */
export function holdControlEntry(owner: object, entry: ControlEntry | null): () => void {
  const current = byOwner.get(owner)
  if (!entry) byOwner.delete(owner)
  else if (!current || JSON.stringify(current) !== JSON.stringify(entry)) byOwner.set(owner, { ...entry })
  publish()
  const held = entry ? byOwner.get(owner) : undefined
  return () => {
    if (held && byOwner.get(owner) === held) {
      byOwner.delete(owner)
      publish()
    }
  }
}

/** Stable between changes, so it can back `useSyncExternalStore`. */
export function getControlEntries(): readonly ControlEntry[] {
  return snapshot
}

export function subscribeControlEntries(listener: () => void): () => void {
  listeners.add(listener)
  return () => { listeners.delete(listener) }
}

/** The answer of a control the person can see now; undefined when it is not
 * rendered (then the calling route keeps its own behaviour). */
export function readControlAnswer(id: string): AvailabilityAnswer | undefined {
  const entry = snapshot.find(candidate => candidate.id === id)
  if (!entry) return undefined
  return { state: entry.state, rule: entry.rule, reason: entry.reason, ...(entry.next ? { next: { ...entry.next } } : {}) }
}

type Announcer = (reason: string, answer: AvailabilityAnswer) => void

/** The event the shared action notice (components/UserActionFeedback.tsx)
 * listens to; availability-greying.test.ts asserts it equals USER_ACTION_FEEDBACK_EVENT
 * (not imported here, to keep this module free of the verb client). */
export const REASON_NOTICE_EVENT = 'cut:user-action-feedback'

const defaultAnnouncer: Announcer = (reason, answer) => {
  if (typeof document === 'undefined') return
  document.dispatchEvent(new CustomEvent(REASON_NOTICE_EVENT, {
    detail: { message: reason, source: 'app', code: answer.state === 'busy' ? 'busy' : 'not_now' },
  }))
}
let announcer: Announcer = defaultAnnouncer

/** TEMPORARY rendering hook point: today a greyed control's activation shows
 * its reason in the shared action notice. The shared Tooltip/Toast (WP01/WP02)
 * replace this by opening the control's own tooltip. Tests inject a recorder. */
export function setReasonAnnouncer(next: Announcer): () => void {
  const previous = announcer
  announcer = next
  return () => { announcer = previous }
}

export function announceReason(answer: AvailabilityAnswer): void {
  if (answer.state === 'ready') return
  announcer(answer.reason, answer)
}

/** For a shortcut, menu or palette route: when the person can see this control
 * and it cannot run now, say its reason and return true (the route must then
 * do nothing else). Returns false when it is ready or not rendered. */
export function explainIfUnavailable(id: string): boolean {
  const answer = readControlAnswer(id)
  if (!answer || answer.state === 'ready') return false
  announceReason(answer)
  return true
}
