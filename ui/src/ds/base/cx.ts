// Tiny helpers every shared component uses: class joining, DOM ids, merged refs,
// merged id lists (aria-describedby / aria-labelledby) and composed handlers.
// No dependency beyond React.

import { useCallback, useId, type Ref, type RefCallback } from 'react'

type ClassPart = string | false | null | undefined

/** Join class names; falsy parts are skipped. Returns undefined when nothing is
 * left, so React writes no empty `class=""`. A component appends the caller's
 * `className` last: `cx('ds-btn', `ds-btn--${size}`, className)`. */
export function cx(...parts: ClassPart[]): string | undefined {
  const joined = parts.filter(Boolean).join(' ')
  return joined || undefined
}

/** Join id lists (each part may itself hold several ids separated by spaces),
 * dropping empties and repeats, keeping the first order. For aria-describedby
 * and aria-labelledby: the caller's own ids first, then the component's. */
export function mergeIds(...parts: Array<string | false | null | undefined>): string | undefined {
  const seen: string[] = []
  for (const part of parts) {
    if (!part) continue
    for (const id of part.split(/\s+/)) if (id && !seen.includes(id)) seen.push(id)
  }
  return seen.length ? seen.join(' ') : undefined
}

/** A DOM id that is stable for the component's life and safe in a CSS selector
 * (React's useId holds characters such as colons). */
export function useStableId(prefix: string): string {
  return `${prefix}-${useId().replace(/[^a-zA-Z0-9_-]/g, '')}`
}

/** One ref callback that feeds every given ref (object or callback, React 19
 * cleanup-returning callbacks included). */
export function mergeRefs<T>(...refs: Array<Ref<T> | undefined | null>): RefCallback<T> {
  return (value: T | null) => {
    const cleanups = refs.map((ref) => {
      if (typeof ref === 'function') {
        const cleanup = ref(value)
        return typeof cleanup === 'function' ? cleanup : () => { ref(null) }
      }
      if (ref) {
        ref.current = value
        return () => { ref.current = null }
      }
      return null
    })
    return () => { for (const cleanup of cleanups) cleanup?.() }
  }
}

/** mergeRefs with a stable identity while the refs stay the same (a new ref
 * callback on every render would detach and attach the element each time). */
export function useMergedRefs<T>(...refs: Array<Ref<T> | undefined | null>): RefCallback<T> {
  // The refs themselves are the dependency list.
  return useCallback(mergeRefs(...refs), refs)
}

/** Call the caller's handler first, then the component's own. The component's
 * part always runs (a tooltip must hide even when the caller prevented the
 * default); it can read `event.defaultPrevented` itself when that matters. */
export function composeHandlers<E>(
  theirs: ((event: E) => void) | undefined,
  ours: ((event: E) => void) | undefined,
): ((event: E) => void) | undefined {
  if (!theirs) return ours
  if (!ours) return theirs
  return (event: E) => {
    theirs(event)
    ours(event)
  }
}
