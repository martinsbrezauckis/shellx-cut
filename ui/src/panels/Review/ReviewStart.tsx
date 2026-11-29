// panels/Review/ReviewStart.tsx — the empty-place drawing the Review groups share
// (GREYING.md P3 form ii): ONE sentence from the group's rule and its starting step.
// `AvailabilityGroup blocked="replace" renderEmpty={...}` calls this with the answer.
import type { ReactNode } from 'react'
import type { GreyAnswer } from '../../lib/availability/types'
import { EmptyState, type EmptyForm } from '../../ds/feedback'

/** Opens a surface by its `ui.open` id, like every other "Open ..." step. */
export function openSurface(id: string): void {
  document.dispatchEvent(new CustomEvent('cut:open-ui-surface', { detail: { id } }))
}

/** The empty state of a replaced group: the rule's sentence and the step button the place gives. */
export function emptyPlace(answer: GreyAnswer, line: { id: string; group: string }, action: ReactNode, form: EmptyForm = 'rail') {
  return <EmptyState form={form} variant="no-content" answer={answer} group={line.group} id={line.id} action={action} />
}
