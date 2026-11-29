// panels/Review/reviewConditions.ts — the pure facts behind the greying and
// hiding of the Review rail (DECISIONS.md D03..D98). One file so a unit test
// can read every condition without mounting a panel. Each function answers
// `true` only when the condition DEFINITELY holds (an unknown fact keeps the
// control usable: GREYING.md P6).

import type { OpRecord } from '../../lib/client'
import { mutatesTimeline } from '../../lib/ops'

export interface RowFacts {
  /** An applied edit that was already undone by a later edit.restore, or rejected. */
  undone: boolean
  /** The edit is itself an undo. */
  isRestore: boolean
  /** The edit changed the timeline (only those can be undone). */
  changesTimeline: boolean
  /** The newest undoable edit: the plain Undo works on it. */
  latest: boolean
}

export function rowFacts(op: OpRecord, restored: ReadonlySet<string>, tipOpId: string | null): RowFacts {
  return {
    undone: restored.has(op.op_id) || op.status === 'rejected',
    isRestore: op.verb === 'edit.restore',
    changesTimeline: mutatesTimeline(op.verb),
    latest: op.op_id === tipOpId,
  }
}

/** D16..D20: whether the plain x (Undo this edit) is drawn on a row. */
export function plainUndoShown(f: RowFacts): boolean {
  return !f.undone && !f.isRestore && f.changesTimeline
}

/** D19: drawn but greyed: an older edit (a later one exists). */
export function plainUndoNotLatest(f: RowFacts): boolean {
  return plainUndoShown(f) && !f.latest
}

/** D21..D23: whether "Undo (keep later edits)" is drawn: an older, applied, undoable edit. */
export function keepLaterUndoShown(op: OpRecord, f: RowFacts): boolean {
  return op.status === 'applied' && plainUndoShown(f) && !f.latest
}

/** D57: the captions check ran and found no caption cue at all. */
export function noCaptions(result: { cue_count?: number } | null | undefined): boolean {
  return !!result && result.cue_count === 0
}

/** D64, D73: no brand kit is saved in the project (only known once a project is open). */
export function noBrandKit(project: { brand?: unknown } | null | undefined): boolean {
  return !!project && !project.brand
}

/** D84: the chip is the only scope kind still selected. */
export function lastScopeKind(selected: ReadonlySet<string>, kind: string): boolean {
  return selected.size === 1 && selected.has(kind)
}

/** D91: how many distinct points can be compared (saved points plus the current edit). */
export function comparePointCount(checkpointIds: readonly string[], headOp: string | null, requested: readonly string[] = []): number {
  const ids = new Set<string>(checkpointIds)
  if (headOp) ids.add(headOp)
  for (const ref of requested) if (ref) ids.add(ref)
  return ids.size
}

/** D91: fewer than two points: nothing to compare yet. */
export function nothingToCompare(pointCount: number): boolean {
  return pointCount < 2
}

/** D62: the caption shift must be a whole number other than 0. */
export const SHIFT_ERROR = 'Enter a shift in milliseconds, other than 0.'
export function shiftIsInvalid(text: string): boolean {
  const n = Number(text.trim())
  return text.trim() === '' || !Number.isInteger(n) || n === 0
}

/** D69: every entry of the palette must be a hex colour. */
export const PALETTE_ERROR = 'Use hex colors like #ffffff, separated by commas.'
export function paletteIsInvalid(text: string): boolean {
  const items = text.split(/[\n,]/).map((s) => s.trim()).filter(Boolean)
  return items.some((c) => !/^#(?:[0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/i.test(c))
}

/** D70: sizes are whole numbers from 1 to 512 and the smallest is not above the largest. */
export const SIZE_ERROR = 'Enter a size from 1 to 512, smallest not above largest.'
export function sizesAreInvalid(minText: string, maxText: string): boolean {
  const parse = (t: string) => (t.trim() === '' ? null : Number(t))
  const lo = parse(minText)
  const hi = parse(maxText)
  const bad = (n: number | null) => n !== null && (!Number.isInteger(n) || n < 1 || n > 512)
  if (bad(lo) || bad(hi)) return true
  return lo !== null && hi !== null && lo > hi
}

/** D95: the same comparison point chosen twice. */
export const SAME_POINT_ERROR = 'Pick two different comparison points.'
