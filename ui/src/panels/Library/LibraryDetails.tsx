import { displayMediaPath } from '../../lib/mediaPath'
import { EmptyState } from '../../ds/feedback'
import type { LibItem } from '../../lib/client'
import { LibraryPoster } from './LibraryPoster'
import { detailsSelectedSentence, LIBRARY_WORDS, shortDur } from './model'
import { Hint } from '../../components/Hint'

export interface LibraryDetailsProps {
  item: LibItem | null
  selectedCount: number
  failedPoster: boolean
  inProject: boolean
  onPosterFail: (id: string) => void
}

export function LibraryDetails({
  item,
  selectedCount,
  failedPoster,
  inProject,
  onPosterFail,
}: LibraryDetailsProps) {
  if (!item) {
    return (
      <aside className="lb-details" aria-label="Library item details" data-cut-library-details>
        <p className="lb-details__eyebrow">Details</p>
        <EmptyState
          form="rail"
          variant="no-selection"
          text={selectedCount > 1 ? detailsSelectedSentence(selectedCount) : LIBRARY_WORDS.detailsNone}
        />
      </aside>
    )
  }

  const dimensions = item.probe?.width && item.probe?.height
    ? `${item.probe.width} × ${item.probe.height}`
    : 'Not measured'
  const location = item.blob
    ? 'Managed copy in Library'
    : item.src_path ? displayMediaPath(item.src_path) : LIBRARY_WORDS.notRecorded
  const facts: Array<{ key: string; label: string; value: string }> = [
    { key: 'status', label: 'Status', value: item.media_ok === false ? item.blob ? 'Managed copy missing' : 'Linked source missing' : inProject ? 'In this project' : 'Ready to add' },
    { key: 'storage', label: 'Storage', value: item.blob ? 'Managed copy' : 'Linked source' },
    { key: 'type', label: 'Type', value: item.type },
    { key: 'duration', label: 'Duration', value: shortDur(item.probe?.duration_ms) || 'Not applicable' },
    { key: 'dimensions', label: 'Dimensions', value: dimensions },
    { key: 'folder', label: 'Folder', value: item.folder ?? 'All media' },
    { key: 'used', label: 'Used', value: `${item.uses ?? 0} time${item.uses === 1 ? '' : 's'}` },
  ]

  return (
    <aside className="lb-details" aria-label={`${item.name} details`} data-cut-library-details={item.id}>
      <p className="lb-details__eyebrow">Details</p>
      <div className="lb-details__poster">
        <LibraryPoster item={item} failed={failedPoster} onFail={onPosterFail} />
      </div>
      <Hint as="h3" describe={false} tip={item.name}>{item.name}</Hint>
      <dl>
        {facts.map((fact) => (
          <div key={fact.key}>
            <dt>{fact.label}</dt>
            <dd>{fact.value}</dd>
          </div>
        ))}
      </dl>
      <div className="lb-details__location">
        <span>Location</span>
        <Hint as="code" tip={location}>{location}</Hint>
      </div>
      <div className="lb-details__tags">
        <span>Tags</span>
        <p>{item.tags.length ? item.tags.map((tag) => `#${tag}`).join(' ') : 'No tags yet'}</p>
      </div>
    </aside>
  )
}
