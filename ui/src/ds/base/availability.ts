// The availability layer of the greying contract (GREYING.md section 6), pure part:
// what a greyed or busy control puts on its interactive element and how it
// refuses to act. ONE definition, used by useControlAvailability
// (./useControlAvailability.tsx), the shared components' hook.
// Its unit test checks it.
//
// Greyed (a not-now or busy ANSWER from the rules): aria-disabled (never the
// disabled attribute: the control stays focusable so it can explain itself),
// aria-describedby to the reason and to the group's line, data-cut-availability
// and data-cut-availability-rule; the action handlers are not called and
// `explain` runs instead; Enter and Space explain, they never act; a refused
// click or key does not bubble on to a row or the editor (a disabled control's
// never would); typed text is readOnly.
// Busy (the control's OWN work, the `busy` prop): aria-busy; the action handlers
// are not called (repeats are ignored); nothing is announced, because the
// control already shows its spinner and its progressive label.
//
// Imports only leaf modules of lib/availability (never its index or
// Greying.tsx, which imports this file).

import type { KeyboardEvent } from 'react'
import { announceReason } from '../../lib/availability/controlRegistry'
import { greyedPart, groupReasonId } from '../../lib/availability/greyRules'
import type { AvailabilityAnswer, ControlAnswer, GreyAnswer } from '../../lib/availability/types'
import { mergeIds } from './cx'

/** The handlers that run a control's action. While greyed or busy they are
 * never called. Every other handler (focus, hover, pointer down, context menu)
 * runs as before: an action a component starts on a press (a drag, a select on
 * mouse down) goes through `guard()` of useControlAvailability. */
export const ACTION_HANDLERS = [
  'onClick', 'onDoubleClick', 'onAuxClick', 'onMouseUp', 'onPointerUp',
  'onChange', 'onInput', 'onBeforeInput', 'onPaste', 'onCut', 'onDrop', 'onSubmit',
] as const
export type ActionHandlerName = typeof ACTION_HANDLERS[number]

/** What a refused handler does. explain: the person tried to act (click, paste,
 * cut, drop, submit). swallow: the click, key press or press that caused it
 * already explained. stop: the event also stops bubbling, as a disabled control's
 * would never reach its row or the editor (a row's onClick, the editor's keys);
 * pointer and mouse UP keep bubbling, because a drag that ends over the control
 * still has to end. */
const REFUSES: Record<ActionHandlerName, { explain: boolean; stop: boolean; prevent: boolean }> = {
  onClick: { explain: true, stop: true, prevent: true },
  onDoubleClick: { explain: false, stop: true, prevent: true },
  onAuxClick: { explain: false, stop: true, prevent: true },
  onMouseUp: { explain: false, stop: false, prevent: false },
  onPointerUp: { explain: false, stop: false, prevent: false },
  onChange: { explain: false, stop: false, prevent: false },
  onInput: { explain: false, stop: false, prevent: false },
  onBeforeInput: { explain: false, stop: false, prevent: true },
  onPaste: { explain: true, stop: false, prevent: true },
  onCut: { explain: true, stop: false, prevent: true },
  onDrop: { explain: true, stop: false, prevent: true },
  onSubmit: { explain: true, stop: false, prevent: true },
}

/** action: a button, tab, switch, checkbox, menu item, list option (Enter and
 * Space activate). text: typed text (text field, number field, textarea): the
 * keys that type or delete, and Enter, explain; the caret keys still move, and
 * the element gets readOnly while blocked, so paste, drop, IME and every other
 * route cannot change it either. value: a value moved by keys (slider, a list
 * box, a stepper): Enter, Space, the arrows, Home, End, PageUp and PageDown explain. */
export type ControlKind = 'action' | 'text' | 'value'

const KEYS: Record<ControlKind, readonly string[]> = {
  action: ['Enter', ' '],
  text: ['Enter', 'Backspace', 'Delete'],
  value: ['Enter', ' ', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Home', 'End', 'PageUp', 'PageDown'],
}

export interface AvailabilityAttributes {
  'aria-disabled'?: true
  'aria-describedby'?: string
  'aria-busy'?: true
  'data-cut-availability'?: 'not-now' | 'busy'
  'data-cut-availability-rule'?: string
}

type Handler = (event: never) => void
type HandlerMap = { [name: string]: unknown }

export interface AvailabilityPropsOptions {
  busy?: boolean
  kind?: ControlKind
  /** More keys that act or change the value (a number field adds ArrowUp, ArrowDown, PageUp, PageDown to text). */
  editKeys?: readonly string[]
  /** The caller's own aria-describedby (kept first). */
  describedBy?: string
  /** The id of the element that shows THIS control's reason while greyed (its
   * tooltip, its inline line or its menu second line); not used in a group. */
  reasonId?: string
  /** Shows the reason when an activation is refused. Default: the app's
   * announcement (announceReason: the shared action notice). */
  explain?: (grey: GreyAnswer) => void
}

/** A key that types a character: no Ctrl or Cmd, except AltGr (Ctrl+Alt on
 * Windows), which types letters such as ā, č, š. Option on macOS types too. */
function isPrintable(event: KeyboardEvent): boolean {
  if (event.key.length !== 1) return false
  if (!event.ctrlKey && !event.metaKey) return true
  return typeof event.getModifierState === 'function' && event.getModifierState('AltGraph')
}

/** True when this key press would act (action), type (text) or move the value (value). */
export function isActivationKey(event: KeyboardEvent, kind: ControlKind = 'action', editKeys: readonly string[] = []): boolean {
  if (KEYS[kind].includes(event.key) || editKeys.includes(event.key)) return true
  return kind === 'text' && isPrintable(event)
}

/** The props for the control's interactive element: the caller's `handlers`
 * (every native prop may pass through here), gated, plus the availability
 * attributes. Ready and not busy: the handlers unchanged (aria-describedby
 * merged when given). */
export function availabilityProps<H extends HandlerMap>(
  answer: ControlAnswer | AvailabilityAnswer | undefined,
  handlers: H,
  options: AvailabilityPropsOptions = {},
): H & AvailabilityAttributes & { title?: string; readOnly?: true } {
  const grey = answer ? greyedPart(answer) : null
  const busy = options.busy === true
  const describedBy = mergeIds(options.describedBy)
  if (!grey && !busy) return describedBy ? { ...handlers, 'aria-describedby': describedBy } : { ...handlers }

  const explain = () => { if (grey) (options.explain ?? announceReason)(grey) }
  const group = grey && answer && 'group' in answer && typeof answer.group === 'string' ? answer.group : undefined
  const kind = options.kind ?? 'action'
  type Refusable = { preventDefault?: () => void; stopPropagation?: () => void }
  const out: HandlerMap = { ...handlers }
  // A greyed control replaces the native disabled attribute; both together would be a dead control.
  if (grey) delete out.disabled
  for (const name of ACTION_HANDLERS) {
    const refuse = REFUSES[name]
    // Click always (it explains even without a handler of the caller); typed text also refuses
    // paste, cut, drop and before-input without one.
    const always = name === 'onClick' || (kind === 'text' && ['onPaste', 'onCut', 'onDrop', 'onBeforeInput'].includes(name))
    if (!always && typeof handlers[name] !== 'function') continue
    out[name] = (event?: Refusable) => {
      if (refuse.prevent) event?.preventDefault?.()
      if (refuse.stop) event?.stopPropagation?.()
      if (refuse.explain) explain()
    }
  }
  const theirKeyDown = handlers.onKeyDown as Handler | undefined
  out.onKeyDown = (event: KeyboardEvent) => {
    if (isActivationKey(event, kind, options.editKeys)) {
      event.preventDefault()
      event.stopPropagation()
      explain()
      return
    }
    theirKeyDown?.(event as never)
  }
  // Some engines (and custom widgets) activate on key UP: the same keys are taken there, silently.
  const theirKeyUp = handlers.onKeyUp as Handler | undefined
  out.onKeyUp = (event: KeyboardEvent) => {
    if (isActivationKey(event, kind, options.editKeys)) {
      event.preventDefault()
      event.stopPropagation()
      return
    }
    theirKeyUp?.(event as never)
  }
  if (kind === 'text') out.readOnly = true
  const ids = mergeIds(describedBy, grey && !group ? options.reasonId : undefined, group ? groupReasonId(group) : undefined)
  return {
    ...(out as H),
    ...(grey ? {
      'aria-disabled': true as const,
      'data-cut-availability': grey.state,
      'data-cut-availability-rule': grey.rule,
    } : {}),
    ...(busy ? { 'aria-busy': true as const } : {}),
    ...(ids ? { 'aria-describedby': ids } : {}),
  }
}
