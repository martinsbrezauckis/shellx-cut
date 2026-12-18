import { useCallback, useEffect, useMemo, useRef, useState, type MouseEvent } from 'react'
import type { TimelineWord } from '../../lib/client'
import { TemporalRange } from '../../components/TemporalNavigation'
import { Button, InlineWord } from '../../ds/controls'
import { Select } from '../../ds/inputs'
import { EmptyState } from '../../ds/feedback'
import type { Sel } from './model'
import {
  activePhraseIndex,
  boundedPhraseWindow,
  formatTranscriptTime,
  groupTimelinePhrases,
  phraseWindowStarts,
  phraseTimelineSeek,
  TRANSCRIPT_PHRASE_RENDER_LIMIT,
  type TranscriptPhrase,
} from './phraseGrouping'
import './transcript-phrases.css'
import { Hint } from '../../components/Hint'
import { CLIP_WORDS_EMPTY_SENTENCE, type ClipWordsEmpty } from './transcriptAvailability'

interface TranscriptPhraseListProps {
  entries: TimelineWord[]
  scope: 'clip' | 'program'
  playheadMs: number
  selection: Sel | null
  onSeek: (atMs: number) => void
  onWordDown: (word: TimelineWord, event: MouseEvent) => void
  onWordEnter: (word: TimelineWord) => void
  onWordActivate: (word: TimelineWord) => void
  onSelectPhrase: (phrase: TranscriptPhrase) => void
  /** The file name a person knows an asset by (ids stay in data-cut-*). */
  labelOf?: (asset: string) => string
  /** The empty Clip view's starting action: the view that has words. (The empty Program view has none: the Source switch is in the header.) */
  onShowProgram?: () => void
  /** Why the Clip view is empty (nothing selected / the clip has no sound / no words yet); default: nothing selected. */
  clipEmpty?: ClipWordsEmpty
}

function wordSelected(word: TimelineWord, selection: Sel | null): boolean {
  if (!selection || selection.location !== 'timeline') return false
  const [from, to] = selection.anchor <= selection.head
    ? [selection.anchor, selection.head]
    : [selection.head, selection.anchor]
  return selection.asset === word.asset
    && selection.clipId === word.clip_id
    && word.word_index >= from
    && word.word_index <= to
}

function PhraseRow({
  phrase,
  active,
  selection,
  onSeek,
  onWordDown,
  onWordEnter,
  onWordActivate,
  onSelectPhrase,
  labelOf,
}: {
  phrase: TranscriptPhrase
  active: boolean
  selection: Sel | null
  onSeek: (atMs: number) => void
  onWordDown: (word: TimelineWord, event: MouseEvent) => void
  onWordEnter: (word: TimelineWord) => void
  onWordActivate: (word: TimelineWord) => void
  onSelectPhrase: (phrase: TranscriptPhrase) => void
  labelOf?: (asset: string) => string
}) {
  const wordPress = useRef(false)
  const [expanded, setExpanded] = useState(false)
  const range = `${formatTranscriptTime(phrase.startMs)} → ${formatTranscriptTime(phrase.endMs)}`
  const occurrence = phrase.clipId ?? 'unmapped occurrence'
  const seekLabel = `Seek ${range} in ${occurrence}`
  return (
    <article
      className={`tpx__phrase${active ? ' tpx__phrase--active' : ''}`}
      data-cut-transcript-phrase={phrase.id}
      data-cut-transcript-phrase-asset={phrase.asset}
      {...(active ? { 'data-cut-transcript-phrase-active': '' } : {})}
      data-cut-transcript-phrase-range={`${phrase.startMs}-${phrase.endMs}`}
      data-cut-transcript-occurrence={occurrence}
      {...(phrase.speaker ? { 'data-cut-transcript-phrase-speaker': phrase.speaker } : {})}
    >
      <TemporalRange
        rangeMs={[phrase.startMs, phrase.endMs]}
        format={formatTranscriptTime}
        className="tpx__time"
        data={{ 'data-cut-transcript-seek': phrase.id }}
        ariaLabel={seekLabel}
        onActivate={() => onSeek(phraseTimelineSeek(phrase))}
      >
        {formatTranscriptTime(phrase.startMs)} <span aria-hidden="true">→</span> {formatTranscriptTime(phrase.endMs)}
      </TemporalRange>
      <Hint as="div"
        className="tpx__content"
        tip={seekLabel}
        onMouseDownCapture={event => { wordPress.current = !!(event.target as Element).closest('[data-cut-timeline-word]') }}
        onClick={event => {
          // A drag ending on another word clicks their common ancestor.
          if (event.detail && wordPress.current) return
          onSeek(phraseTimelineSeek(phrase))
        }}
      >
        <p className="tpx__words">
          {phrase.words.map((word) => {
            const selected = wordSelected(word, selection)
            return (
              <InlineWord
                selected={selected}
                key={`${phrase.id}:${word.word_index}`}
                className={`tpx__word txv__w${selected ? ' txv__w--sel' : ''}`}
                data-cut-action="timeline-word"
                data-word-idx={word.word_index}
                data-asset={word.asset}
                data-cut-timeline-word={word.word_index}
                data-cut-transcript-word-time={word.timeline_start_ms}
                label={`Select word ${word.word}, ${formatTranscriptTime(word.timeline_start_ms)}`}
                onMouseDown={(event) => onWordDown(word, event)}
                onMouseEnter={() => onWordEnter(word)}
                onActivate={() => onWordActivate(word)}
              >
                {word.word}
              </InlineWord>
            )
          })}
        </p>
        <div className="tpx__meta">
          {phrase.speaker && <span className="tpx__speaker">{phrase.speaker}</span>}
          <Hint tip={occurrence}>{phrase.track} · {labelOf?.(phrase.asset) ?? occurrence}</Hint>
          <Button
            variant="quiet"
            size="sm"
            className="tpx__expand"
            data-cut-transcript-phrase-expand={phrase.id}
            aria-expanded={expanded}
            aria-controls={`phrase-actions-${phrase.id}`}
            onClick={(event) => {
              event.stopPropagation()
              setExpanded((value) => !value)
            }}
          >
            {expanded ? 'Hide word actions' : 'Word actions'}
          </Button>
        </div>
        {expanded && (
          <div id={`phrase-actions-${phrase.id}`} className="tpx__actions" data-cut-transcript-phrase-actions={phrase.id}>
            <span>Select individual words, or</span>
            <Button
              size="sm"
              data-cut-action="transcript-select-phrase"
              onClick={(event) => { event.stopPropagation(); onSelectPhrase(phrase) }}
            >
              select this phrase
            </Button>
            <span>for Cut, Mute, Ignore, or Reel actions.</span>
          </div>
        )}
      </Hint>
    </article>
  )
}

export default function TranscriptPhraseList({
  entries,
  scope,
  playheadMs,
  selection,
  onSeek,
  onWordDown,
  onWordEnter,
  onWordActivate,
  onSelectPhrase,
  labelOf,
  onShowProgram,
  clipEmpty = 'no-selection',
}: TranscriptPhraseListProps) {
  const rootRef = useRef<HTMLDivElement>(null)
  const followingRef = useRef(false)
  const [followPaused, setFollowPaused] = useState(false)
  const [windowStart, setWindowStart] = useState(0)
  const phrases = useMemo(() => groupTimelinePhrases(entries), [entries])
  const activeIndex = useMemo(() => activePhraseIndex(phrases, playheadMs), [phrases, playheadMs])
  const lastWindowStart = Math.max(0, phrases.length - TRANSCRIPT_PHRASE_RENDER_LIMIT)
  const { start: boundedStart, phrases: visiblePhrases } = useMemo(
    () => boundedPhraseWindow(phrases, windowStart),
    [phrases, windowStart],
  )
  const windowStarts = useMemo(
    () => phraseWindowStarts(phrases.length, boundedStart),
    [boundedStart, phrases.length],
  )

  useEffect(() => {
    if (activeIndex < 0 || followPaused) return
    if (activeIndex < boundedStart || activeIndex >= boundedStart + TRANSCRIPT_PHRASE_RENDER_LIMIT) {
      setWindowStart(Math.max(0, Math.min(lastWindowStart, activeIndex - 12)))
    }
  }, [activeIndex, boundedStart, followPaused, lastWindowStart])

  useEffect(() => {
    const scroller = rootRef.current?.closest<HTMLElement>('.panel__body')
    if (!scroller) return
    const onScroll = () => {
      if (!followingRef.current) setFollowPaused(true)
    }
    scroller.addEventListener('scroll', onScroll, { passive: true })
    return () => scroller.removeEventListener('scroll', onScroll)
  }, [])

  useEffect(() => {
    if (activeIndex < 0 || followPaused) return
    const active = rootRef.current?.querySelector<HTMLElement>('[data-cut-transcript-phrase-active]')
    if (!active) return
    followingRef.current = true
    active.scrollIntoView({ block: 'nearest', behavior: 'smooth' })
    const release = window.setTimeout(() => { followingRef.current = false }, 180)
    return () => window.clearTimeout(release)
  }, [activeIndex, followPaused, boundedStart])

  const resumeFollow = useCallback(() => setFollowPaused(false), [])

  if (entries.length === 0) {
    return (
      <div className="tx__empty" data-cut-timeline-empty>
        <EmptyState
          variant="no-selection"
          form="rail"
          text={scope === 'clip' ? CLIP_WORDS_EMPTY_SENTENCE[clipEmpty] : 'No words on the timeline yet.'}
          action={scope === 'clip' && onShowProgram
            ? <Button data-cut-action="transcript-show-program" onClick={onShowProgram}>Show whole program</Button>
            : undefined}
        />
      </div>
    )
  }

  return (
    <div
      ref={rootRef}
      className="tpx"
      data-cut-timeline-view={scope}
      data-cut-transcript-phrase-list
      data-cut-transcript-follow={followPaused ? 'paused' : 'following'}
      data-cut-transcript-playhead={playheadMs}
      onWheel={() => setFollowPaused(true)}
      onTouchStart={() => setFollowPaused(true)}
    >
      <div className="tpx__toolbar">
        <span data-cut-transcript-window>{boundedStart + 1}–{Math.min(phrases.length, boundedStart + TRANSCRIPT_PHRASE_RENDER_LIMIT)} of {phrases.length} phrases</span>
        <label className="tpx__window-picker">
          <span>Phrase range</span>
          <Select
            size="sm"
            fit="widest"
            data-cut-action="transcript-phrase-window"
            aria-label="Choose transcript phrase range"
            options={windowStarts.map((start) => ({ value: start, label: `${start + 1}–${Math.min(phrases.length, start + TRANSCRIPT_PHRASE_RENDER_LIMIT)}` }))}
            value={boundedStart}
            onChange={(value) => setWindowStart(value)}
          />
        </label>
        {followPaused && <Button size="sm" data-cut-transcript-resume-follow onClick={resumeFollow}>Resume follow</Button>}
      </div>
      {visiblePhrases.map((phrase, index) => (
        <PhraseRow
          key={phrase.id}
          phrase={phrase}
          active={boundedStart + index === activeIndex}
          selection={selection}
          onSeek={onSeek}
          onWordDown={onWordDown}
          onWordEnter={onWordEnter}
          onWordActivate={onWordActivate}
          onSelectPhrase={onSelectPhrase}
          labelOf={labelOf}
        />
      ))}
    </div>
  )
}
