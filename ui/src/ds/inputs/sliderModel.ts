// The pure part of the Slider: where a pointer is in value terms, what a key does, how
// the two thumbs of a range keep order. No React, no DOM (ds-inputs-slider-model.test.ts).
// Keys follow the ARIA slider pattern: Left/Down and Right/Up one step (Shift x10),
// PageUp/PageDown x10, Home and End the ends.

import { clampTo, decimalsOf, roundTo } from './numberModel'

/** Where `value` sits between min and max, 0..1 (a flat range sits at 0). */
export function fractionOf(value: number, min: number, max: number): number {
  if (!(max > min)) return 0
  return Math.min(1, Math.max(0, (value - min) / (max - min)))
}

/** The value on the step grid (anchored at min) nearest to `raw`, inside min..max. */
export function snapValue(raw: number, min: number, max: number, step: number): number {
  const size = step > 0 ? step : (max - min) / 100 || 1
  const snapped = min + Math.round((raw - min) / size) * size
  return clampTo(roundTo(snapped, Math.max(decimalsOf(size), decimalsOf(min))), min, max)
}

/** The value under a pointer at `fraction` (0..1) along the track. */
export function valueAtFraction(fraction: number, min: number, max: number, step: number): number {
  return snapValue(min + Math.min(1, Math.max(0, fraction)) * (max - min), min, max, step)
}

/** The new value after a key, or null when the key is not a slider key. */
export function valueAfterKey(key: string, current: number, min: number, max: number, step: number, shift = false): number | null {
  const size = step > 0 ? step : (max - min) / 100 || 1
  const big = size * 10
  switch (key) {
    case 'ArrowRight': case 'ArrowUp': return snapValue(current + (shift ? big : size), min, max, step)
    case 'ArrowLeft': case 'ArrowDown': return snapValue(current - (shift ? big : size), min, max, step)
    case 'PageUp': return snapValue(current + big, min, max, step)
    case 'PageDown': return snapValue(current - big, min, max, step)
    case 'Home': return min
    case 'End': return max
    default: return null
  }
}

/** Which thumb a press at `value` should take: the nearest; on a tie the one on the side of the press. */
export function nearestThumb(values: readonly number[], value: number): number {
  let best = 0
  for (let i = 1; i < values.length; i += 1) {
    const here = Math.abs(values[i] - value)
    const there = Math.abs(values[best] - value)
    if (here < there || (here === there && value > values[best])) best = i
  }
  return best
}

/** `values` with thumb `index` moved to `value`, never past its neighbours. */
export function withThumb(values: readonly number[], index: number, value: number): number[] {
  const out = [...values]
  const low = index > 0 ? out[index - 1] : Number.NEGATIVE_INFINITY
  const high = index < out.length - 1 ? out[index + 1] : Number.POSITIVE_INFINITY
  out[index] = Math.min(high, Math.max(low, value))
  return out
}
