// ScrollArea (design "Scroll area"): every region that scrolls has ONE owner of the scroll and one thin
// scrollbar (the .ds-scroll class). The component adds what the class cannot: a region that scrolls and
// holds nothing focusable must be reachable by keyboard so a person without a mouse can read the rest
// (WCAG 2.1.1). It gets tabindex="0", role="region" and a name ONLY then: when its content is taller
// (or wider) than the box AND no focusable element inside already lets the keyboard in. A region that
// does not overflow is not a tab stop; one with a focusable child is not made a second one.
//
//   <ScrollArea label="Project facts">...</ScrollArea>        name for the keyboard stop
//   <ScrollArea labelledBy="panel-title-1">...</ScrollArea>    or the id of a visible title
// With neither, the region still scrolls with the mouse and with the focusable children it has; it is
// not made a tab stop (a stop without a name is worse than none): give every ScrollArea a name.
// The name is written only while the region is a stop (or the caller gave it a role): a name on a plain
// generic box is not allowed by ARIA.
// Where only the class is needed (a list inside a panel that already owns the scroll), write className="ds-scroll".

import { useEffect, useRef, useState, type HTMLAttributes, type ReactNode, type Ref } from 'react'
import { cx, useMergedRefs } from '../base'

export type ScrollAxis = 'y' | 'x' | 'both'

export interface ScrollAreaProps extends HTMLAttributes<HTMLDivElement> {
  ref?: Ref<HTMLDivElement>
  axis?: ScrollAxis
  /** The accessible name of the region when it becomes a keyboard stop. */
  label?: string
  labelledBy?: string
  children?: ReactNode
}

export const FOCUSABLE =
  'a[href],button:not([disabled]),input:not([disabled]):not([type="hidden"]),select:not([disabled]),textarea:not([disabled]),' +
  '[tabindex]:not([tabindex="-1"]),[contenteditable="true"],summary,[role="button"][tabindex]'

/** The rule, pure: a keyboard stop is needed when the content overflows and nothing inside takes the keyboard. */
export function needsKeyboardStop(overflowing: boolean, hasFocusableChild: boolean): boolean {
  return overflowing && !hasFocusableChild
}

export function ScrollArea({ axis = 'y', label, labelledBy, className, children, ref, tabIndex, role, ...rest }: ScrollAreaProps) {
  const own = useRef<HTMLDivElement | null>(null)
  const merged = useMergedRefs<HTMLDivElement>(ref, own)
  const [stop, setStop] = useState(false)
  const named = Boolean(label || labelledBy || rest['aria-label'] || rest['aria-labelledby'])

  useEffect(() => {
    const element = own.current
    if (!element) return
    const measure = () => {
      const tall = axis !== 'x' && element.scrollHeight > element.clientHeight + 1
      const wide = axis !== 'y' && element.scrollWidth > element.clientWidth + 1
      const hasFocusable = element.querySelector(FOCUSABLE) !== null
      setStop(needsKeyboardStop(tall || wide, hasFocusable))
    }
    measure()
    const resize = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(measure)
    resize?.observe(element)
    const change = typeof MutationObserver === 'undefined' ? null : new MutationObserver(measure)
    change?.observe(element, { childList: true, subtree: true, attributes: true, attributeFilter: ['tabindex', 'disabled', 'hidden'] })
    return () => { resize?.disconnect(); change?.disconnect() }
  }, [axis])

  const keyboardStop = stop && named
  return (
    <div
      {...rest}
      ref={merged}
      className={cx('ds-scroll', axis !== 'both' && `ds-scroll--${axis}`, className)}
      data-ds-scroll-stop={keyboardStop ? '' : undefined}
      tabIndex={tabIndex ?? (keyboardStop ? 0 : undefined)}
      role={role ?? (keyboardStop ? 'region' : undefined)}
      aria-label={keyboardStop || role ? (label ?? rest['aria-label']) : undefined}
      aria-labelledby={keyboardStop || role ? (labelledBy ?? rest['aria-labelledby']) : undefined}
    >
      {children}
    </div>
  )
}
