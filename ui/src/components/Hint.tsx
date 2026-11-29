// Hint: the extra words a person gets on hover or keyboard focus where the screen shows something that is not a
// shared control (a cut-off file name, a status word, a thumbnail, a swatch). It is the shared Tooltip
// (`useTooltip`) behind one small piece, so a screen never writes a native `title` attribute.
//
//   <Hint tip={asset.label} describe={false} className="assets__name">{asset.label}</Hint>      an element with a hint
//   const hint = useHint(text); <Select {...hint.props} />{hint.node}                                a shared control: spread the props, draw the node
//
// Rules:
// - A hint is EXTRA. The element keeps its own visible text or accessible name; a hint never replaces the only name of
//   an icon-only control (use IconButton `label` for that) and never explains why something is unavailable (that is the
//   greying contract: the rule's reason, drawn by the control).
// - `describe={false}` when the hint only repeats text the element already shows (the full text of a cut-off name):
//   a screen reader would read it twice. Default true: the hint becomes part of the element's description while it shows.
// - Empty text means no hint at all (the handlers stay inert).
// - The words are also on the element as `data-cut-hint` (read by agents and tests; never drawn).

import { createElement, type HTMLAttributes, type ReactNode, type Ref } from 'react'
import { composeHandlers, mergeIds, useMergedRefs, useTooltip, type TooltipHandle } from '../ds/base'
import type { Align, Side } from '../ds/base'
import { Badge, type BadgeProps } from '../ds/controls'

export interface HintOptions {
  side?: Side
  align?: Align
  /** Part of the element's description while the hint shows. Default true; false for a hint that repeats the shown text. */
  describe?: boolean
}

type HintText = string | null | undefined | false

/** The props to spread on the element (or on a shared control) and the tooltip node to render beside it. */
export function useHint(text: HintText, options: HintOptions = {}): { props: Pick<TooltipHandle['anchorProps'], 'ref' | 'onPointerEnter' | 'onPointerLeave' | 'onPointerDown' | 'onFocus' | 'onBlur' | 'onKeyDown'> & { 'aria-describedby'?: string; 'data-cut-hint'?: string }; node: ReactNode } {
  const tooltip = useTooltip({ label: text || undefined, side: options.side, align: options.align, describe: options.describe ?? true })
  // `data-cut-hint` carries the same words in the DOM for an agent or a test that reads the page (a native title did that
  // before); it is never drawn.
  return { props: { ...tooltip.anchorProps, 'aria-describedby': tooltip.describedBy, 'data-cut-hint': text || undefined }, node: tooltip.node }
}

type HintTag = 'span' | 'div' | 'strong' | 'b' | 'code' | 'dd' | 'p' | 'h3' | 'label' | 'button'

// `any`: the element is chosen by `as`, so a handler written for a div or a button type-checks the way it did before.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export interface HintProps extends HTMLAttributes<any>, HintOptions {
  /** The words of the hint. */
  tip: HintText
  /** The element to draw. Default span. */
  as?: HintTag
  ref?: Ref<HTMLElement>
  type?: 'button' | 'submit' | 'reset'
  value?: string | number
  [name: `data-${string}`]: string | number | boolean | undefined
}

export function Hint({ tip, as = 'span', side, align, describe, ref, children, ...rest }: HintProps) {
  const hint = useHint(tip, { side, align, describe })
  const merged = useMergedRefs<HTMLElement>(ref, hint.props.ref)
  const handlers: Record<string, unknown> = {}
  for (const name of ['onPointerEnter', 'onPointerLeave', 'onPointerDown', 'onFocus', 'onBlur', 'onKeyDown'] as const) {
    handlers[name] = composeHandlers((rest as Record<string, ((event: never) => void) | undefined>)[name], hint.props[name] as (event: never) => void)
  }
  return (
    <>
      {createElement(as, { ...rest, ...handlers, ref: merged, 'aria-describedby': mergeIds(rest['aria-describedby'], hint.props['aria-describedby']), 'data-cut-hint': hint.props['data-cut-hint'] }, children)}
      {hint.node}
    </>
  )
}

export interface HintBadgeProps extends BadgeProps {
  /** Extra words for the status word (what it measures, where it comes from). */
  tip?: string
}

/** A shared Badge with a hint: the shared tooltip, not the native `title`. */
export function HintBadge({ tip, ...rest }: HintBadgeProps) {
  const hint = useHint(tip)
  // Badge spreads its rest props on its span, a ref included (React 19 passes `ref` as a prop).
  const anchored = { ...hint.props } as BadgeProps
  return <><Badge {...anchored} {...rest} />{hint.node}</>
}
