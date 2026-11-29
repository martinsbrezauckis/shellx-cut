// Greying with a reason (0.6.200). The contract and the judgment that comes
// before any of this: the greying contract (GREYING.md).
//
//   useControl(id, conditions)      one control that applies but cannot run now
//   useOwnControl(id, conditions)   one control with its OWN conditions that must stay
//                                   active when the group around it is greyed (Save look
//                                   on a locked track: it writes the look library, not the
//                                   clip); the same answer and registry entry as useControl
//                                   without the group branch
//   <AvailabilityGroup ...>         a whole group: its thing is missing
//                                   (blocked="replace": one sentence instead of
//                                   the controls) or one condition blocks all of
//                                   it (blocked="grey": one reason line, every
//                                   control greyed in place)
//
// A control takes its answer as `availability={answer}` on a shared component (ui/src/ds).
// Each mounted control or group that cannot run now holds its answer in the
// control registry, which ui.state.controls, shortcuts, the palette and the
// ui.* refusals read. Hiding (0.6.120's <Availability>) is unchanged.
//
// The attributes and the refusal of a greyed control have ONE definition,
// availabilityProps in ui/src/ds/base/availability.ts; the shared components'
// useControlAvailability is its user.
// The group's sentence is the shared Reason line (ui/src/ds/base/ReasonLine.tsx).

import { createContext, useContext, useEffect, useState, type ReactNode } from 'react'
import { ReasonLine, type ReasonNext } from '../../ds/base/ReasonLine'
import { holdControlEntry } from './controlRegistry'
import { greyAnswer, greyedPart, groupReasonId } from './greyRules'
import type { ControlAnswer, ControlEntry, GreyAnswer, GreyConditions } from './types'

export type { ControlAnswer } from './types'
export { groupReasonId } from './greyRules'
export { ReasonLine } from '../../ds/base/ReasonLine'

const GroupContext = createContext<{ id: string; answer: GreyAnswer } | null>(null)

function useHeldEntry(entry: ControlEntry | null): void {
  const [owner] = useState(() => ({}))
  const key = entry ? JSON.stringify(entry) : ''
  useEffect(() => holdControlEntry(owner, key ? JSON.parse(key) as ControlEntry : null), [owner, key])
}

/** One control. `id` is its stable data-cut-action. Inside a greyed group the
 * group's answer wins and only the group is listed for the agent. */
export function useControl(id: string, conditions: GreyConditions = {}): ControlAnswer {
  const group = useContext(GroupContext)
  const own = greyAnswer(conditions) // checks every id, also inside a group
  const answer: ControlAnswer = group ? { ...group.answer, group: group.id } : own
  useHeldEntry(!group && own.state !== 'ready' ? { id, scope: 'control', ...own } : null)
  return answer
}

/** A control with its OWN conditions inside a greyed group that does not apply to it. Like `useControl` but it never takes the group's answer:
 * the group's reason does not describe this control, so it keeps (or loses) its own, and the agent sees its own grey in ui.state.controls.
 * Use it only where the control really does not depend on the group's thing (read-only checks, a write elsewhere, another app). */
export function useOwnControl(id: string, conditions: GreyConditions = {}): ControlAnswer {
  const own = greyAnswer(conditions)
  useHeldEntry(own.state !== 'ready' ? { id, scope: 'control', ...own } : null)
  return own
}

/** A group whose controls share one thing or one blocking condition.
 * `id` is stable and unique on screen (kebab-case, like data-cut-action). */
export function AvailabilityGroup({ id, conditions, blocked, reasonClassName, onNext, renderEmpty, linePlace = 'start', children }: {
  id: string
  conditions: GreyConditions
  /** replace: the thing is missing, show only the sentence (a fixed panel or
   * section keeps its place). grey: the thing is there, one condition blocks
   * every control: one reason line above, every control greyed in place. */
  blocked: 'replace' | 'grey'
  /** TEMPORARY: an unmigrated place keeps its own look for the sentence (the
   * Reason line's legacyClassName). Without it the shared Reason line is drawn. */
  reasonClassName?: string
  /** Offer the rule's next step on the group's line (the Reason line's onNext). */
  onNext?: ReasonNext
  /** replace only: draw the place's Empty state (the feedback family's EmptyState with `answer`, `group` and `id` passed on,
   * plus the starting action) instead of the plain Reason line, so "a place whose thing is missing shows how to begin" has
   * one route. The element it returns must carry the same `data-cut-availability-*` attributes and id as the line
   * (EmptyState does when it gets `answer`, `group` and `id`). Not used by `grey`. */
  renderEmpty?: (answer: GreyAnswer, line: { id: string; group: string }) => ReactNode
  /** grey only: where the group's one reason line is drawn. `start` (default, as before): above the controls. `end`: after
   * them, so a form that greys while its own job runs does not move down by one row when the line appears. */
  linePlace?: 'start' | 'end'
  children?: ReactNode
}) {
  const outer = useContext(GroupContext)
  const own = greyAnswer(conditions)
  const greyed = outer ? null : greyedPart(own)
  useHeldEntry(greyed ? { id, scope: 'group', ...greyed } : null)
  // Inside a greyed group the outer reason already covers everything.
  if (!greyed) return <>{children}</>
  if (blocked === 'replace' && renderEmpty) return <>{renderEmpty(greyed, { id: groupReasonId(id), group: id })}</>
  const line = <ReasonLine answer={greyed} id={groupReasonId(id)} group={id} legacyClassName={reasonClassName} onNext={onNext} />
  if (blocked === 'replace') return line
  return <GroupContext.Provider value={{ id, answer: greyed }}>{linePlace === 'end' ? <>{children}{line}</> : <>{line}{children}</>}</GroupContext.Provider>
}
