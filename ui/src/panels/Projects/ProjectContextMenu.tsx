import { ContextMenu } from '../../ds/overlays'
import { toast } from '../../ds/feedback'
import { Icon } from '../../icons'
import { useControl } from '../../lib/availability'

export interface ProjectContextMenuState {
  x: number
  y: number
  projectId: string
}

interface ProjectTarget {
  id: string
  name: string
  missing?: boolean
  current: boolean
}

interface ProjectContextMenuProps {
  menu: ProjectContextMenuState
  project: ProjectTarget | null
  /** A project change (open, create, close, clear) is running. */
  busy: boolean
  onReopen: (projectId: string) => void
  onForget: (projectId: string) => void
  onDelete: (projectId: string) => void
  onClose: () => void
  onCloseProject: () => void
}

/** Built FOR one project (a menu for a missing thing is never opened). The row id
 * is retained through every callback: a menu never acts on the current selection
 * or on a similarly named recent project. Items that do not apply are not drawn:
 * Reopen and Close project exist only where they make sense. */
export default function ProjectContextMenu({ menu, project, busy, onReopen, onForget, onDelete, onClose, onCloseProject }: ProjectContextMenuProps) {
  // An item that is not drawn registers nothing for the agent: its conditions are only given when it is drawn.
  const shownReopen = !!project && !project.current
  const reopen = useControl('project-ctx', { 'operation.running': shownReopen && busy, 'library.projects-folder-missing': shownReopen && !!project?.missing })
  const forget = useControl('project-ctx', { 'operation.running': !!project && busy })
  const close = useControl('project-ctx', { 'operation.running': !!project?.current && busy })
  const del = useControl('project-ctx', { 'operation.running': !!project && busy, 'library.projects-delete-open': !!project?.current })
  if (!project) return null
  return (
    <ContextMenu
      at={{ x: menu.x, y: menu.y }}
      label={`Project ${project.name}`}
      onClose={() => onClose()}
      // Every item waits for the same reason: the menu is not drawn and the person hears the sentence.
      onEmpty={(info) => { if (info.answer) toast.show({ tone: 'info', text: info.answer.reason, key: `menu|${info.answer.rule}` }) }}
      data-cut-project-menu=""
      // Reopen on the open project does not apply: its row reloads it as before. Close project exists only for the open one.
      items={[
        !project.current && { label: 'Reopen', icon: <Icon name="projectOpen" size={14} />, availability: reopen, onSelect: () => onReopen(project.id), 'data-cut-action': 'project-ctx', 'data-cut-project-ctx': 'project-reopen' },
        project.current && { label: 'Close project', icon: <Icon name="close" size={14} />, availability: close, onSelect: onCloseProject, 'data-cut-action': 'project-ctx', 'data-cut-project-ctx': 'project-close' },
        { label: 'Forget from list', icon: <Icon name="close" size={14} />, availability: forget, onSelect: () => onForget(project.id), 'data-cut-action': 'project-ctx', 'data-cut-project-ctx': 'project-forget' },
        { type: 'separator' },
        { label: 'Delete project…', danger: true, icon: <Icon name="trash" size={14} />, availability: del, onSelect: () => onDelete(project.id), 'data-cut-action': 'project-ctx', 'data-cut-project-ctx': 'project-delete' },
      ]}
    />
  )
}
