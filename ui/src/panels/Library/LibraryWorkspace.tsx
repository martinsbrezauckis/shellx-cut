import type { Project } from '../../lib/client'
import type { SourceNavigationState } from '../../app/useSourceNavigationController'
import { Icon } from '../../icons'
import { Button } from '../../ds/controls'
import LibraryPanel from './index'

export interface LibraryWorkspaceProps {
  project: Project | null
  playheadMs: number
  onAddedToProject: () => void
  onClose: () => void
  sourceNavigation?: SourceNavigationState | null
}

export default function LibraryWorkspace({
  project,
  playheadMs,
  onAddedToProject,
  onClose,
  sourceNavigation,
}: LibraryWorkspaceProps) {
  return (
    <section className="library-workspace" data-cut-library-workspace>
      <header className="library-workspace__header">
        <div>
          <p className="library-workspace__eyebrow">Across every project</p>
          <h1>Media Library</h1>
          <p>Organize reusable media here. Media already attached to this edit remains in Project Assets.</p>
        </div>
        <Button
          className="library-workspace__close"
          data-cut-library-close
          icon={<Icon name="collapseLeft" size={14} />}
          onClick={onClose}
        >
          Back to Edit
        </Button>
      </header>
      <div className="library-workspace__body">
        <LibraryPanel
          project={project}
          playheadMs={playheadMs}
          onAddedToProject={onAddedToProject}
          sourceNavigation={sourceNavigation}
          active
        />
      </div>
    </section>
  )
}
