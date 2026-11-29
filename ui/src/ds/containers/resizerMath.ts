// The arithmetic of a keyboard-resizable splitter, pure so a test can drive it without a browser.
// A splitter sits between two regions. `value` is the SIZE of the region it resizes (a width, a height, in
// the caller's unit, usually px); the keys move the LINE on the screen, and the region grows or shrinks
// with it. Whether moving the line forward makes the region bigger depends on which side the region is on:
//   - the region BEFORE the line (left of a vertical line, above a horizontal one): forward = bigger;
//   - the region AFTER the line (the right rail, the timeline under its line): forward = smaller, so the
//     caller sets `invert`.
// Home goes to the smallest size, End to the largest, whatever `invert` says (as the window-splitter
// pattern of the ARIA authoring practices has it).

export type Axis = 'x' | 'y'

export const RESIZE_STEP = 8
export const RESIZE_STEP_LARGE = 32

export interface StepInput {
  key: string
  shiftKey?: boolean
  axis: Axis
  value: number
  min: number
  max: number
  invert?: boolean
  step?: number
  largeStep?: number
}

export const clampSize = (value: number, min: number, max: number): number => Math.min(max, Math.max(min, value))

/** The next size for a key, or null when the key is not a splitter key or nothing would change. */
export function resizeByKey(input: StepInput): number | null {
  const { key, axis, value, min, max, invert = false, shiftKey = false, step = RESIZE_STEP, largeStep = RESIZE_STEP_LARGE } = input
  let next: number
  if (key === 'Home') next = min
  else if (key === 'End') next = max
  else {
    const forward = axis === 'x' ? 'ArrowRight' : 'ArrowDown'
    const backward = axis === 'x' ? 'ArrowLeft' : 'ArrowUp'
    if (key !== forward && key !== backward) return null
    const line = key === forward ? 1 : -1
    next = value + (invert ? -line : line) * (shiftKey ? largeStep : step)
  }
  next = clampSize(next, min, max)
  return next === value ? null : next
}
