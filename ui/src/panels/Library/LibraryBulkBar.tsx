import { Icon } from '../../icons'
import { Button } from '../../ds/controls'
import { Select, TextField } from '../../ds/inputs'
import { WORK_WORDS, type LibraryWorking } from './model'

type Action = () => void | Promise<void>
type MoveAction = (folder: string) => void | Promise<void>

export interface LibraryBulkBarProps {
  selectedCount: number
  folders: string[]
  hasProject: boolean
  /** The one running operation: a bulk run shows busy on Add to project; the other buttons stay ready and a click is refused with a notice. */
  working: LibraryWorking | null
  tagEditorOpen: boolean
  tagDraft: string
  onStartTagEdit: () => void
  onTagDraftChange: (value: string) => void
  onSaveTags: Action
  onCancelTagEdit: () => void
  onMove: MoveAction
  onAddToProject: Action
  onRemove: Action
  onClearSelection: () => void
}

/**
 * The bar exists FOR the selection: Index draws it only while items are selected. Add to project is not drawn
 * while no project is open (the line above the grid says why); Move is not drawn while no folder exists.
 */
export function LibraryBulkBar({
  selectedCount,
  folders,
  hasProject,
  working,
  tagEditorOpen,
  tagDraft,
  onStartTagEdit,
  onTagDraftChange,
  onSaveTags,
  onCancelTagEdit,
  onMove,
  onAddToProject,
  onRemove,
  onClearSelection,
}: LibraryBulkBarProps) {
  const adding = working?.what === 'bulk-add'
  return (
    <div className="lb-bulkbar" data-cut-library-bulkbar>
      <span className="lb-bulk-count">{selectedCount} selected</span>
      {tagEditorOpen ? (
        <TextField
          size="sm"
          className="lb-taginput lb-bulk-taginput"
          data-cut-library-bulk-taginput
          autoFocus
          aria-label="Tags to add to the selected items"
          value={tagDraft}
          placeholder="add tags, comma, separated"
          onChange={(event) => onTagDraftChange(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'Enter') void onSaveTags()
            if (event.key === 'Escape') onCancelTagEdit()
          }}
          onBlur={() => { void onSaveTags() }}
        />
      ) : (
        <Button
          size="sm"
          className="lb-act"
          data-cut-library-bulk-tag
          icon={<Icon name="bookmark" size={14} />}
          tooltip="Add tags to the selected items"
          onClick={onStartTagEdit}
        >
          Tag
        </Button>
      )}
      {folders.length > 0 && (
        <Select
          size="sm"
          fit="widest"
          className="lb-move lb-bulk-move"
          data-cut-library-bulk-move
          aria-label="Move the selected items to a folder"
          value={null}
          placeholder={'Move to\u2026'}
          options={[{ value: '__root', label: '(no folder)' }, ...folders.map((folder) => ({ value: folder, label: folder }))]}
          onChange={(value) => { void onMove(value === '__root' ? '' : value) }}
        />
      )}
      {hasProject && (
        <Button
          size="sm"
          variant="primary"
          className="lb-act lb-act--primary"
          data-cut-action="library-bulk-toproject"
          data-cut-library-bulk-toproject
          busy={adding}
          tooltip="Import selected into the open project"
          onClick={() => { void onAddToProject() }}
        >
          {adding ? WORK_WORDS['bulk-add'] : 'Add to project'}
        </Button>
      )}
      <Button
        size="sm"
        variant="danger"
        className="lb-act"
        data-cut-library-bulk-remove
        icon={<Icon name="trash" size={14} />}
        tooltip="Remove selected from the library"
        onClick={() => { void onRemove() }}
      >
        Remove
      </Button>
      <span className="lb-bulk-spacer" />
      <Button size="sm" className="lb-act" data-cut-library-bulk-clear tooltip="Clear selection" onClick={onClearSelection}>Clear</Button>
    </div>
  )
}
