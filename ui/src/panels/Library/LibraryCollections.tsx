import { Button } from '../../ds/controls'
import type { LibraryCollection } from './model'

export interface LibraryCollectionsProps {
  active: LibraryCollection
  tags: string[]
  activeTag: string | null
  allMediaActive: boolean
  onSelect: (collection: LibraryCollection) => void
  onSelectTag: (tag: string) => void
}

const COLLECTIONS: Array<{ id: LibraryCollection; label: string }> = [
  { id: 'all', label: 'All media' },
  { id: 'recent', label: 'Recent' },
  { id: 'favorites', label: 'Favorites' },
  { id: 'missing', label: 'Missing' },
]

export function LibraryCollections({
  active,
  tags,
  activeTag,
  allMediaActive,
  onSelect,
  onSelectTag,
}: LibraryCollectionsProps) {
  return (
    <div className="lb-collections" data-cut-library-collections>
      {COLLECTIONS.map(({ id, label }) => {
        const pressed = active === id && !activeTag && (id !== 'all' || allMediaActive)
        return (
          <Button
            variant="quiet"
            key={id}
            className="lb-collection"
            data-cut-library-collection={id}
            pressed={pressed}
            onClick={() => onSelect(id)}
          >
            <span>{label}</span>
          </Button>
        )
      })}
      {tags.length > 0 && (
        <div className="lb-collection-tags">
          <p>Tags</p>
          {tags.map((tag) => (
            <Button
              variant="quiet"
              key={tag}
              className="lb-collection lb-collection--tag"
              data-cut-library-collection-tag={tag}
              pressed={activeTag === tag}
              onClick={() => onSelectTag(tag)}
            >
              <span>#{tag}</span>
            </Button>
          ))}
        </div>
      )}
    </div>
  )
}
