import { Button } from '../../ds/controls'
import { TextField } from '../../ds/inputs'
import type { LibItem } from '../../lib/client'

type SaveTagsAction = (item: LibItem, draft: string) => void | Promise<void>

export interface LibraryTagsProps {
  item: LibItem
  editing: boolean
  draft: string
  activeTagFilter: string | null
  className: string
  hideWhenEmpty?: boolean
  exposeTagsHook?: boolean
  onDraftChange: (value: string) => void
  onSave: SaveTagsAction
  onCancelEdit: () => void
  onToggleTagFilter: (tag: string) => void
}

export function LibraryTags({
  item,
  editing,
  draft,
  activeTagFilter,
  className,
  hideWhenEmpty = false,
  exposeTagsHook = false,
  onDraftChange,
  onSave,
  onCancelEdit,
  onToggleTagFilter,
}: LibraryTagsProps) {
  if (editing) {
    return (
      <TextField
        size="sm"
        className="lb-taginput"
        data-cut-library-taginput
        autoFocus
        aria-label={`Tags of ${item.name}`}
        value={draft}
        placeholder="comma, separated, tags"
        onChange={(event) => onDraftChange(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === 'Enter') {
            event.preventDefault()
            void onSave(item, event.currentTarget.value)
          }
          if (event.key === 'Escape') onCancelEdit()
        }}
        onBlur={(event) => { void onSave(item, event.currentTarget.value) }}
      />
    )
  }

  if (item.tags.length === 0 && hideWhenEmpty) return null

  const hookProps = exposeTagsHook ? { 'data-cut-library-tags': true } : {}
  return (
    <div className={className} {...hookProps}>
      {item.tags.map((tag) => (
        <Button
          size="sm"
          className="lb-tag"
          data-cut-library-tag={tag}
          key={tag}
          pressed={activeTagFilter === tag}
          tooltip={`Filter by #${tag}`}
          onClick={() => onToggleTagFilter(tag)}
        >
          {tag}
        </Button>
      ))}
    </div>
  )
}
