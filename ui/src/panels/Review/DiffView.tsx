// panels/Review/DiffView.tsx — the DIFF tab: two checkpoint
// selectors → project.diff{from,to} → summary chips (clips added/removed/
// moved, Δduration, tracks touched) + the op list between, tinted add/del
// per office-suite .diff-line semantics (removal verbs red, insert green).
// Callers: Review/index.tsx. Deps: ./shared, lib/client types.

import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import type { OpRecord, Project } from '../../lib/client'
import { dispatchVerb, effectsSummary, fmtDur, opSeekMs } from './shared'
import { Availability, AvailabilityGroup } from '../../lib/availability'
import { operationLabel, operationNote } from './opGroupModel'
import { List, Row } from '../../ds/containers'
import { Badge, Button } from '../../ds/controls'
import { Select, type SelectOption } from '../../ds/inputs'
import { emptyPlace, openSurface } from './ReviewStart'
import { comparePointCount, nothingToCompare, SAME_POINT_ERROR } from './reviewConditions'

export interface DiffViewProps {
  project: Project | null
  /** Live op log — supplies the HEAD option (diff up to the latest op). */
  ops: OpRecord[]
  onSeek: (atMs: number) => void
  request?: { from: string; to: string; nonce: number } | null
}

/** project.diff result shape (timeline/op-log contract: ops + computed summary). The server
 * emits clip-id ARRAYS for added/removed/moved and per-track ranges for
 * tracks_touched ({track, ranges_ms}); plain counts/names are also accepted
 * defensively. */
interface DiffSummary {
  from_op?: string
  to_op?: string
  ops?: OpRecord[]
  clips_added?: string[] | number
  clips_removed?: string[] | number
  clips_moved?: string[] | number
  duration_delta_ms?: number
  tracks_touched?: Array<string | { track?: string; ranges_ms?: [number, number][] }>
}

/** Clip-set size whichever shape the field arrived in (id array or count). */
function clipCount(v: string[] | number | undefined): number {
  return Array.isArray(v) ? v.length : typeof v === 'number' ? v : 0
}

/** Removal-ish verbs tint red, additive verbs green — glanceable op polarity. */
function opTint(verb: string): 'del' | 'add' | '' {
  if (/cut_words|remove_silences|remove_fillers|ripple_delete|remove_marker/.test(verb)) return 'del'
  if (/insert|import|generate|add_marker/.test(verb)) return 'add'
  return ''
}

export default function DiffView({ project, ops, onSeek, request }: DiffViewProps) {
  const checkpoints = project?.checkpoints ?? []
  const headOp = ops.length > 0 ? ops[ops.length - 1].op_id : null
  const [from, setFrom] = useState('')
  const [to, setTo] = useState('')
  const [diff, setDiff] = useState<DiffSummary | null>(null)
  const [error, setError] = useState('')
  const defaultsSeededRef = useRef(false)
  // D91: fewer than two points to compare: one sentence and its step in place of the selectors.
  const points = comparePointCount(checkpoints.map((cp) => cp.id), headOp, [request?.from ?? '', request?.to ?? ''])
  const defaultsSeedKey = `${project?.name ?? ''}|${checkpoints.map((cp) => cp.id).join(',')}`

  // Sensible defaults once per project/checkpoint set: oldest checkpoint → HEAD.
  useEffect(() => {
    defaultsSeededRef.current = false
  }, [defaultsSeedKey])

  useEffect(() => {
    if (!request?.from || !request.to) return
    defaultsSeededRef.current = true
    setFrom(request.from)
    setTo(request.to)
  }, [request?.nonce, request?.from, request?.to])

  useEffect(() => {
    if (defaultsSeededRef.current) return
    if (checkpoints.length === 0 && !headOp) return
    defaultsSeededRef.current = true
    if (!from && checkpoints.length > 0) setFrom(checkpoints[0].id)
    if (!to && (checkpoints.length > 1 || headOp)) setTo(checkpoints.length > 1 ? checkpoints[checkpoints.length - 1].id : headOp ?? '')
  }, [checkpoints, headOp, from, to])

  const run = useCallback(async () => {
    if (!from || !to || from === to) {
      setDiff(null)
      setError(from && from === to ? SAME_POINT_ERROR : '')
      return
    }
    setError('')
    const r = await dispatchVerb('project.diff', { from, to })
    if (r.ok) setDiff((r.result ?? {}) as DiffSummary)
    else {
      setDiff(null)
      setError(r.error?.message ?? 'diff failed')
    }
  }, [from, to])

  useEffect(() => {
    void run()
  }, [run])

  const chips = useMemo(() => {
    if (!diff) return []
    const out: Array<{ label: string; cls: string }> = []
    const added = clipCount(diff.clips_added)
    const removed = clipCount(diff.clips_removed)
    const moved = clipCount(diff.clips_moved)
    if (added) out.push({ label: `+${added} clips`, cls: 'rr-chip--add' })
    if (removed) out.push({ label: `−${removed} clips`, cls: 'rr-chip--del' })
    if (moved) out.push({ label: `~${moved} moved`, cls: '' })
    if (typeof diff.duration_delta_ms === 'number' && diff.duration_delta_ms !== 0) {
      const d = diff.duration_delta_ms
      out.push({ label: `Δ ${d > 0 ? '+' : '−'}${fmtDur(Math.abs(d))}`, cls: d < 0 ? 'rr-chip--del' : 'rr-chip--add' })
    }
    // tracks_touched entries are {track, ranges_ms} (timeline/op-log contract per-track ranges).
    const tracks = (diff.tracks_touched ?? [])
      .map((t) => (typeof t === 'string' ? t : (t?.track ?? '')))
      .filter(Boolean)
    if (tracks.length) out.push({ label: tracks.join(' '), cls: '' })
    return out
  }, [diff])

  // The comparison points in the person's words (no edit ids on screen; the id is the option's value).
  const options: SelectOption[] = [
    ...checkpoints.map((cp) => ({ value: cp.id, label: cp.name })),
    ...(headOp ? [{ value: headOp, label: 'Current edit' }] : []),
    ...[from, to].filter((ref, index, refs) =>
      ref
      && refs.indexOf(ref) === index
      && ref !== headOp
      && !checkpoints.some((checkpoint) => checkpoint.id === ref),
    ).map((ref) => ({ value: ref, label: 'Earlier edit' })),
  ]
  const sameError = error === SAME_POINT_ERROR

  return (
    // D91: fewer than two points to compare: one sentence and its step (Open Recipes) instead of the selectors.
    <AvailabilityGroup
      id="review-diff-points"
      conditions={{ 'review.nothing-to-compare': nothingToCompare(points) }}
      blocked="replace"
      renderEmpty={(answer, line) => emptyPlace(answer, line,
        <Button variant="cut" size="sm" data-cut-action="review-open-recipes" onClick={() => openSurface('recipes')}>Open Recipes</Button>)}
    >
    <div className="rr-diff" data-cut-diff="">
      <div className="rr-diff__selectors">
        <Select
          className="rr-diff__sel" data-cut-diff-from="" data-cut-value={from} aria-label="Compare from" placeholder="From"
          options={options} value={from || null} invalid={sameError} onChange={setFrom}
        />
        <span className="rr-diff__arrow">→</span>
        <Select
          className="rr-diff__sel" data-cut-diff-to="" data-cut-value={to} aria-label="Compare to" placeholder="To"
          options={options} value={to || null} invalid={sameError} onChange={setTo}
        />
      </div>
      {error && <div className="rr-diff__error" role="alert">{error}</div>}
      {/* D94: an empty result says how to begin */}
      {!error && !diff && (!from || !to) && <div className="rr-diff__hint" data-cut-diff-hint="">Choose two comparison points.</div>}
      {diff && (
        <>
          <div className="rr-diff__chips">
            {chips.map((c, i) => (
              <Badge key={i} className={`rr-chip ${c.cls}`} status={c.cls === 'rr-chip--add' ? 'success' : c.cls === 'rr-chip--del' ? 'error' : 'neutral'}>
                {c.label}
              </Badge>
            ))}
            {chips.length === 0 && <Badge className="rr-chip">No changes</Badge>}
          </div>
          <List className="rr-diff__ops" label="Compared edits" density="dense">
            {(diff.ops ?? []).map((op, i) => {
              const ms = opSeekMs(op)
              const label = <span className="rr-diff__op-verb" data-change={opTint(op.verb)}>{operationLabel(op)}</span>
              const summary = <span className="rr-diff__op-fx">{effectsSummary(op) || op.op_id}</span>
              return (
                <li key={`${op.op_id}-${i}`}>
                  <Availability rule="history.seek" subject={{ operation: { timelinePosition: ms } }}
                    replacement={<div className="rr-diff__note">{label}{summary}</div>}>
                    <Row
                      as="div" role="button" rowKey={op.op_id}
                      primary={label}
                      data-cut-action="diff-seek"
                      data-cut-diff-op={op.op_id}
                      onActivate={() => { if (ms !== null) onSeek(ms) }}
                      tooltip={operationNote(op) ?? undefined}
                    >
                      {summary}
                    </Row>
                  </Availability>
                </li>
              )
            })}
          </List>
        </>
      )}
    </div>
    </AvailabilityGroup>
  )
}
