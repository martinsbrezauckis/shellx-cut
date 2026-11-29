import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { TemporalRange, formatTemporalTime } from '../../components/TemporalNavigation'
import { callVerb, type Project } from '../../lib/client'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { Button, Checkbox } from '../../ds/controls'
import { NumberField, Select, TextField } from '../../ds/inputs'
import { failureText } from './inspectorFeedback'
import './caption-bulk.css'

type CaptionBulkPreview = {
  project_revision: string
  preview_hash: string
  scope: { track: string; range_ms: [number, number] | null; summary: string }
  match_count: number
  affected_cue_count: number
  rows: CaptionBulkRow[]
  rows_limit: number
  omitted_rows: number
  can_apply: boolean
  timing_refresh: { available: boolean; reason?: string }
}

type CaptionBulkRow = {
  cue_id: string
  range_ms: [number, number]
  text: string
  replacement_text: string
  match_ranges_utf16: Array<[number, number]>
}

interface CaptionBulkSectionProps {
  project: Project | null
  onSeek: (atMs: number) => void
}

function requestId() {
  const suffix = typeof crypto?.randomUUID === 'function'
    ? crypto.randomUUID()
    : `${Date.now()}-${Math.random().toString(36).slice(2)}`
  return `caption-bulk-${suffix}`
}

function highlightedText(text: string, ranges: Array<[number, number]>) {
  let cursor = 0
  const parts: ReactNode[] = []
  ranges.forEach(([start, end], index) => {
    if (start > cursor) parts.push(text.slice(cursor, start))
    parts.push(<mark key={`${start}-${end}-${index}`}>{text.slice(start, end)}</mark>)
    cursor = end
  })
  if (cursor < text.length) parts.push(text.slice(cursor))
  return parts
}

/** Inline reviewed find-and-replace for a single caption track. */
export default function CaptionBulkSection({ project, onSeek }: CaptionBulkSectionProps) {
  const tracks = useMemo(
    () => (project?.tracks ?? []).filter((track) => track.kind === 'caption'),
    [project],
  )
  const [track, setTrack] = useState('')
  const [find, setFind] = useState('')
  const [replaceWith, setReplaceWith] = useState('')
  const [matchMode, setMatchMode] = useState<'contains' | 'whole_word'>('contains')
  const [caseSensitive, setCaseSensitive] = useState(false)
  const [rangeEnabled, setRangeEnabled] = useState(false)
  const [rangeStart, setRangeStart] = useState(0)
  const [rangeEnd, setRangeEnd] = useState(0)
  const [preview, setPreview] = useState<CaptionBulkPreview | null>(null)
  const [currentIndex, setCurrentIndex] = useState(0)
  const [refreshTiming, setRefreshTiming] = useState(false)
  const [busy, setBusy] = useState<'preview' | 'apply' | ''>('')
  const [note, setNote] = useState<string | null>(null)
  // A reply that arrives after the search text changed belongs to an old search: it is dropped.
  const inputsVersion = useRef(0)

  useEffect(() => {
    if (!tracks.some((candidate) => candidate.id === track)) {
      setTrack(tracks[0]?.id ?? '')
    }
  }, [tracks, track])

  useEffect(() => {
    inputsVersion.current += 1
    setPreview(null)
    setCurrentIndex(0)
    setRefreshTiming(false)
  }, [track, find, replaceWith, matchMode, caseSensitive, rangeEnabled, rangeStart, rangeEnd])

  const scopeRange = rangeEnabled ? [Math.max(0, Math.round(rangeStart)), Math.max(0, Math.round(rangeEnd))] as [number, number] : undefined
  const current = preview?.rows[currentIndex] ?? null
  const canPreview = !!project && !!track && find.length > 0 && busy === ''
  const canApply = !!preview?.can_apply && busy === ''
  const previewAnswer = useControl('caption-bulk-preview', { 'field.required-missing': find.length === 0 })
  const rows = preview?.rows.length ?? 0
  const previousAnswer = useControl('caption-bulk-previous', { 'inspector.bulk-one-match': rows < 2 })
  const nextAnswer = useControl('caption-bulk-next', { 'inspector.bulk-one-match': rows < 2 })
  const timingAnswer = useControl('caption-bulk-timing', { 'inspector.bulk-no-word-timing': !!preview && !preview.timing_refresh.available })
  const applyAnswer = useControl('caption-bulk-apply')

  const previewMatches = async () => {
    if (!canPreview) return
    setBusy('preview')
    setNote(null)
    const version = inputsVersion.current
    const result = await callVerb('captions.bulk_preview', {
      track,
      find,
      replace_with: replaceWith,
      match_mode: matchMode,
      case_sensitive: caseSensitive,
      ...(scopeRange ? { range_ms: scopeRange } : {}),
    })
    setBusy('')
    if (version !== inputsVersion.current) return
    if (result.ok) {
      const next = result.result as CaptionBulkPreview
      setPreview(next)
      setCurrentIndex(0)
      setRefreshTiming(false)
      setNote(next.match_count === 0 ? 'No matching captions in this scope.' : null)
    } else {
      setNote(failureText(result, 'The replacements could not be previewed. Try again.'))
    }
  }

  const applyMatches = async () => {
    if (!preview || !canApply) return
    setBusy('apply')
    setNote(null)
    const result = await callVerb('captions.bulk_apply', {
      preview_hash: preview.preview_hash,
      refresh_timing: refreshTiming,
      request_id: requestId(),
      expected_revision: preview.project_revision,
      rationale: 'inspector: reviewed caption find and replace',
    })
    setBusy('')
    if (result.ok) {
      setPreview(null)
      setRefreshTiming(false)
      setNote(`Replaced ${preview.match_count} match${preview.match_count === 1 ? '' : 'es'} in one Undo step.`)
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      // Preserve every input and the visible preview on refusal so the editor
      // can inspect the conflict and explicitly refresh it.
      setNote(failureText(result, 'The captions could not be replaced. Try again.'))
    }
  }

  const step = (delta: number) => {
    if (!preview?.rows.length) return
    const next = (currentIndex + delta + preview.rows.length) % preview.rows.length
    setCurrentIndex(next)
    onSeek(preview.rows[next].range_ms[0])
  }

  return (
    <section className="insp__group insp__caption-bulk" data-cut-inspector-group="caption-bulk">
      <div className="insp__group-title insp__group-title--sub">Find & replace captions</div>
      <AvailabilityGroup id="caption-bulk-area" conditions={{ 'inspector.no-captions': tracks.length === 0 }} blocked="replace" reasonClassName="insp__hint">
      <div className="insp__row">
        <Select
          data-cut-caption-bulk-track
          aria-label="Caption track to search"
          value={track || null}
          options={tracks.map((candidate) => ({ value: candidate.id, label: candidate.id }))}
          onChange={(value) => setTrack(value)}
        />
        <Select
          data-cut-caption-bulk-match-mode
          aria-label="How the search text matches a caption"
          value={matchMode}
          options={[{ value: 'contains', label: 'Contains' }, { value: 'whole_word', label: 'Whole word' }]}
          onChange={(value) => setMatchMode(value as 'contains' | 'whole_word')}
        />
      </div>
      <div className="insp__field">
        <TextField
          data-cut-caption-bulk-find
          aria-label="Find in captions"
          value={find}
          placeholder="Find in captions…"
          onChange={(event) => setFind(event.target.value)}
          onKeyDown={(event) => { if (event.key === 'Enter') void previewMatches() }}
        />
      </div>
      <div className="insp__field">
        <TextField
          data-cut-caption-bulk-replace
          aria-label="Replace with"
          value={replaceWith}
          placeholder="Replace with (empty removes text)"
          onChange={(event) => setReplaceWith(event.target.value)}
          onKeyDown={(event) => { if (event.key === 'Enter') void previewMatches() }}
        />
      </div>
      <div className="insp__row">
        <Checkbox
          data-cut-caption-bulk-case-sensitive
          label="Match case"
          checked={caseSensitive}
          onChange={(event) => setCaseSensitive(event.target.checked)}
        />
        <Checkbox
          data-cut-caption-bulk-range-enabled
          label="Limit to timeline range"
          checked={rangeEnabled}
          onChange={(event) => setRangeEnabled(event.target.checked)}
        />
      </div>
      {rangeEnabled && (
        <div className="insp__row" data-cut-caption-bulk-range>
          <NumberField size="sm" data-cut-caption-bulk-range-start label="Start" min={0} step={1} value={rangeStart}
            onPreview={(value) => setRangeStart(value)} onCommit={(value) => setRangeStart(value)} />
          <NumberField size="sm" data-cut-caption-bulk-range-end label="End" min={0} step={1} value={rangeEnd}
            onPreview={(value) => setRangeEnd(value)} onCommit={(value) => setRangeEnd(value)} />
          <span className="insp__hint">ms</span>
        </div>
      )}
      <div className="insp__row">
        <Button
          data-cut-action="caption-bulk-preview"
          tooltip="Preview exact caption changes before they are applied"
          busy={busy === 'preview'}
          availability={previewAnswer}
          onClick={() => void previewMatches()}
        >{busy === 'preview' ? 'Previewing…' : 'Preview'}</Button>
        <span className="insp__hint" data-cut-caption-bulk-scope>
          {preview?.scope.summary ?? (scopeRange ? `${track || 'Caption track'} · ${scopeRange[0]}–${scopeRange[1]} ms` : `${track || 'Caption track'} · entire timeline`)}
        </span>
      </div>
      {preview && preview.match_count > 0 && (
        <div className="insp__caption-bulk-preview" data-cut-caption-bulk-preview>
          <div className="insp__row insp__caption-bulk-nav">
            <Button data-cut-action="caption-bulk-previous" availability={previousAnswer} onClick={() => step(-1)}>Previous</Button>
            <span className="insp__hint" data-cut-caption-bulk-count>
              {preview.match_count} match{preview.match_count === 1 ? '' : 'es'} · {preview.affected_cue_count} caption{preview.affected_cue_count === 1 ? '' : 's'}
            </span>
            <Button data-cut-action="caption-bulk-next" availability={nextAnswer} onClick={() => step(1)}>Next</Button>
          </div>
          {current && (
            <article className="insp__caption-bulk-hit" data-cut-caption-bulk-current-cue={current.cue_id}>
              <div className="insp__caption-bulk-hit-meta">
                Caption {currentIndex + 1} of {preview.rows.length}
                <TemporalRange
                  rangeMs={current.range_ms}
                  className="insp__hint"
                  data={{ 'data-cut-caption-bulk-current-range': current.cue_id }}
                  tooltip="Seek to this caption's exact timeline range"
                  onActivate={onSeek}
                />
              </div>
              <p className="insp__caption-bulk-before" data-cut-caption-bulk-highlight>{highlightedText(current.text, current.match_ranges_utf16)}</p>
              <p className="insp__caption-bulk-after" data-cut-caption-bulk-replacement-preview>→ {current.replacement_text || '∅ (remove matched text)'}</p>
            </article>
          )}
          {preview.omitted_rows > 0 && <p className="insp__hint" data-cut-caption-bulk-bounded>Showing the first {preview.rows_limit} of {preview.affected_cue_count} reviewed captions. Replace applies all reviewed matches.</p>}
          <Checkbox data-cut-caption-bulk-refresh-timing data-cut-action="caption-bulk-timing" label="Refresh timing from the transcript words" reasonPlace="inline"
            checked={refreshTiming} availability={timingAnswer} onChange={(event) => setRefreshTiming(event.target.checked)} />
          <div className="insp__row">
            <Button
              variant="primary"
              data-cut-action="caption-bulk-apply"
              tooltip={`Replace ${preview.match_count} reviewed match${preview.match_count === 1 ? '' : 'es'} as one Undo step`}
              busy={busy === 'apply'}
              availability={applyAnswer}
              onClick={() => void applyMatches()}
            >{busy === 'apply' ? 'Replacing…' : `Replace ${preview.match_count}`}</Button>
          </div>
        </div>
      )}
      {note && <p className="insp__hint" data-cut-caption-bulk-note>{note}</p>}
      </AvailabilityGroup>
      {current && <span className="sr-only">Current caption begins at {formatTemporalTime(current.range_ms[0])}</span>}
    </section>
  )
}
