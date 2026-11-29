// The pure part of the Number field: reading what was typed, showing a value, the
// step a key or a drag makes, and what Enter or blur does with the text. No React,
// no DOM (ds-inputs-number-model.test.ts runs it in Node).
//
// Decisions (HANDOFF.md):
// - A decimal comma is read as a point (a Latvian keyboard types "0,5").
// - Text that is not a finished number ("", "-", ".", "1e") is not an edit: on Enter or
//   blur the field goes back to the last committed value and nothing is committed
//   (what PropertyRow does today).
// - A number outside min/max is CLAMPED (default, as the Inspector's rows do) or REJECTED
//   (`outOfRange: 'reject'`: nothing is committed, the field keeps the text and is marked
//   invalid, as the Record frame-rate field does).
// - `integer` mode: a typed fraction (2.5) never reaches the owner: the whole part (2) is previewed and committed (cut, not rounded: 2.5 is
//   not 3), the field shows its `errorText` while the draft is a fraction, and on Enter or blur the text becomes the whole part. Arrow keys
//   step whole (Alt does not make a tenth step).
// - Steps: Up/Down one step; Shift x10; Alt x0.1; PageUp/PageDown x10 (design 8.3).

export type OutOfRange = 'clamp' | 'reject'

/** Whole-number mode (`integer`): the fraction of a finished number never reaches the owner: the WHOLE PART does (2.5 -> 2, -2.5 -> -2). */
export const isFraction = (text: string): boolean => { const parsed = parseNumber(text); return parsed !== null && !Number.isInteger(parsed) }
const wholePart = (parsed: number, integer: boolean): number => (integer ? Math.trunc(parsed) : parsed)

/** Decimals needed to show a step (0.05 -> 2, 1 -> 0, 0.25 -> 2). */
export function decimalsOf(step: number): number {
  if (!Number.isFinite(step) || step <= 0 || Number.isInteger(step)) return 0
  const text = String(step)
  if (text.includes('e-')) return Math.min(12, Number(text.split('e-')[1]) + (text.split('e-')[0].split('.')[1]?.length ?? 0))
  return Math.min(12, text.split('.')[1]?.length ?? 0)
}

/** The number in `text`, or null when it is not a finished number. */
export function parseNumber(text: string): number | null {
  const trimmed = text.trim().replace(',', '.')
  if (!/^[+-]?(\d+\.?\d*|\.\d+)$/.test(trimmed)) return null
  const value = Number(trimmed)
  return Number.isFinite(value) ? value : null
}

export const clampTo = (value: number, min?: number, max?: number): number => {
  let out = value
  if (typeof min === 'number' && out < min) out = min
  if (typeof max === 'number' && out > max) out = max
  return out
}

export const inRange = (value: number, min?: number, max?: number): boolean => clampTo(value, min, max) === value

/** Round to the field's precision (0.1 + 0.2 shows 0.3, never 0.30000000000000004). */
export const roundTo = (value: number, precision: number): number => Number(value.toFixed(precision))

export function formatNumber(value: number | null | undefined, precision: number): string {
  return typeof value === 'number' && Number.isFinite(value) ? value.toFixed(precision) : ''
}

export interface StepModifiers { shift?: boolean; alt?: boolean }

/** The size of one press or one pixel of dragging: step, x10 with Shift, x0.1 with Alt. */
export function stepSize(step: number, modifiers: StepModifiers = {}): number {
  return step * (modifiers.shift ? 10 : modifiers.alt ? 0.1 : 1)
}

/** The value after a step in `direction` (+1 / -1); `pages` = a PageUp / PageDown (x10). */
export function steppedValue(current: number, direction: 1 | -1, step: number, precision: number, modifiers: StepModifiers & { page?: boolean } = {}, min?: number, max?: number): number {
  const size = stepSize(step, modifiers) * (modifiers.page ? 10 : 1)
  // Alt (x0.1) may need one more decimal than the field shows; the result is rounded to the field's precision.
  return clampTo(roundTo(current + direction * size, precision), min, max)
}

/** The value after dragging a label `deltaPx` pixels from `start` (one pixel = one step). */
export function scrubbedValue(start: number, deltaPx: number, step: number, precision: number, modifiers: StepModifiers = {}, min?: number, max?: number): number {
  return clampTo(roundTo(start + Math.round(deltaPx) * stepSize(step, modifiers), precision), min, max)
}

export type CommitDecision =
  | { kind: 'commit'; value: number }
  | { kind: 'revert' }
  | { kind: 'reject'; value: number }

/** What Enter or blur does with the typed text. */
export function decideCommit(text: string, precision: number, outOfRange: OutOfRange, min?: number, max?: number, integer = false): CommitDecision {
  const parsed = parseNumber(text)
  if (parsed === null) return { kind: 'revert' }
  const whole = wholePart(parsed, integer)
  if (inRange(whole, min, max)) return { kind: 'commit', value: roundTo(whole, precision) }
  if (outOfRange === 'reject') return { kind: 'reject', value: whole }
  return { kind: 'commit', value: roundTo(clampTo(whole, min, max), precision) }
}

/** The value a live preview may report while typing: a finished number inside the range (clamped in clamp mode). */
export function previewValue(text: string, precision: number, outOfRange: OutOfRange, min?: number, max?: number, integer = false): number | null {
  const parsedText = parseNumber(text)
  if (parsedText === null) return null
  const parsed = wholePart(parsedText, integer)
  if (inRange(parsed, min, max)) return roundTo(parsed, precision)
  return outOfRange === 'reject' ? null : roundTo(clampTo(parsed, min, max), precision)
}
