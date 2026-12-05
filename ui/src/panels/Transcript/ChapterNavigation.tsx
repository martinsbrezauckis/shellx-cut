import { useEffect, useMemo, useState } from 'react'
import type { Project } from '../../lib/client'
import type { SourceTimelineOccurrence } from '../Timeline/layout'
import { TemporalPoint, TemporalRange, formatTemporalTime } from '../../components/TemporalNavigation'
import { sourceTimelineOccurrences } from '../Timeline/layout'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { Select } from '../../ds/inputs'
import {
  boundedChapterWindow,
  CHAPTER_RENDER_LIMIT,
  chapterWindowStarts,
  type ChapterAssetAvailability,
  type TranscriptChapter,
} from './chapterNavigationModel'
import { chapterGroupConditions } from './transcriptAvailability'
import { Hint } from '../../components/Hint'

interface ChapterNavigationProps {
  asset: string
  chapters: readonly TranscriptChapter[]
  availability: ChapterAssetAvailability
  project: Project | null
  onSeek: (atMs: number) => void
}

export default function ChapterNavigation({ asset, chapters, availability, project, onSeek }: ChapterNavigationProps) {
  const [start, setStart] = useState(0)
  const [choice, setChoice] = useState<number | null>(null)
  const window = useMemo(() => boundedChapterWindow(chapters, start), [chapters, start])

  useEffect(() => {
    setStart(0)
    setChoice(null)
  }, [asset, chapters])

  const starts = chapterWindowStarts(chapters.length, window.start)
  return (
    <section className="tx__chapters" aria-label="Chapter navigation" data-cut-chapter-list data-cut-chapter-asset={asset} data-cut-chapter-availability={availability}>
      <div className="tx__chapters-header">
        <span className="tx__chapters-title">Chapters</span>
        <span className="tx__chapters-count">{chapters.length}</span>
        {starts.length > 1 && (
          <Select
            size="sm"
            fit="widest"
            className="tx__chapters-page"
            aria-label="Chapter page"
            data-cut-action="chapter-window"
            options={starts.map((offset) => ({ value: offset, label: `${offset + 1}–${Math.min(chapters.length, offset + CHAPTER_RENDER_LIMIT)}` }))}
            value={window.start}
            onChange={(value) => setStart(value)}
          />
        )}
      </div>
      <AvailabilityGroup id="transcript-chapters" blocked="grey" conditions={chapterGroupConditions(availability)}>
      <ol className="tx__chapters-list">
        {window.items.map((chapter, localIndex) => {
          const index = window.start + localIndex
          return (
            <ChapterRow
              key={`${index}:${chapter.start_ms}:${chapter.title ?? ''}`}
              chapter={chapter}
              index={index}
              asset={asset}
              availability={availability}
              project={project}
              open={choice === index}
              onToggle={() => setChoice((active) => active === index ? null : index)}
              onCloseChoice={() => setChoice(null)}
              onSeek={onSeek}
            />
          )
        })}
      </ol>
      </AvailabilityGroup>
    </section>
  )
}

type Row = { kind: 'edited-out' } | { kind: 'direct'; occurrence: SourceTimelineOccurrence } | { kind: 'choose'; occurrences: readonly SourceTimelineOccurrence[] }

/** The source's state decides for the whole list (the group above); the row
 * only knows whether this chapter plays in the current edit, once or several times. */
function rowOf(project: Project | null, asset: string, startMs: number): Row {
  const occurrences = sourceTimelineOccurrences(project, asset, startMs)
  if (occurrences.length === 0) return { kind: 'edited-out' }
  if (occurrences.length === 1) return { kind: 'direct', occurrence: occurrences[0] }
  return { kind: 'choose', occurrences }
}

function ChapterRow({ chapter, index, asset, availability, project, open, onToggle, onCloseChoice, onSeek }: {
  chapter: TranscriptChapter
  index: number
  asset: string
  availability: ChapterAssetAvailability
  project: Project | null
  open: boolean
  onToggle: () => void
  onCloseChoice: () => void
  onSeek: (atMs: number) => void
}) {
  // Inside the greyed group this answers with the group's reason; outside it is ready.
  const seek = useControl('chapter-seek', {})
  const title = chapter.title?.trim() || `Chapter ${index + 1}`
  const sourceEndMs = chapter.end_ms ?? chapter.start_ms
  const row = rowOf(project, asset, chapter.start_ms)
  // The attribute keeps its old values: a source problem reads as the old states.
  const state = availability === 'checking' ? 'checking'
    : availability === 'offline' ? 'offline'
      : availability === 'changed' ? 'changed'
      : availability === 'unknown' ? 'unavailable'
        : row.kind
  return (
    <li
      className="tx__chapter"
      data-cut-chapter
      data-cut-chapter-state={state}
      data-cut-chapter-source-ms={String(Math.round(chapter.start_ms))}
    >
      <Hint describe={false} className="tx__chapter-title" tip={title}>{title}</Hint>
      <TemporalRange
        rangeMs={[chapter.start_ms, sourceEndMs]}
        className="tx__chapter-source"
        ariaLabel={`Source range for ${title}`}
        data={{ 'data-cut-chapter-source-range': `${Math.round(chapter.start_ms)}-${Math.round(sourceEndMs)}` }}
      >
        Source {formatTemporalTime(chapter.start_ms)}{sourceEndMs === chapter.start_ms ? '' : `–${formatTemporalTime(sourceEndMs)}`}
      </TemporalRange>
      {row.kind === 'direct' && (
        <TemporalPoint
          atMs={row.occurrence.atMs}
          className="tx__chapter-seek"
          ariaLabel={`Seek ${title} at project time ${formatTemporalTime(row.occurrence.atMs)}`}
          tooltip="Exact current project occurrence"
          availability={seek}
          data={{
            'data-cut-chapter-seek': String(Math.round(row.occurrence.atMs)),
            'data-cut-chapter-occurrence': row.occurrence.clipId,
          }}
          onActivate={onSeek}
        >
          Project {formatTemporalTime(row.occurrence.atMs)}
        </TemporalPoint>
      )}
      {row.kind === 'choose' && (
        <>
          <Button
            size="sm"
            className="tx__chapter-choose"
            data-cut-action="choose-chapter-occurrence"
            aria-expanded={open}
            aria-controls={`chapter-occurrences-${index}`}
            availability={seek}
            onClick={onToggle}
          >
            Used {row.occurrences.length} times
          </Button>
          {open && (
            <div id={`chapter-occurrences-${index}`} className="tx__chapter-occurrences" data-cut-chapter-occurrences>
              {row.occurrences.map((occurrence, occurrenceIndex) => (
                <TemporalPoint
                  key={`${occurrence.trackId}:${occurrence.clipId}:${occurrence.atMs}`}
                  atMs={occurrence.atMs}
                  className="tx__chapter-occurrence"
                  ariaLabel={`Seek ${title}, project use ${occurrenceIndex + 1}, at project time ${formatTemporalTime(occurrence.atMs)}`}
                  tooltip={`Project use ${occurrenceIndex + 1}`}
                  availability={seek}
                  data={{
                    'data-cut-chapter-seek': String(Math.round(occurrence.atMs)),
                    'data-cut-chapter-occurrence': occurrence.clipId,
                  }}
                  onActivate={(atMs) => {
                    onCloseChoice()
                    onSeek(atMs)
                  }}
                >
                  Project {formatTemporalTime(occurrence.atMs)}
                </TemporalPoint>
              ))}
            </div>
          )}
        </>
      )}
      {row.kind === 'edited-out' && (
        <span className="tx__chapter-status" data-cut-chapter-status>Not in the current edit.</span>
      )}
    </li>
  )
}
