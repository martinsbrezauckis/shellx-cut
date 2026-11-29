import { Availability, useControl } from '../../lib/availability'
import type { LibItem } from '../../lib/client'
import { Icon } from '../../icons'
import { Button, IconButton } from '../../ds/controls'
import { Select } from '../../ds/inputs'
import { isWorkingOn, itemFacts, WORK_WORDS, type LibraryWorking } from './model'

type ItemAction = (item: LibItem) => void | Promise<void>
type MoveAction = (item: LibItem, folder: string) => void | Promise<void>

export interface LibraryActionsProps {
  item: LibItem
  hasProject: boolean
  /** The one running operation, or null. Only the button that started it shows busy; a click on any other is refused with a notice by the handler. */
  working: LibraryWorking | null
  folders: string[]
  onAddToProject: ItemAction
  onInsertAtPlayhead: ItemAction
  onMoveTo: MoveAction
  onEditTags: ItemAction
  onRelink: ItemAction
  onMakePortable: ItemAction
  onRemove: ItemAction
  onOpenMenu: (x: number, y: number, id: string) => void
}

/**
 * The action strip of one item. Add to project and Insert at playhead are the primary actions; with no project open they
 * are not drawn (one line above the grid says why). Tag, Move, Keep a copy and Remove are secondary: on a narrow card
 * (container query in library.css) they leave the strip and stay in the More menu, which holds the same items.
 */
export function LibraryActions({
  item,
  hasProject,
  working,
  folders,
  onAddToProject,
  onInsertAtPlayhead,
  onMoveTo,
  onEditTags,
  onRelink,
  onMakePortable,
  onRemove,
  onOpenMenu,
}: LibraryActionsProps) {
  const facts = itemFacts(item, hasProject)
  // Add to project / Insert at playhead: the one condition that greys them is a missing source (the Relink button sits beside them).
  const toProject = useControl('library-card-toproject', { 'source.offline': facts.sourceMissing })
  const insert = useControl('library-card-insert', { 'source.offline': facts.sourceMissing })
  const adding = isWorkingOn(working, item.id, 'add-to-project')
  const inserting = isWorkingOn(working, item.id, 'insert')
  const copying = isWorkingOn(working, item.id, 'portable')
  const relinking = isWorkingOn(working, item.id, 'relink')
  return (
    <div className="lb-actions">
      {facts.showProjectActions && (
        <>
          <Button
            size="sm"
            className="lb-act"
            data-cut-action="library-card-toproject"
            data-cut-library-toproject={item.id}
            availability={toProject}
            busy={adding}
            tooltip="Import into the open project"
            onClick={() => { void onAddToProject(item) }}
          >
            <span className="lb-act-label">{adding ? WORK_WORDS['add-to-project'] : 'Add to project'}</span>
          </Button>
          <Button
            size="sm"
            className="lb-act"
            data-cut-action="library-card-insert"
            data-cut-library-insert={item.id}
            availability={insert}
            busy={inserting}
            tooltip="Add this media and insert it at the current playhead"
            onClick={() => { void onInsertAtPlayhead(item) }}
          >
            <span className="lb-act-label">{inserting ? WORK_WORDS.insert : 'Insert at playhead'}</span>
          </Button>
        </>
      )}
      {facts.showRelink && (
        <Availability rule="shell.desktop">
          <Button
            size="sm"
            className="lb-act"
            data-cut-action="library-relink"
            data-cut-library-relink={item.id}
            busy={relinking}
            icon={<Icon name="link" size={14} />}
            tooltip="Choose the same media file at its new location"
            onClick={() => { void onRelink(item) }}
          >
            <span className="lb-act-label">{relinking ? WORK_WORDS.relink : 'Relink…'}</span>
          </Button>
        </Availability>
      )}
      {folders.length > 0 && (
        <Select
          size="sm"
          fit="widest"
          className="lb-move lb-act--secondary"
          data-cut-library-move={item.id}
          aria-label={`Move ${item.name} to a folder`}
          value={item.folder ?? ''}
          options={[{ value: '', label: '(no folder)' }, ...folders.map((folder) => ({ value: folder, label: folder }))]}
          onChange={(value) => { void onMoveTo(item, value) }}
        />
      )}
      <Button
        size="sm"
        className="lb-act lb-act--secondary"
        data-cut-library-tagbtn={item.id}
        icon={<Icon name="bookmark" size={14} />}
        tooltip="Edit tags"
        onClick={() => { void onEditTags(item) }}
      >
        <span className="lb-act-label">Tag</span>
      </Button>
      {facts.showKeepCopy && (
        <Button
          size="sm"
          className="lb-act lb-act--portable lb-act--secondary"
          data-cut-action="library-card-portable"
          data-cut-library-portable={item.id}
          busy={copying}
          icon={<Icon name="copy" size={14} />}
          tooltip="Store a copy in the Library so the item still works if the original moves"
          onClick={() => { void onMakePortable(item) }}
        >
          <span className="lb-act-label lb-act-label--optional">{copying ? WORK_WORDS.portable : 'Keep a copy'}</span>
        </Button>
      )}
      <IconButton
        size="sm"
        variant="secondary"
        className="lb-act lb-act--menu"
        data-cut-library-menu-button={item.id}
        label={`More actions for ${item.name}`}
        aria-haspopup="menu"
        icon={<Icon name="moreH" size={14} />}
        onPointerDown={(event) => event.stopPropagation()}
        onClick={(event) => {
          const rect = event.currentTarget.getBoundingClientRect()
          onOpenMenu(rect.right, rect.bottom + 2, item.id)
        }}
      />
      <IconButton
        size="sm"
        variant="danger"
        className="lb-act lb-act--secondary"
        data-cut-library-remove={item.id}
        label={`Remove ${item.name} from the Library`}
        tooltip="Remove from Library (does not delete the source file)"
        icon={<Icon name="trash" size={14} />}
        onClick={() => { void onRemove(item) }}
      />
    </div>
  )
}
