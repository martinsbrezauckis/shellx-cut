// The shared Reason line (design contract "Reason line", place (a) of DS 5.1.4):
// the one sentence that says why a control or a group cannot run now, drawn
// next to it, plus the rule's next step when the place offers it.
//
// The next step (GREYING.md section 5): a rule may name one step
// (`answer.next.label` = the words on it). The line draws it ONLY when the
// place asks with `onNext`, because a drawn step is a new control that needs its
// own UI test and native-sweep row (the lane that offers the first labelled
// step adds both). Without `onNext` the step stays data for the agent
// (data-cut-availability-next-*, ui.state.controls), as before wave 1.
//   onNext={() => unlockTrack(track.id)}   the place knows THIS track: it runs the step
//   onNext="surface"                       open the rule's ui.open surface (answer.next.surface)
// It is a real <button> in the sentence's flow, after the sentence (it performs
// an action; a link would promise navigation): it wraps like a word, so the line
// still reads as one sentence, and it is reached by Tab right after the control.

import { Info } from 'lucide-react'
import type { GreyAnswer } from '../../lib/availability/types'
import { cx } from './cx'

/** The app's existing route that opens a ui.open surface (app/useAppSurfaceEvents.ts
 * listens; ds-base-reason.test.ts asserts it still does). */
export const OPEN_SURFACE_EVENT = 'cut:open-ui-surface'

export type ReasonNext = (() => void) | 'surface'

export interface ReasonLineProps {
  answer: GreyAnswer
  /** The control's or group's aria-describedby target. */
  id?: string
  /** Set when this line is the group's sentence (AvailabilityGroup). */
  group?: string
  /** Offer the rule's next step as a button (see the file comment). */
  onNext?: ReasonNext
  /** Appended to `ds-reason`. */
  className?: string
  /** TEMPORARY for unmigrated places: the place keeps its own look (this class
   * only: no ds-reason class, no glyph, no step), exactly the markup it had
   * before the shared line. Removed when the place moves onto the shared line. */
  legacyClassName?: string
}

/** The step to draw, or null: only when the place offers it AND the rule names
 * the words; 'surface' needs the rule's surface. */
export function reasonStep(answer: GreyAnswer, onNext: ReasonNext | undefined): { label: string; run: () => void } | null {
  const next = answer.next
  if (!onNext || !next?.label) return null
  if (onNext === 'surface') {
    const surface = next.surface
    if (!surface) return null
    return { label: next.label, run: () => { document.dispatchEvent(new CustomEvent(OPEN_SURFACE_EVENT, { detail: { id: surface } })) } }
  }
  return { label: next.label, run: onNext }
}

export function ReasonLine({ answer, id, group, onNext, className, legacyClassName }: ReasonLineProps) {
  // These attributes are read by ui.state, the greying tests and the availability check.
  const data = {
    'data-cut-availability-reason': group ?? '',
    'data-cut-availability-group': group,
    'data-cut-availability': answer.state,
    'data-cut-availability-rule': answer.rule,
    'data-cut-availability-next-label': answer.next?.label,
    'data-cut-availability-next-surface': answer.next?.surface,
  }
  if (legacyClassName) {
    return <p id={id} className={legacyClassName} role="status" {...data}>{answer.reason}</p>
  }
  const step = reasonStep(answer, onNext)
  return (
    <p id={id} className={cx('ds-reason', className)} role="status" {...data}>
      <Info className="ds-icon ds-reason__icon" aria-hidden="true" focusable="false" />
      <span className="ds-reason__text">
        {answer.reason}
        {step && (
          <button type="button" className="ds-reason__next ds-focusable" data-cut-availability-next={answer.rule} onClick={step.run}>
            {step.label}
          </button>
        )}
      </span>
    </p>
  )
}
