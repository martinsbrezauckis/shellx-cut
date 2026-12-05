import { useEffect, useMemo, useState } from 'react'
import { callVerb, type MediaEvidenceHit, type Project } from '../../lib/client'
import { evidenceChatAttachments } from '../../lib/evidenceAttachments'
import { Icon } from '../../icons'
import { Button, Checkbox } from '../../ds/controls'
import { TemporalRange, formatTemporalTime } from '../../components/TemporalNavigation'
import { explainIfUnavailable, useControl } from '../../lib/availability'
import { assetLabel, formatEvidenceTime, KIND_PRESENTATION, nearestActiveOccurrence, selectedEvidencePrompt } from './model'
import { Hint } from '../../components/Hint'
import { useOfflineMedia } from '../../app/OfflineMediaContext'

interface SearchResultsProps {
  project: Project | null
  playheadMs: number
  hits: MediaEvidenceHit[]
  searchedQuery: string
  searching: boolean
  nextCursor: string | null
  indexId: string | null
  selected: Set<string>
  onToggleSelected: (evidenceId: string) => void
  onLoadMore: () => void
}

const matchLabel = (hit: MediaEvidenceHit) => hit.match === 'semantic' ? 'Visual match' : hit.match === 'exact' ? 'Exact words' : 'Text match'

export default function SearchResults({ project, playheadMs, hits, searchedQuery, searching, nextCursor, indexId, selected, onToggleSelected, onLoadMore }: SearchResultsProps) {
  const [active, setActive] = useState(0)
  const selectedHits = useMemo(() => hits.filter((hit) => selected.has(hit.evidence_id)), [hits, selected])
  useEffect(() => { setActive(0) }, [hits])

  const askAgent = () => {
    if (!selectedHits.length) return
    document.dispatchEvent(new CustomEvent('cut:open-chat', {
      detail: {
        prompt: selectedEvidencePrompt(selectedHits, project),
        evidence: evidenceChatAttachments(selectedHits, indexId, project),
      },
    }))
  }

  if (!hits.length) return null
  return (
    <section className="mi-results" aria-label={`Results for ${searchedQuery}`} data-cut-intelligence-results>
      <header className="mi-results__header">
        <span>{hits.length} cited {hits.length === 1 ? 'moment' : 'moments'} for “{searchedQuery}”</span>
        {selectedHits.length > 0 && <Button size="sm" variant="quiet" icon={<Icon name="agent" size={14} />} onClick={askAgent} data-cut-intelligence-ask-agent>Ask Agent about {selectedHits.length}</Button>}
      </header>
      <div className="mi-results__list" role="list">
        {hits.map((hit, index) => (
          <HitRow
            key={hit.evidence_id} hit={hit} index={index} count={hits.length} active={active === index}
            project={project} playheadMs={playheadMs} checked={selected.has(hit.evidence_id)}
            onActive={() => setActive(index)} onMove={(next) => { setActive(next); document.querySelector<HTMLElement>(`[data-cut-intelligence-hit="${hits[next].evidence_id}"]`)?.focus() }}
            onToggle={() => onToggleSelected(hit.evidence_id)}
          />
        ))}
      </div>
      {nextCursor && <Button size="sm" className="mi-results__more" busy={searching ? 'quiet' : undefined} onClick={onLoadMore} data-cut-intelligence-more>{searching ? 'Loading…' : 'Load more'}</Button>}
    </section>
  )
}

function HitRow({ hit, index, count, active, project, playheadMs, checked, onActive, onMove, onToggle }: {
  hit: MediaEvidenceHit
  index: number
  count: number
  active: boolean
  project: Project | null
  playheadMs: number
  checked: boolean
  onActive: () => void
  onMove: (next: number) => void
  onToggle: () => void
}) {
  const { offlineAssetIds, changedAssetIds, healthKnown } = useOfflineMedia()
  const changed = changedAssetIds.has(hit.asset_id)
  const offline = offlineAssetIds.has(hit.asset_id)
  const available = healthKnown && project?.assets[hit.asset_id] ? !offline && !changed : hit.available && !changed
  const presentation = KIND_PRESENTATION[hit.kind]
  const occurrence = nearestActiveOccurrence(hit, project, playheadMs)
  const title = assetLabel(project, hit.asset_id)
  const timelineNote = occurrence ? `Timeline ${formatEvidenceTime(occurrence.timeline_start_ms)}` : hit.occurrence_count > 0 ? 'Used in another sequence' : 'Not on a timeline'
  // One answer per kind of button; the rows repeat the id, the row's identity stays in its own attribute.
  const previewAnswer = useControl('intelligence-preview', { 'source.offline': !available && !changed, 'source.changed': changed })
  const timelineAnswer = useControl('intelligence-timeline', { 'drawers.not-in-sequence': !occurrence })
  const preview = () => {
    if (!available) return
    document.dispatchEvent(new CustomEvent('cut:open-source-monitor', { detail: { asset: hit.asset_id, at_ms: Math.round(hit.anchor_ms) } }))
  }
  const timeline = () => {
    if (occurrence) void callVerb('ui.playhead', { at_ms: Math.round(occurrence.timeline_start_ms) })
  }
  return (
    <article
      className={`mi-hit ${active ? 'mi-hit--active' : ''} ${checked ? 'mi-hit--selected' : ''}`}
      role="listitem" tabIndex={active ? 0 : -1}
      data-cut-intelligence-hit={hit.evidence_id}
      onFocus={onActive} onDoubleClick={() => { if (!explainIfUnavailable('intelligence-preview')) preview() }}
      onKeyDown={(event) => {
        if (event.target !== event.currentTarget) return
        if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
          event.preventDefault()
          onMove(Math.max(0, Math.min(count - 1, index + (event.key === 'ArrowDown' ? 1 : -1))))
        } else if (event.key === 'Enter') { if (!explainIfUnavailable('intelligence-preview')) preview() }
        else if (event.key === ' ') { event.preventDefault(); onToggle() }
      }}
    >
      <Checkbox className="mi-hit__select" checked={checked} onChange={onToggle} aria-label={`Select ${title} at ${formatEvidenceTime(hit.anchor_ms)}`} data-cut-intelligence-select={hit.evidence_id} />
      <span className="mi-hit__icon"><Icon name={presentation.icon} size={14} /></span>
      <div className="mi-hit__body">
        <div className="mi-hit__identity">
          <Hint as="strong" describe={false} tip={title}>{title}</Hint>
          <TemporalRange
            rangeMs={[hit.source_start_ms, hit.source_end_ms]}
            className="mi-hit__time"
            data={{ 'data-cut-intelligence-source-range': hit.evidence_id }}
            ariaLabel={`Preview ${title} from ${formatTemporalTime(hit.source_start_ms)} to ${formatTemporalTime(hit.source_end_ms)}`}
            onActivate={preview}
            availability={previewAnswer}
          />
        </div>
        <p>{hit.speaker ? <b>{hit.speaker}: </b> : null}{hit.excerpt}</p>
        <div className="mi-hit__meta"><span>{presentation.label}</span><span>{matchLabel(hit)}</span><span>{timelineNote}{hit.occurrence_count > 1 ? ` · ${hit.occurrence_count} uses` : ''}</span>{changed ? <span className="mi-hit__offline" data-cut-search-changed={hit.asset_id}>Source changed</span> : !available && <span className="mi-hit__offline">Source offline</span>}</div>
      </div>
      <div className="mi-hit__actions">
        <Button size="sm" icon={<Icon name="screenPlay" size={14} />} availability={previewAnswer} tooltip={`Preview ${title} at source time`} onClick={preview} data-cut-intelligence-preview={hit.evidence_id} data-cut-action="intelligence-preview">Preview</Button>
        <Button size="sm" variant="quiet" icon={<Icon name="playhead" size={14} />} availability={timelineAnswer} tooltip="Jump to the nearest use in this sequence" onClick={timeline} data-cut-intelligence-timeline={hit.evidence_id} data-cut-action="intelligence-timeline">Timeline</Button>
      </div>
    </article>
  )
}
