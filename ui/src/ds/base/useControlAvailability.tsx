// useControlAvailability: how EVERY shared control wires `availability` and
// `busy` (GREYING.md section 6, DS 5.1 and 5.2). One call per control; the
// component spreads `props` on its interactive element and renders `tooltip`
// (anywhere) and `reason` (where its inline or menu line belongs).
//
//   const av = useControlAvailability({ availability, busy, reason: 'tooltip', tip: { label, shortcut } }, { ...rest, ref, onClick })
//   return <><button {...av.props} className={cx('ds-btn', className)}>{busy ? <Spinner /> : icon}{children}</button>{av.reason}{av.tooltip}</>
// Render the tooltip and the reason BESIDE the interactive element, not inside it (inside a <button> the
// tooltip would become part of its React tree: its events would reach the button's handlers).
//
// In: the control's answer (from useControl or a group), its own busy work,
// where its reason shows, and EVERY native prop the caller gave (they pass
// through; only the action handlers are gated and the handlers the tooltip
// also needs are composed, so no caller handler is lost).
// Out: the element props (the shared attributes of availabilityProps plus the
// tooltip's anchor handlers and the merged ref), `blocked` for the component's
// own gestures (or `guard(fn)`), the tooltip node and the reason node.
//
// Reason places (DS 5.1.4):
//   tooltip  dense toolbars and icon buttons: the reason is the control's
//            tooltip (variant reason) on hover and keyboard focus, opened at once
//            when an activation is refused. No next step (a tooltip holds no control).
//   inline   forms, dialogs, panels, cards: a Reason line (`reason`) the
//            component draws next to the control; `onNext` offers the rule's step.
//   menu     menu items: the reason as the item's second line (`reason`).
//   group    automatic inside a greyed AvailabilityGroup: the group's line is
//            the reason; the control only points to it.
// A refused activation shows the reason: the tooltip opens; an inline, menu or
// group line that is on screen already shows it; when it is not (scrolled
// away, not drawn), the app's announcement says it (announceReason).

import { useCallback, useMemo, type ReactNode, type Ref, type RefCallback } from 'react'
import { announceReason } from '../../lib/availability/controlRegistry'
import { greyedPart, groupReasonId } from '../../lib/availability/greyRules'
import type { ControlAnswer, GreyAnswer } from '../../lib/availability/types'
import { availabilityProps, type AvailabilityAttributes, type ControlKind } from './availability'
import { composeHandlers, mergeIds, useMergedRefs, useStableId } from './cx'
import { visiblePart } from './position'
import { ReasonLine, type ReasonNext } from './ReasonLine'
import { ariaKeyShortcuts, useTooltip, type TipContent } from './Tooltip'
import { clipBoxes } from './useFloatingPosition'

export type ReasonPlace = 'tooltip' | 'inline' | 'menu' | 'group'

export interface ControlAvailabilityOptions {
  availability?: ControlAnswer
  busy?: boolean
  /** Where the reason shows; default tooltip. Inside a greyed group: group. */
  reason?: Exclude<ReasonPlace, 'group'>
  /** action (default): Enter / Space act. text: typed text (readOnly while blocked). value: a slider, list box, stepper. */
  kind?: ControlKind
  /** More keys that act or change the value (a number field adds ArrowUp, ArrowDown, PageUp, PageDown to text). */
  editKeys?: readonly string[]
  /** The control's label tooltip (name + shortcut); also shown above a reason. `nameOnly`: the tooltip only repeats the
   * accessible name (and the shortcut), so it stays out of aria-describedby (the shortcut goes to aria-keyshortcuts);
   * a greyed control's reason is always described. */
  tip?: (Omit<TipContent, 'reason'> & { nameOnly?: boolean }) | null
  /** inline place: offer the rule's next step on the line (ReasonLine onNext). */
  onNext?: ReasonNext
  /** Controlled tooltip state, for the sheet and tests only. */
  tipOpen?: boolean
}

type ElementProps<E> = { ref?: Ref<E>; 'aria-describedby'?: string; [name: string]: unknown }

export interface ControlAvailability<P> {
  /** Spread on the interactive element (after nothing else: it holds the caller's props). */
  props: Omit<P, 'ref'> & AvailabilityAttributes & { ref: RefCallback<HTMLElement> }
  /** Greyed or busy: the component's own gestures (a drag, a wheel) must not act. */
  blocked: boolean
  greyed: GreyAnswer | null
  /** Wrap a component-internal handler: runs it when ready, explains when greyed, does nothing while busy. */
  guard<A extends unknown[]>(run: (...args: A) => void): (...args: A) => void
  /** Show the reason now (what a refused activation does). */
  explain(): void
  /** The tooltip (label or reason); render it anywhere inside the component. */
  tooltip: ReactNode
  /** The inline Reason line or the menu second line; null for the other places. */
  reason: ReactNode
  /** The id of this control's own reason element while greyed (not in a group). */
  reasonId: string | undefined
}

/** Can the person see the element now: drawn, and not scrolled out of the
 * window or out of a scrolling panel? (An inline or group line in sight already
 * explains; one scrolled away cannot, so the announcement says it.) */
export function isShown(element: Element | null): boolean {
  if (!element || !element.isConnected) return false
  const rect = element.getBoundingClientRect()
  if (rect.width === 0 && rect.height === 0) return false
  const seen = visiblePart({ left: rect.left, top: rect.top, width: rect.width, height: rect.height }, clipBoxes(element))
  return seen !== null && seen.width > 0 && seen.height > 0
}

/** Where the reason of this answer is shown. */
export function reasonPlaceOf(answer: ControlAnswer | undefined, requested: Exclude<ReasonPlace, 'group'> = 'tooltip'): ReasonPlace {
  return answer && answer.state !== 'ready' && answer.group ? 'group' : requested
}

export function useControlAvailability<P extends ElementProps<HTMLElement>>(
  options: ControlAvailabilityOptions,
  callerProps: P,
): ControlAvailability<P> {
  const { availability, busy = false, kind = 'action', editKeys, tip = null, onNext, tipOpen } = options
  const greyed = availability ? greyedPart(availability) : null
  const place = reasonPlaceOf(availability, options.reason)
  const group = availability && availability.state !== 'ready' ? availability.group : undefined
  const lineId = useStableId('ds-reason')
  const tooltip = useTooltip({
    label: tip?.label,
    shortcut: tip?.shortcut,
    side: tip?.side,
    align: tip?.align,
    reason: greyed && place === 'tooltip' ? greyed.reason : undefined,
    keepMounted: Boolean(greyed && place === 'tooltip'),
    open: tipOpen,
    describe: !(tip?.nameOnly) || Boolean(greyed && place === 'tooltip'),
  })
  const reasonId = greyed ? (place === 'tooltip' ? tooltip.id : place === 'group' ? undefined : lineId) : undefined

  const showReason = tooltip.show
  const explainGrey = useCallback((grey: GreyAnswer) => {
    if (place === 'tooltip') return showReason()
    const lineElement = typeof document === 'undefined' || typeof document.getElementById !== 'function'
      ? null
      : document.getElementById(place === 'group' && group ? groupReasonId(group) : lineId)
    if (!isShown(lineElement)) announceReason(grey)
  }, [place, group, lineId, showReason])

  const { ref: callerRef, ...rest } = callerProps
  const ref = useMergedRefs<HTMLElement>(callerRef as Ref<HTMLElement> | undefined, tooltip.anchorProps.ref)
  const anchor = tooltip.anchorProps
  const composed: Record<string, unknown> = { ...rest }
  for (const name of ['onPointerEnter', 'onPointerLeave', 'onPointerDown', 'onFocus', 'onBlur'] as const) {
    composed[name] = composeHandlers(rest[name] as ((event: never) => void) | undefined, anchor[name] as (event: never) => void)
  }
  const gated = availabilityProps(availability, composed, {
    busy,
    kind,
    editKeys,
    describedBy: mergeIds(rest['aria-describedby'] as string | undefined, !greyed || place !== 'tooltip' ? tooltip.describedBy : undefined),
    reasonId,
    explain: explainGrey,
  })
  if (tip?.nameOnly && tip.shortcut && rest['aria-keyshortcuts'] === undefined) {
    const keys = ariaKeyShortcuts(tip.shortcut)
    if (keys) gated['aria-keyshortcuts'] = keys
  }
  // The tooltip hides on Escape whatever the gate decides about the key.
  gated.onKeyDown = composeHandlers(anchor.onKeyDown as (event: never) => void, gated.onKeyDown as ((event: never) => void) | undefined)

  const blocked = Boolean(greyed) || busy
  const guard = useCallback(<A extends unknown[]>(run: (...args: A) => void) => (...args: A) => {
    if (greyed) explainGrey(greyed)
    else if (!busy) run(...args)
  }, [greyed, busy, explainGrey])
  const explain = useCallback(() => { if (greyed) explainGrey(greyed) }, [greyed, explainGrey])

  const reason = useMemo(() => {
    if (!greyed) return null
    if (place === 'inline') return <ReasonLine answer={greyed} id={lineId} onNext={onNext} />
    if (place === 'menu') {
      // aria-hidden keeps it out of the item's NAME; aria-describedby still reads it as the description.
      return <span id={lineId} className="ds-reason ds-reason--menu" aria-hidden="true" data-cut-availability-reason="" data-cut-availability-rule={greyed.rule}>{greyed.reason}</span>
    }
    return null
  }, [greyed, place, lineId, onNext])

  return {
    props: { ...(gated as Omit<P, 'ref'> & AvailabilityAttributes), ref },
    blocked,
    greyed,
    guard,
    explain,
    tooltip: tooltip.node,
    reason,
    reasonId,
  }
}
