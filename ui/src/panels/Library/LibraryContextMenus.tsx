import { greyAnswer } from '../../lib/availability'
import type { LibItem } from '../../lib/client'
import { ContextMenu, type MenuEntry } from '../../ds/overlays'
import { Icon } from '../../icons'
import { itemFacts } from './model'

export type LibraryFolderMenuState = { x: number; y: number; name: string }
export type LibraryCardMenuState = { x: number; y: number; id: string }

export interface LibraryContextMenusProps {
  folderMenu: LibraryFolderMenuState | null
  cardMenu: LibraryCardMenuState | null
  cardMenuItem: LibItem | null
  hasProject: boolean
  folders: string[]
  onCloseFolderMenu: () => void
  onCloseCardMenu: () => void
  onStartRename: (name: string) => void
  onRemoveFolder: (name: string) => void
  onAddToProject: (item: LibItem) => void
  onInsertAtPlayhead: (item: LibItem) => void
  onMoveTo: (item: LibItem, folder: string) => void
  onToggleFavorite: (item: LibItem) => void
  onEditTags: (item: LibItem) => void
  onRelink: (item: LibItem) => void
  onMakePortable: (item: LibItem) => void
  onRemove: (item: LibItem) => void
  /** The desktop build can choose a file to relink (the web build never draws Relink). */
  canRelink: boolean
}

/**
 * The Library's two context menus on the shared ContextMenu. Each is built FOR its thing: an item that does not apply to
 * what was right-clicked is not drawn (no project: no Add to project / Insert at playhead; no folder: no Move; a source that
 * is online or a stored copy: no Relink; a stored copy or a missing source: no Keep a copy). A missing source greys Add to project
 * and Insert at playhead with its reason. While another operation runs the items stay ready; the handler refuses after the click.
 */
export function LibraryContextMenus({
  folderMenu,
  cardMenu,
  cardMenuItem,
  hasProject,
  folders,
  onCloseFolderMenu,
  onCloseCardMenu,
  onStartRename,
  onRemoveFolder,
  onAddToProject,
  onInsertAtPlayhead,
  onMoveTo,
  onToggleFavorite,
  onEditTags,
  onRelink,
  onMakePortable,
  onRemove,
  canRelink,
}: LibraryContextMenusProps) {
  const item = cardMenuItem
  const facts = item ? itemFacts(item, hasProject) : null
  const sourceMissingAnswer = facts?.sourceMissing ? greyAnswer({ 'source.offline': true }) : undefined

  return (
    <>
      {folderMenu && (
        <ContextMenu
          at={{ x: folderMenu.x, y: folderMenu.y }}
          label={`Folder ${folderMenu.name} menu`}
          data-cut-library-folder-menu=""
          items={[
            {
              label: 'Rename folder',
              icon: <Icon name="edit" size={14} />,
              'data-cut-library-folder-ctx': 'rename',
              onSelect: () => onStartRename(folderMenu.name),
            },
            {
              label: 'Remove folder',
              icon: <Icon name="trash" size={14} />,
              danger: true,
              'data-cut-library-folder-ctx': 'delete',
              onSelect: () => onRemoveFolder(folderMenu.name),
            },
          ]}
          onClose={onCloseFolderMenu}
        />
      )}
      {cardMenu && item && facts && (
        <ContextMenu
          at={{ x: cardMenu.x, y: cardMenu.y }}
          label={`${item.name} Library menu`}
          data-cut-library-card-menu=""
          items={[
            {
              label: 'Add to project',
              icon: <Icon name="import" size={14} />,
              hidden: !facts.showProjectActions,
              availability: sourceMissingAnswer,
              'data-cut-action': 'library-ctx-toproject',
              'data-cut-library-card-ctx': 'toproject',
              onSelect: () => onAddToProject(item),
            },
            {
              label: 'Insert at playhead',
              icon: <Icon name="plus" size={14} />,
              hidden: !facts.showProjectActions,
              availability: sourceMissingAnswer,
              'data-cut-action': 'library-ctx-insert',
              'data-cut-library-card-ctx': 'insert',
              onSelect: () => onInsertAtPlayhead(item),
            },
            {
              label: item.favorite ? 'Unpin' : 'Pin to top',
              icon: <Icon name="favorite" size={14} />,
              'data-cut-library-card-ctx': 'favorite',
              onSelect: () => onToggleFavorite(item),
            },
            {
              label: 'Edit tags',
              icon: <Icon name="bookmark" size={14} />,
              'data-cut-library-card-ctx': 'tag',
              onSelect: () => onEditTags(item),
            },
            {
              type: 'submenu',
              label: 'Move to folder…',
              icon: <Icon name="folder" size={14} />,
              hidden: folders.length === 0,
              'data-cut-library-card-ctx': 'move',
              items: [
                { label: 'No folder', 'data-cut-library-card-move': '', onSelect: () => onMoveTo(item, '') },
                ...folders.map((folder): MenuEntry => ({ label: folder, 'data-cut-library-card-move': folder, onSelect: () => onMoveTo(item, folder) })),
              ],
            },
            {
              label: 'Relink source…',
              icon: <Icon name="link" size={14} />,
              hidden: !facts.showRelink || !canRelink,
              'data-cut-action': 'library-card-ctx',
              'data-cut-library-card-ctx': 'relink',
              onSelect: () => onRelink(item),
            },
            {
              label: 'Keep a copy',
              icon: <Icon name="copy" size={14} />,
              hidden: !facts.showKeepCopy,
              'data-cut-action': 'library-ctx-portable',
              'data-cut-library-card-ctx': 'portable',
              onSelect: () => onMakePortable(item),
            },
            { type: 'separator' },
            {
              label: 'Remove',
              icon: <Icon name="trash" size={14} />,
              danger: true,
              'data-cut-library-card-ctx': 'remove',
              onSelect: () => onRemove(item),
            },
          ]}
          onClose={onCloseCardMenu}
        />
      )}
    </>
  )
}
