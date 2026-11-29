import { useEffect, useRef } from 'react'
import { Icon } from '../../icons'
import { Button, IconButton } from '../../ds/controls'
import { TextField } from '../../ds/inputs'
import { explainIfUnavailable, useControl } from '../../lib/availability'

export interface LibraryFoldersProps {
  folders: string[]
  activeFolder: string | null
  renaming: string | null
  renameDraft: string
  newFolder: string
  onSelectFolder: (folder: string | null) => void
  onOpenMenu: (x: number, y: number, name: string) => void
  onStartRename: (folder: string) => void
  onRenameDraftChange: (value: string) => void
  onCommitRename: (folder: string) => void | Promise<void>
  onCancelRename: () => void
  onNewFolderChange: (value: string) => void
  onAddFolder: () => void | Promise<void>
  /** Visible cross on each chip: its items move back to All, nothing is deleted. */
  onRemoveFolder: (folder: string) => void
}

export function LibraryFolders({
  folders,
  activeFolder,
  renaming,
  renameDraft,
  newFolder,
  onSelectFolder,
  onOpenMenu,
  onStartRename,
  onRenameDraftChange,
  onCommitRename,
  onCancelRename,
  onNewFolderChange,
  onAddFolder,
  onRemoveFolder,
}: LibraryFoldersProps) {
  const renameInputRef = useRef<HTMLInputElement>(null)
  const renameFinishedRef = useRef(false)
  useEffect(() => {
    renameFinishedRef.current = false
  }, [renaming])
  const commitRename = (name: string) => {
    if (renameFinishedRef.current) return
    renameFinishedRef.current = true
    void onCommitRename(name)
  }
  const cancelRename = () => {
    if (renameFinishedRef.current) return
    renameFinishedRef.current = true
    onCancelRename()
  }
  useEffect(() => {
    if (!renaming) return
    const onPointerDown = (event: PointerEvent) => {
      if (event.button === 0 && !renameInputRef.current?.contains(event.target as Node)) commitRename(renaming)
    }
    document.addEventListener('pointerdown', onPointerDown, true)
    return () => document.removeEventListener('pointerdown', onPointerDown, true)
  }, [renaming, onCommitRename])
  // The Add folder button greys while the name is empty (the common "required field" rule, as the chat's Send does).
  const addFolder = useControl('library-folder-add', { 'field.required-missing': newFolder.trim() === '' })
  return (
    <div className="lb-folders" data-cut-library-folders>
      {folders.map((folder) =>
        renaming === folder ? (
          <TextField
            key={folder}
            size="sm"
            className="lb-folder-rename"
            data-cut-library-folder-rename={folder}
            ref={renameInputRef}
            autoFocus
            aria-label={`New name for folder ${folder}`}
            value={renameDraft}
            onChange={(event) => onRenameDraftChange(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Enter') commitRename(folder)
              else if (event.key === 'Escape') cancelRename()
            }}
            onBlur={() => commitRename(folder)}
          />
        ) : (
          <span className={`lb-chip-wrap ${activeFolder === folder ? 'lb-chip-wrap--on' : ''}`} key={folder}>
            <Button
              size="sm"
              variant="quiet"
              className="lb-chip"
              data-cut-library-folder={folder}
              pressed={activeFolder === folder}
              onClick={() => onSelectFolder(folder)}
              onContextMenu={(event) => { event.preventDefault(); onOpenMenu(event.clientX, event.clientY, folder) }}
              onKeyDown={(event) => {
                if (event.key !== 'ContextMenu' && !(event.shiftKey && event.key === 'F10')) return
                event.preventDefault()
                const rect = event.currentTarget.getBoundingClientRect()
                onOpenMenu(rect.left + Math.min(16, rect.width / 2), rect.top + Math.min(16, rect.height / 2), folder)
              }}
              aria-keyshortcuts="Shift+F10 ContextMenu"
            >
              {folder}
            </Button>
            <IconButton
              size="xs"
              className="lb-chip-edit"
              data-cut-library-folder-rename-btn={folder}
              label={`Rename folder "${folder}"`}
              icon={<Icon name="edit" size={14} />}
              onClick={() => onStartRename(folder)}
            />
            <IconButton
              size="xs"
              className="lb-chip-edit lb-chip-remove"
              data-cut-library-folder-remove-btn={folder}
              label={`Remove folder "${folder}"`}
              tooltip={`Remove folder "${folder}": its items move back to All, nothing is deleted`}
              icon={<Icon name="close" size={14} />}
              onClick={() => onRemoveFolder(folder)}
            />
          </span>
        ),
      )}
      <div className="lb-folder-add">
        <TextField
          size="sm"
          className="lb-folder-new"
          data-cut-library-newfolder
          aria-label="New folder name"
          placeholder="+ folder"
          value={newFolder}
          onChange={(event) => onNewFolderChange(event.target.value)}
          onKeyDown={(event) => {
            if (event.key !== 'Enter') return
            // An empty name says why instead of doing nothing; a name adds the folder.
            if (explainIfUnavailable('library-folder-add')) return
            void onAddFolder()
          }}
        />
        <IconButton
          size="sm"
          variant="secondary"
          data-cut-action="library-folder-add"
          label="Add folder"
          icon={<Icon name="plus" size={14} />}
          availability={addFolder}
          onClick={() => { void onAddFolder() }}
        />
      </div>
    </div>
  )
}
