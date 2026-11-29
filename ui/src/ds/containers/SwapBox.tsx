// SwapBox: a place that can show ONE SENTENCE (and its starting action) instead of the controls it
// normally holds, WITHOUT changing size, so its neighbours do not move (GREYING.md P4 and P5: "a strip
// that gives way to its sentence keeps its size and its neighbours do not move").
//
//   <SwapBox replacement={noClip ? <ReasonLine answer={grey} /> : undefined}>...controls...</SwapBox>
//
// While `replacement` is absent the box draws its children and remembers how tall they are (a resize
// observer; the number lives in a ref, nothing re-renders). While `replacement` is given it draws that
// instead, in a box at least as tall as the children were: the controls are not drawn (the group
// contract "blocked=replace"), the place keeps its height. The first time a box is replaced before it
// ever drew its controls there is nothing to keep, and the replacement sets the height.
// Width is the parent's: a block box in a column, or a flex child that grows.
// Used by Panel (toolbar strip) and Disclosure (body); a package may use it for any other strip.

import { useLayoutEffect, useRef, type HTMLAttributes, type ReactNode, type Ref } from 'react'
import { cx, useMergedRefs } from '../base'

export interface SwapBoxProps extends Omit<HTMLAttributes<HTMLDivElement>, 'children'> {
  ref?: Ref<HTMLDivElement>
  /** The sentence (usually a ReasonLine, with its action) drawn instead of the children. */
  replacement?: ReactNode
  children?: ReactNode
}

export function SwapBox({ replacement, children, className, ref, style, ...rest }: SwapBoxProps) {
  const own = useRef<HTMLDivElement | null>(null)
  const kept = useRef(0)
  const merged = useMergedRefs<HTMLDivElement>(ref, own)
  const replaced = replacement !== undefined && replacement !== null && replacement !== false

  useLayoutEffect(() => {
    const element = own.current
    if (!element || replaced) return
    kept.current = element.getBoundingClientRect().height
    if (typeof ResizeObserver === 'undefined') return
    const watch = new ResizeObserver(() => { kept.current = element.getBoundingClientRect().height })
    watch.observe(element)
    return () => watch.disconnect()
  }, [replaced])

  return (
    <div
      {...rest}
      ref={merged}
      className={cx('ds-swap', className)}
      data-ds-swap={replaced ? 'replaced' : 'content'}
      // data-driven geometry: the height the controls had (ds-allow: inline size, measured at run time)
      style={replaced && kept.current > 0 ? { ...style, minHeight: kept.current } : style}
    >
      {replaced ? replacement : children}
    </div>
  )
}
