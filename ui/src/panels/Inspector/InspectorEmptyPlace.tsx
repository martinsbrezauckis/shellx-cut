import { AvailabilityGroup } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { EmptyState } from '../../ds/feedback'
import { OPEN_SURFACE_EVENT } from '../../ds/base/ReasonLine'

/** Open the Projects place (the step of the no-project sentence). */
function openProjects() {
  document.dispatchEvent(new CustomEvent(OPEN_SURFACE_EVENT, { detail: { id: 'projects' } }))
}

/**
 * The Inspector's place when its thing is missing (GREYING.md model 2): ONE sentence from the rules where the
 * clip tools would be, drawn as the shared Empty state. No clip selected: the sentence alone (the timeline is
 * beside it). No project: the sentence and the starting action [Open Projects].
 */
export default function InspectorEmptyPlace({ hasProject, hasClip }: { hasProject: boolean; hasClip: boolean }) {
  return (
    <AvailabilityGroup
      id="inspector-clip-tools"
      conditions={{ 'project.none': !hasProject, 'selection.no-clip': !hasClip }}
      blocked="replace"
      renderEmpty={(answer, line) => (
        <EmptyState
          form="rail"
          variant="no-selection"
          answer={answer}
          group={line.group}
          id={line.id}
          action={hasProject ? undefined : <Button data-cut-action="inspector-open-projects" onClick={openProjects}>Open Projects</Button>}
        />
      )}
    />
  )
}
