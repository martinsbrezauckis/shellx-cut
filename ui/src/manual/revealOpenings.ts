/**
 * What the Manual's reveals opened, and what the next reveal must close again.
 *
 * A help entry may open a passive menu or a drawer to show where a control lives. The next entry (or leaving the
 * Manual) must not find that opening in the way, but a help entry never changes the person's own setup: only what the
 * bridge itself opened is ever closed. The bridge keeps one record of its own openings; these pure functions decide
 * what the record gains and what a reveal closes. Reading the page and clicking stay in useManualFrontendBridge.
 */

/** One thing the bridge opened: a menu or list (named by its opener's selector) or the app's one drawer. */
export type RevealOpening =
  | { kind: 'menu'; selector: string }
  | { kind: 'drawer'; id: string; displaced?: string }

/** What is open on the page right now, as far as the Manual cares. */
export interface OpenWorld {
  /** Selectors of openers whose menu or list is expanded now. */
  expandedOpeners: ReadonlySet<string>
  /** The drawer in the app's single drawer slot, or null. */
  drawer: string | null
}

/** What the entry about to be revealed needs open. */
export interface RevealNeed {
  /** The opener of the entry's menu, and the overflow menu it may sit in. */
  openers: readonly string[]
  /** The drawer of the entry's surface, or null when its surface is not a drawer. */
  drawer: string | null
}

export const NO_OPENINGS: readonly RevealOpening[] = []

function sameOpening(a: RevealOpening, b: RevealOpening): boolean {
  return a.kind === b.kind && (a.kind === 'menu' ? a.selector === (b as typeof a).selector : a.id === (b as typeof a).id)
}

function isOpen(opening: RevealOpening, world: OpenWorld): boolean {
  return opening.kind === 'menu' ? world.expandedOpeners.has(opening.selector) : world.drawer === opening.id
}

function isNeeded(opening: RevealOpening, need: RevealNeed): boolean {
  return opening.kind === 'menu' ? need.openers.includes(opening.selector) : need.drawer === opening.id
}

/**
 * Before a reveal acts: which of the bridge's own openings to close and which to keep. An opening the person has
 * closed since is dropped without a close (nothing is left to close, and a second press would reopen it). An opening
 * the next entry needs too is kept as it is, never closed and reopened.
 */
export function planReveal(
  record: readonly RevealOpening[],
  need: RevealNeed,
  world: OpenWorld,
): { close: RevealOpening[]; keep: RevealOpening[] } {
  const close: RevealOpening[] = []
  const keep: RevealOpening[] = []
  for (const opening of record) {
    if (!isOpen(opening, world)) continue
    if (isNeeded(opening, need)) keep.push(opening)
    else close.push(opening)
  }
  return { close, keep }
}

/** Leaving the Manual: close every opening of the bridge that is still open, and nothing else. */
export function planLeave(record: readonly RevealOpening[], world: OpenWorld): RevealOpening[] {
  return planReveal(record, { openers: [], drawer: null }, world).close
}

/** True when the bridge may press this opener: not when its menu is already open (the person's, or its own). */
export function shouldPressOpener(alreadyExpanded: boolean): boolean {
  return !alreadyExpanded
}

/**
 * After a reveal acted: the openings that are the bridge's own, i.e. closed before and open now. Something that was
 * already open before the reveal (the person's) never enters the record.
 */
export function openedByReveal(
  candidates: RevealNeed,
  before: OpenWorld,
  after: OpenWorld,
): RevealOpening[] {
  const opened: RevealOpening[] = []
  for (const selector of candidates.openers) {
    if (!before.expandedOpeners.has(selector) && after.expandedOpeners.has(selector)) opened.push({ kind: 'menu', selector })
  }
  if (candidates.drawer && before.drawer !== candidates.drawer && after.drawer === candidates.drawer) {
    opened.push({ kind: 'drawer', id: candidates.drawer, ...(before.drawer ? { displaced: before.drawer } : {}) })
  }
  return opened
}

/** The record after a reveal: what was kept plus what the reveal opened, each once. */
export function mergeOpenings(keep: readonly RevealOpening[], opened: readonly RevealOpening[]): RevealOpening[] {
  const merged = [...keep]
  for (const opening of opened) if (!merged.some((known) => sameOpening(known, opening))) merged.push(opening)
  return merged
}

const DRAWER_ROOT = '[data-cut-app-root]'

export function isExpanded(element: Element | null): boolean {
  return element?.getAttribute('aria-expanded') === 'true'
}

export function readOpenWorld(selectors: readonly string[]): OpenWorld {
  const expandedOpeners = new Set(selectors.filter((selector) => isExpanded(document.querySelector(selector))))
  return { expandedOpeners, drawer: document.querySelector(DRAWER_ROOT)?.getAttribute('data-cut-drawer') ?? null }
}

/** A close ends ownership even if the person reopens the same control before the next reveal. */
export function watchOpenings(record: { current: readonly RevealOpening[] }): () => void {
  const observer = new MutationObserver((changes) => {
    if (!record.current.length) return
    const root = document.querySelector(DRAWER_ROOT)
    record.current = record.current.filter((opening) => {
      const element = opening.kind === 'menu' ? document.querySelector(opening.selector) : root
      const attribute = opening.kind === 'menu' ? 'aria-expanded' : 'data-cut-drawer'
      const value = opening.kind === 'menu' ? 'true' : opening.id
      return element?.getAttribute(attribute) === value && !changes.some((change) =>
        change.target === element && change.attributeName === attribute && change.oldValue === value,
      )
    })
  })
  observer.observe(document.documentElement, {
    subtree: true, childList: true, attributes: true,
    attributeFilter: ['aria-expanded', 'data-cut-drawer'], attributeOldValue: true,
  })
  return () => observer.disconnect()
}
