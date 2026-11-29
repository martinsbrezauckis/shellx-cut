import type { ReactNode } from 'react'
import type { GreyAnswer } from '../../lib/availability/types'
import { OPEN_SURFACE_EVENT } from '../../ds/base'
import { Button } from '../../ds/controls'
import { EmptyState, type EmptyForm } from '../../ds/feedback'

/** What a place of the Generate workspace shows with no project: the shared sentence (the rule's own words)
 *  and the starting action, in place of its form. Passed as `renderEmpty` of the place's AvailabilityGroup. */
export function renderNoProject(form: EmptyForm) {
  return (answer: GreyAnswer, line: { id: string; group: string }): ReactNode => (
    <EmptyState
      form={form}
      variant="no-content"
      answer={answer}
      group={line.group}
      id={line.id}
      action={(
        <Button
          variant="secondary"
          data-cut-generate-open-projects
          onClick={() => document.dispatchEvent(new CustomEvent(OPEN_SURFACE_EVENT, { detail: { id: 'projects' } }))}
        >
          {answer.next?.label ?? 'Open Projects'}
        </Button>
      )}
    />
  )
}
