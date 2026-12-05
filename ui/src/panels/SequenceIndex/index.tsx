import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import {
  callVerb,
  type Project,
  type SequenceIndexResult,
  type SequenceIndexClipRow,
  type SequenceIndexMarkerRow,
} from '../../lib/client'
import { Icon } from '../../icons'
import { writeClipboardText } from '../../lib/clipboard'
import { Button, IconButton, Segmented } from '../../ds/controls'
import { Row } from '../../ds/containers'
import { Select, TextField } from '../../ds/inputs'
import { EmptyState, Loading, Notice } from '../../ds/feedback'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { humanFailureMessage } from '../../lib/userActionFeedback'
import { stepFor } from '../drawers/StartState'
import '../drawers/drawers.css'
import { sequenceIndexCsv } from './csv'
import './sequenceIndex.css'

export { sequenceIndexCsv } from './csv'
import { Hint } from '../../components/Hint'

type IndexKind = 'all' | 'clip' | 'marker'
type TrackFilter = '' | 'video' | 'audio' | 'caption'
type StatusFilter = 'all' | 'issues' | 'offline' | 'gaps' | 'effects' | 'hidden' | 'locked' | 'muted'

export interface SequenceIndexProps {
  project: Project | null
  onSequenceChanged: () => void | Promise<void>
}

function formatTime(ms: number): string {
  const totalSeconds = Math.max(0, ms) / 1000
  const minutes = Math.floor(totalSeconds / 60)
  const seconds = totalSeconds - minutes * 60
  return `${String(minutes).padStart(2, '0')}:${seconds.toFixed(3).padStart(6, '0')}`
}

function rowKey(row: SequenceIndexClipRow | SequenceIndexMarkerRow): string {
  return `${row.sequence_id}:${row.kind}:${row.id}:${row.at_ms}`
}

function clipBadges(row: SequenceIndexClipRow): Array<{ label: string; kind: string }> {
  const badges: Array<{ label: string; kind: string }> = []
  const effects = row.effects ?? []
  if (row.clip_kind === 'gap') badges.push({ label: 'Gap', kind: 'issue' })
  if (row.offline) badges.push({ label: 'Offline', kind: 'issue' })
  if (effects.length > 0) badges.push({
    label: effects.length === 1 ? effects[0].replaceAll('_', ' ') : `${effects.length} effects`,
    kind: 'effect',
  })
  if (row.track_visible === false) badges.push({ label: 'Hidden', kind: 'track' })
  if (row.track_locked === true) badges.push({ label: 'Locked', kind: 'track' })
  if (row.track_muted === true) badges.push({ label: 'Muted', kind: 'track' })
  return badges
}

export default function SequenceIndex({ project, onSequenceChanged }: SequenceIndexProps) {
  const [q, setQ] = useState('')
  const [appliedQuery, setAppliedQuery] = useState('')
  const [kind, setKind] = useState<IndexKind>('all')
  const [sequence, setSequence] = useState('')
  const [trackKind, setTrackKind] = useState<TrackFilter>('')
  const [status, setStatus] = useState<StatusFilter>('all')
  const [result, setResult] = useState<SequenceIndexResult | null>(null)
  const [busy, setBusy] = useState(false)
  const [opening, setOpening] = useState<string | null>(null)
  const [copyState, setCopyState] = useState<'idle' | 'copied' | 'error'>('idle')
  const [err, setErr] = useState<string | null>(null)
  const loadGeneration = useRef(0)

  const sequenceOptions = useMemo(() => {
    if (!project) return []
    if (project.sequences && project.sequences.length > 0) {
      return project.sequences.map((item) => ({ id: item.id, name: item.name }))
    }
    return [{ id: project.active_sequence ?? 'seq1', name: 'Main' }]
  }, [project])
  const projectKey = `${project?.name ?? ''}:${project?.active_sequence ?? ''}:${sequenceOptions.map((item) => `${item.id}:${item.name}`).join('|')}`

  useEffect(() => {
    if (sequence && !sequenceOptions.some((item) => item.id === sequence)) setSequence('')
  }, [sequence, sequenceOptions])

  const load = useCallback(async () => {
    const generation = ++loadGeneration.current
    if (!project) {
      setResult(null)
      setBusy(false)
      setErr(null)
      return
    }
    setBusy(true)
    setErr(null)
    try {
      const response = await callVerb('project.sequence_index', {
        query: appliedQuery,
        kind,
        sequence: sequence || undefined,
        track_kind: trackKind || undefined,
        status: status === 'all' ? undefined : status,
        limit: 200,
      })
      if (generation !== loadGeneration.current) return
      if (response.ok && response.result) setResult(response.result)
      else {
        setResult(null)
        setErr(humanFailureMessage(response.error, 'The index could not be searched. Try again.'))
      }
    } catch {
      if (generation !== loadGeneration.current) return
      setResult(null)
      setErr('Cut did not answer. Try again.')
    } finally {
      if (generation === loadGeneration.current) setBusy(false)
    }
  }, [appliedQuery, kind, project, sequence, status, trackKind])

  useEffect(() => {
    void load()
  }, [load, projectKey])

  const submit = () => {
    const next = q.trim()
    if (next === appliedQuery) void load()
    else setAppliedQuery(next)
  }

  const openRow = async (row: SequenceIndexClipRow | SequenceIndexMarkerRow) => {
    if (!project) return
    const key = rowKey(row)
    setOpening(key)
    setErr(null)
    try {
      if (row.sequence_id !== (project.active_sequence ?? 'seq1')) {
        const switched = await callVerb('project.sequence_switch', {
          id: row.sequence_id,
          rationale: 'human: open In timeline result',
        })
        if (!switched.ok) {
          setErr(humanFailureMessage(switched.error, 'That sequence could not be opened. Try again.'))
          return
        }
        await onSequenceChanged()
      }
      const jumped = await callVerb('ui.playhead', { at_ms: Math.round(row.at_ms) })
      if (!jumped.ok) setErr(humanFailureMessage(jumped.error, 'The playhead could not be moved. Try again.'))
      else document.dispatchEvent(new CustomEvent('cut:focus-preview'))
    } catch {
      setErr('Cut did not answer. Try again.')
    } finally {
      setOpening(null)
    }
  }

  const openSource = (row: SequenceIndexClipRow) => {
    if (!row.asset) return
    document.dispatchEvent(new CustomEvent('cut:open-source-monitor', {
      detail: { asset: row.asset, at_ms: Math.round(row.src_in_ms ?? 0) },
    }))
  }

  const copyCsv = async () => {
    if (!result || !result.results || result.results.length === 0) return
    setCopyState('idle')
    try {
      await writeClipboardText(sequenceIndexCsv(result.results))
      setCopyState('copied')
    } catch {
      setCopyState('error')
    }
    window.setTimeout(() => setCopyState('idle'), 2200)
  }

  const copyAnswer = useControl('sequence-index-copy', { 'drawers.no-rows-to-copy': result !== null && (result.results ?? []).length === 0 })
  const filtered = appliedQuery !== '' || kind !== 'all' || sequence !== '' || trackKind !== '' || status !== 'all'
  const clearFilters = () => { setQ(''); setAppliedQuery(''); setKind('all'); setSequence(''); setTrackKind(''); setStatus('all') }

  return (
    <section className="si" data-cut-sequence-index aria-label="In timeline">
      <AvailabilityGroup
        id="sequence-index-start" conditions={{ 'project.none': project === null }} blocked="replace"
        renderEmpty={(answer, line) => {
          const step = stepFor(answer)
          return (
            <div className="si__empty" data-cut-sequence-index-empty>
              <EmptyState
                form="rail" variant="no-content" answer={answer} group={line.group} id={line.id}
                action={step ? <Button variant={answer.rule === 'project.none' || answer.rule === 'project.no-media' ? 'secondary' : 'cut'} data-cut-action="sequence-index-start-step" onClick={step.run}>{step.label}</Button> : undefined}
              />
            </div>
          )
        }}
      >
        <>
          <div className="si__search">
            <TextField
              variant="search"
              aria-label="Search clips and markers"
              data-cut-sequence-index-query
              value={q}
              onChange={(event) => setQ(event.target.value)}
              onKeyDown={(event) => { if (event.key === 'Enter') submit() }}
              onClear={() => setQ('')}
              clearProps={{ 'data-cut-action': 'sequence-index-query-clear' } as never}
              placeholder="Search clips and markers"
            />
            <IconButton label="Search in timeline" tooltip="Search this project's timelines" icon={<Icon name="search" size={14} />} busy={busy ? 'quiet' : undefined} data-cut-sequence-index-search onClick={submit} />
          </div>

          <div className="si__toolbar">
            <Segmented
              label="Result kind"
              mode="toggle"
              size="sm"
              block
              value={kind}
              onChange={(next) => {
                const value = next as IndexKind
                setKind(value)
                if (value === 'marker') {
                  setStatus('all')
                  setTrackKind('')
                }
              }}
              options={(['all', 'clip', 'marker'] as IndexKind[]).map((value) => ({
                value,
                label: value === 'all' ? 'All' : value === 'clip' ? 'Clips' : 'Markers',
                props: { 'data-cut-sequence-index-kind': value },
              }))}
            />

            <div className="si__filters">
              <Select
                aria-label="Sequence" data-cut-sequence-index-sequence value={sequence}
                options={[{ value: '', label: 'All sequences' }, ...sequenceOptions.map((item) => ({ value: item.id, label: item.name }))]}
                onChange={(value) => setSequence(value)}
              />
              <Select
                aria-label="Track"
                data-cut-sequence-index-track
                value={trackKind}
                options={[{ value: '', label: 'All tracks' }, { value: 'video', label: 'Video' }, { value: 'audio', label: 'Audio' }, { value: 'caption', label: 'Captions' }]}
                onChange={(value) => {
                  const next = value as TrackFilter
                  setTrackKind(next)
                  if (next && kind === 'marker') setKind('clip')
                }}
              />
              <Select
                aria-label="Status"
                data-cut-sequence-index-status
                value={status}
                options={[
                  { value: 'all', label: 'All status' }, { value: 'issues', label: 'Issues' }, { value: 'offline', label: 'Offline' }, { value: 'gaps', label: 'Gaps' },
                  { value: 'effects', label: 'With effects' }, { value: 'hidden', label: 'Hidden tracks' }, { value: 'locked', label: 'Locked tracks' }, { value: 'muted', label: 'Muted tracks' },
                ]}
                onChange={(value) => {
                  const next = value as StatusFilter
                  setStatus(next)
                  if (next !== 'all' && kind === 'marker') setKind('clip')
                }}
              />
            </div>
          </div>

          {err && <Notice tone="error" live="assertive" data-cut-sequence-index-error onDismiss={() => setErr(null)} dismissLabel="Dismiss" dismissProps={{ 'data-cut-sequence-index-error-dismiss': '' }}>{err}</Notice>}
          {result && (
            <div className="si__summary" data-cut-sequence-index-summary>
              <span>{result.total} result{result.total === 1 ? '' : 's'}</span>
              <span>
                {result.clip_count} clip{result.clip_count === 1 ? '' : 's'} /{' '}
                {result.marker_count} marker{result.marker_count === 1 ? '' : 's'}
              </span>
              {result.issue_count > 0 && <span>{result.issue_count} issue{result.issue_count === 1 ? '' : 's'}</span>}
              {result.truncated && <span>first 200 shown</span>}
              <span className="si__copy-status" role="status">
                {copyState === 'copied' ? 'CSV copied' : copyState === 'error' ? 'Copy failed' : ''}
              </span>
              <IconButton
                size="xs"
                label="Copy shown rows as CSV"
                icon={<Icon name="copy" size={14} />}
                availability={copyAnswer}
                data-cut-sequence-index-copy
                data-cut-action="sequence-index-copy"
                onClick={() => void copyCsv()}
              />
            </div>
          )}

          <div className="si__results" data-cut-sequence-index-results>
            {busy && !result && <Loading label="Loading the index" />}
            {!busy && result !== null && (result.results ?? []).length === 0 && (
              filtered
                ? <EmptyState form="rail" variant="no-content" text="No matching clips or markers." action={<Button variant="cut" data-cut-action="sequence-index-clear" onClick={clearFilters}>Clear search and filters</Button>} />
                : <EmptyState form="rail" variant="no-content" text="This project has no clips or markers yet." />
            )}
            {(result?.results ?? []).map((row) => {
              const key = rowKey(row)
              const clip = row.kind === 'clip' ? row : null
              const badges = clip ? clipBadges(clip) : []
              return (
                <Row
                  as="div" role="group" className="si__row" rowKey={key} key={key}
                  aria-label={`Open ${row.label} in ${row.sequence_name} at ${formatTime(row.at_ms)}`}
                  data-cut-sequence-index-row={key} data-cut-sequence-index-row-kind={row.kind}
                  data-cut-sequence-index-issues={clip?.issues?.join(',') ?? ''}
                  leading={<Icon name={row.kind === 'marker' ? 'marker' : row.clip_kind === 'gap' ? 'warning' : row.track_kind === 'audio' ? 'audioClip' : row.clip_kind === 'caption' ? 'captions' : 'videoClip'} size={14} tone={clip?.issues?.length ? 'warn' : 'default'} />}
                  primary={<Hint as="strong" describe={false} tip={row.label}>{row.label}</Hint>}
                  secondary={`${row.sequence_name} / ${row.kind === 'clip' ? `${row.track_id} / ` : ''}${formatTime(row.at_ms)}`}
                  busy={opening === key}
                  onActivate={() => void openRow(row)}
                  actions={<>
                    {clip?.asset && (
                      <IconButton size="sm" label="Open source clip" icon={<Icon name="screenPlay" size={14} />} data-cut-sequence-index-source={key} onClick={() => openSource(clip)} />
                    )}
                    <IconButton size="sm" label="Open sequence and move playhead" icon={<Icon name="playhead" size={14} />} busy={opening === key ? true : undefined} data-cut-sequence-index-open={key} onClick={() => void openRow(row)} />
                  </>}
                >
                  {badges.length > 0 && <Hint as="div" className="si__badges" tip={clip?.effects?.join(', ')}>
                    {badges.map((badge) => <span key={`${badge.kind}:${badge.label}`} data-kind={badge.kind}>{badge.label}</span>)}
                  </Hint>}
                  {row.kind === 'marker' && row.note && <p className="si__note">{row.note}</p>}
                </Row>
              )
            })}
          </div>
        </>
      </AvailabilityGroup>
    </section>
  )
}
