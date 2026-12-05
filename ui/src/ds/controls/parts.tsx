// Small parts every component of the controls family shares: the icon slot, the
// "label is cut off" measurement, the shortcut/name tooltip content, and the
// busy flag. Nothing here draws a sentence: names and texts come from the caller.

import { useCallback, useEffect, useLayoutEffect, useState, type ReactNode, type RefCallback } from 'react'
import { Spinner, type SpinnerSize } from '../base'

/** `busy`: true = the spinner takes the icon's place; 'quiet' = busy for the
 * hook (aria-busy, repeats ignored) but the icon stays: an optimistic toggle
 * (mute, solo) whose pressed state already shows the result must not flash a
 * spinner for a few milliseconds. */
export type BusyProp = boolean | 'quiet'
export const isBusy = (busy: BusyProp | undefined): boolean => busy === true || busy === 'quiet'
export const showsSpinner = (busy: BusyProp | undefined): boolean => busy === true

export type IconBox = 'sm' | 'md' | 'lg'

/** The fixed box an icon (any size the caller drew it at) is scaled to, so every
 * button of a size has the same icon and the spinner can take exactly its place. */
export function IconSlot({ box = 'md', busy, children }: { box?: IconBox; busy?: BusyProp; children?: ReactNode }) {
  const spinning = showsSpinner(busy)
  const spinner: SpinnerSize = box === 'sm' ? 'sm' : 'md'
  return (
    <span className={`ds-slot ds-slot--${box}`} aria-hidden="true" data-ds-slot="">
      {spinning ? <Spinner size={spinner} /> : children}
    </span>
  )
}

/** The text of a label that does not fit its box, or null while it fits. The
 * full text is then reachable as the control's tooltip (rule 7 of the overhaul:
 * a label that does not fit is cut with an ellipsis, never overflowing, and
 * never lost). Measured after every render and on every size change. */
export function useCutOffText<E extends HTMLElement>(enabled = true): [RefCallback<E>, string | null] {
  const [element, setElement] = useState<E | null>(null)
  const [text, setText] = useState<string | null>(null)
  const measure = useCallback(() => {
    if (!element || !enabled) return setText((prior) => (prior === null ? prior : null))
    const cut = element.scrollWidth > element.clientWidth + 1
    const full = cut ? (element.textContent ?? '').trim() : null
    setText((prior) => (prior === (full || null) ? prior : full || null))
  }, [element, enabled])
  useLayoutEffect(() => { measure() })
  useEffect(() => {
    if (!element || !enabled || typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver(measure)
    observer.observe(element)
    return () => observer.disconnect()
  }, [element, enabled, measure])
  return [setElement, text]
}

/** The tooltip content of a control: the caller's name text (or the cut-off
 * label) and its shortcut; null when there is nothing to say. `nameOnly`: the text is the control's own name (see the hook). */
export function tipOf(label: ReactNode | undefined, shortcut: string | undefined, nameOnly = false): { label?: ReactNode; shortcut?: string; nameOnly?: boolean } | null {
  if (label === undefined && shortcut === undefined) return null
  return { ...(label !== undefined ? { label } : {}), ...(shortcut !== undefined ? { shortcut } : {}), ...(nameOnly ? { nameOnly } : {}) }
}

/** A plain string child (the visible label), for naming the tooltip of a Button with a shortcut. */
export function plainText(node: ReactNode): string | undefined {
  if (typeof node === 'string') return node
  if (typeof node === 'number') return String(node)
  return undefined
}
