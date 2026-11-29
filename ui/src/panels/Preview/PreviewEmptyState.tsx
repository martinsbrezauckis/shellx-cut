import { Button } from '../../ds/controls'
import { OPEN_SURFACE_EVENT } from '../../ds/base'
import { EmptyState } from '../../ds/feedback'
import { Availability, AvailabilityGroup } from '../../lib/availability'
import { useProjectsStartState } from '../../app/projectsPanelState'

interface PreviewEmptyStateProps {
  hasProject: boolean
  onImport: () => void
}

/** What the monitor shows when it has no picture to show: how to begin, never a wall
 * of controls (AvailabilityGroup renderEmpty). No project: the sentence of `project.none`
 * and [Open Projects]. A project without a picture: `project.no-media` and [Import media]
 * (the desktop app imports files; the browser build says so in one sentence). */
export default function PreviewEmptyState({ hasProject, onImport }: PreviewEmptyStateProps) {
  // The one starting action of the no-project state: with the Projects panel already open it says what to do there.
  const start = useProjectsStartState()
  return (
    <AvailabilityGroup
      id="preview-start"
      conditions={{ 'project.none': !hasProject, 'project.no-media': hasProject }}
      blocked="replace"
      renderEmpty={(answer, line) => (
        <div className="pv-empty-place">
          {!hasProject ? (
            <EmptyState
              form="panel"
              variant="no-content"
              answer={answer}
              group={line.group}
              id={line.id}
              data-cut-preview-empty
              action={<Button variant={start === 'naming' ? 'secondary' : 'cut'} size="sm" data-cut-action="preview-open-projects" onClick={() => document.dispatchEvent(new CustomEvent(OPEN_SURFACE_EVENT, { detail: { id: 'projects' } }))}>{start === 'closed' ? 'Open Projects' : 'Create a project'}</Button>}
            />
          ) : (
            <Availability
              rule="shell.desktop"
              replacement={<EmptyState form="panel" variant="offline" text="Importing files needs the desktop app." data-cut-preview-empty data-cut-import-desktop-note />}
            >
              <EmptyState
                form="panel"
                variant="no-content"
                answer={answer}
                group={line.group}
                id={line.id}
                data-cut-preview-empty
                action={<Button variant="cut" size="sm" data-cut-import-cta data-cut-action="import-cta" onClick={onImport}>Import media</Button>}
              />
            </Availability>
          )}
        </div>
      )}
    />
  )
}
