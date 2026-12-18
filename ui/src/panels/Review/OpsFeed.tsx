// panels/Review/OpsFeed.tsx — the OPS tab: live op-log feed.
// Role: rows newest at BOTTOM with auto-follow (pinned to bottom unless the
// user scrolled up); 3-line row anatomy (actor badge + verb + age / rationale
// / effects summary); focused/restored states; hover highlights the
// linked transcript span via the shared op-id bridge. Every actor is badged —
// no un-attributed ops, ever (rule 1 of the feel).
//
// OP-REBASE (engine 4408dbd/211f810): a non-tip mutating op gets a SECOND
// undo affordance — "Undo (keep later edits)" — that calls edit.restore{mode:"rebase"}
// to selectively undo it while keeping later ops. It is visually distinct from
// the plain tip undo (x) and gated behind an inline confirm step (history
// surgery = one extra click, never silent). Ops the engine re-based OVER get a
// transient "kept" indicator (success badge), driven by `keptOps`.
// Callers: Review/index.tsx. Deps: ./shared, lib/client types.

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { OpRecord } from '../../lib/client'
import { Icon } from '../../icons'
import { announceReason } from '../../lib/availability/controlRegistry'
import { availabilitySentence, useControl } from '../../lib/availability'
import { Badge, Button, IconButton } from '../../ds/controls'
import { Disclosure, List, Row } from '../../ds/containers'
import { EmptyState } from '../../ds/feedback'
import { keepLaterUndoShown, plainUndoNotLatest, plainUndoShown, rowFacts, type RowFacts } from './reviewConditions'
import { viaLabel } from './reviewText'
import {
  operationLabel,
  operationNote,
  operationNoteIsOptional,
  groupOperations,
  operationGroupHeading,
  type IndexedOperation,
} from './opGroupModel'
import { effectsSummary, highlightOpTargets, opSeekMs, timeAgo } from './shared'

export interface OpsFeedProps {
  ops: OpRecord[]
  cursor: number
  /** Op ids undone by a later edit.restore (derived server truth). */
  restored: Set<string>
  /** Op ids the newest applied op references but cannot be rebased OUT of yet
   * (the dependents named by a refused rebase) — highlighted + scrolled to. */
  highlightedDeps: Set<string>
  /** Op ids transiently flashing a "kept" indicator after a successful rebase
   * (the rebased_over set) — they were re-based OVER and kept intact. */
  keptOps: Set<string>
  /** The current tip op id (newest applied mutating op). Non-tip mutating ops
   * are the ones that get the rebase affordance; the tip uses plain undo. */
  tipOpId: string | null
  onCursor: (idx: number) => void
  onReject: (opId: string) => void
  /** Selectively undo a non-tip op → edit.restore{mode:"rebase"}. */
  onRebaseReject: (opId: string) => void
  onSeek: (atMs: number) => void
}

// Timeline-mutating classification = lib/ops::mutatesTimeline (the BLOCKLIST
// mirror of the engine), shared with Review/shared.ts + Timeline. Only mutating
// ops are restorable history, so only they get an undo/rebase affordance. Was a
// stale local allowlist that missed edit.grade/title.add/captions.kinetic/….

export default function OpsFeed({
  ops, cursor, restored, highlightedDeps, keptOps, tipOpId,
  onCursor, onReject, onRebaseReject, onSeek,
}: OpsFeedProps) {
  const listRef = useRef<HTMLDivElement>(null)
  const pinnedRef = useRef(true) // auto-follow while the user stays at bottom
  const [, setTick] = useState(0)
  const lastOpId = ops.length > 0 ? ops[ops.length - 1].op_id : ''
  const groups = useMemo(() => groupOperations(ops), [ops])

  // Re-render every 30s so the `time ago` column stays honest.
  useEffect(() => {
    const t = setInterval(() => setTick((n) => n + 1), 30_000)
    return () => clearInterval(t)
  }, [])

  // Auto-follow: new ops keep the feed pinned to bottom unless user scrolled up.
  useEffect(() => {
    if (pinnedRef.current && listRef.current) listRef.current.scrollTop = listRef.current.scrollHeight
  }, [lastOpId])

  // Keep the rows mounted so a hidden cursor or dependency can identify its
  // group. Scroll after Disclosure has revealed it, without moving focus.
  const [opened, setOpened] = useState(new Set<string>())
  const pending = useRef<{ row: Element; options: ScrollIntoViewOptions } | null>(null)
  function reveal(row: Element | null | undefined, options: ScrollIntoViewOptions) {
    if (!row) return
    const id = row.closest<HTMLElement>('[data-cut-op-group]')?.dataset.cutOpGroup
    if (id && row.closest('[hidden]')) {
      pending.current = { row, options }
      setOpened(previous => new Set(previous).add(id))
    } else row.scrollIntoView(options)
  }
  useLayoutEffect(() => {
    const target = pending.current
    pending.current = null
    target?.row.scrollIntoView(target.options)
  }, [opened])

  useEffect(() => {
    if (cursor >= 0) reveal(listRef.current?.querySelector(`[data-cut-op-row="${cursor}"]`), { block: 'nearest' })
  }, [cursor])

  // A refused selective undo names the later edits that block it.
  useEffect(() => {
    const [first] = highlightedDeps
    if (first) reveal(listRef.current?.querySelector(`[data-cut-op="${CSS.escape(first)}"]`), { block: 'center', behavior: 'smooth' })
  }, [highlightedDeps])

  const onScroll = () => {
    const el = listRef.current
    if (el) pinnedRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40
  }

  if (ops.length === 0) {
    // D12: no edits yet. One sentence, no action: editing starts elsewhere.
    return <EmptyState form="rail" variant="no-content" text="No edits yet. Your timeline changes appear here." data-cut-ops-empty="" />
  }

  const renderRow = ({ op, index }: IndexedOperation) => {
    const facts = rowFacts(op, restored, tipOpId)
    return (
      <OpRow
        key={op.op_id}
        op={op}
        idx={index}
        focused={index === cursor}
        facts={facts}
        isDependent={highlightedDeps.has(op.op_id)}
        isKept={keptOps.has(op.op_id)}
        onCursor={onCursor}
        onReject={onReject}
        onRebaseReject={onRebaseReject}
        onSeek={onSeek}
      />
    )
  }

  return (
    <div className="rr-ops" ref={listRef} onScroll={onScroll} data-cut-ops-feed="">
      <List label="Edit history">
        {groups.map((group) => {
          if (!group.groupId || group.entries.length < 2) return renderRow(group.entries[0])
          const first = group.entries[0].op
          const last = group.entries[group.entries.length - 1].op
          return (
            <li key={group.key}>
              <Disclosure
                data-cut-action="op-group-toggle" data-cut-op-group-toggle={first.op_id}
                containerProps={{ 'data-cut-op-group': first.op_id }}
                wrapTitle keepMounted open={opened.has(first.op_id)}
                onOpenChange={open => setOpened(previous => {
                  const next = new Set(previous)
                  if (open) next.add(first.op_id)
                  else next.delete(first.op_id)
                  return next
                })}
                title={<span className="rr-op__line">
                  <Badge status={first.actor?.kind === 'agent' ? 'info' : 'neutral'}>{(first.actor?.kind ?? 'system').toUpperCase()}</Badge>
                  {operationGroupHeading(group)}
                </span>}
                summary={<span className="rr-op__line">
                  <Badge className="rr-op-group__count" status="count">{group.entries.length} edits</Badge>
                  {timeAgo(last.ts)}
                </span>}
              >
                <List label={operationGroupHeading(group)}>{group.entries.map(renderRow)}</List>
              </Disclosure>
            </li>
          )
        })}
      </List>
    </div>
  )
}

// ---------------------------------------------------------------------------
// One op row. Hover toggles the cross-panel op-id highlight (transcript span
// flashes blue); click focuses the keyboard cursor; double-click seeks.
// ---------------------------------------------------------------------------

interface OpRowProps {
  op: OpRecord
  idx: number
  focused: boolean
  /** What the edit is: undone, an undo, a timeline edit, the latest one (reviewConditions). */
  facts: RowFacts
  /** This op blocks a refused rebase (a named dependent) — highlight it. */
  isDependent: boolean
  /** This op was just re-based OVER and kept — flash a transient KEPT badge. */
  isKept: boolean
  onCursor: (idx: number) => void
  onReject: (opId: string) => void
  onRebaseReject: (opId: string) => void
  onSeek: (atMs: number) => void
}

function OpRow({
  op, idx, focused, facts, isDependent, isKept,
  onCursor, onReject, onRebaseReject, onSeek,
}: OpRowProps) {
  const effects = useMemo(() => effectsSummary(op), [op])
  const actorKind = op.actor?.kind ?? 'system'
  const rejected = facts.undone
  const canRebase = keepLaterUndoShown(op, facts)
  // D19: the plain x is greyed on an older edit; D16..D18: not drawn on an undone edit, an undo or a non-timeline edit.
  const plainUndo = useControl('reject-op', { 'review.not-latest-edit': plainUndoNotLatest(facts) })
  // Confirm-step for selective undo: one extra click, no modal. The button
  // flips into a "Rebase out? [yes] [no]" inline confirm before firing — this
  // is history surgery, so it never goes off on a single stray click.
  const [confirming, setConfirming] = useState(false)

  const cls = [
    'rr-op',
    focused ? 'rr-op--focused' : '',
    rejected ? 'rr-op--rejected' : '',
    isDependent ? 'rr-op--dependent' : '',
    isKept ? 'rr-op--kept' : '',
  ]
    .filter(Boolean)
    .join(' ')

  return (
    <Row
      rowKey={op.op_id}
      selected={focused}
      className={cls}
      data-cut-op={op.op_id}
      data-cut-op-row={idx}
      data-cut-dependent={isDependent ? '' : undefined}
      data-cut-kept={isKept ? '' : undefined}
      tabIndex={0}
      onActivate={event => {
        // Enter seeks the skim cursor in the rail, which can differ from DOM focus.
        if (event.type === 'click' || ('key' in event && event.key === ' ')) onCursor(idx)
      }}
      onFocus={() => onCursor(idx)}
      onDoubleClick={() => {
        const ms = opSeekMs(op)
        if (ms !== null) onSeek(ms)
        else announceReason({ state: 'not-now', reason: availabilitySentence('history.seek'), rule: 'history.seek' }) // D14
      }}
      onMouseEnter={() => highlightOpTargets(op.op_id, true)}
      onMouseLeave={() => highlightOpTargets(op.op_id, false)}
      primary={<span className="rr-op__line">
        <Badge status={actorKind === 'agent' ? 'info' : 'neutral'}>{actorKind.toUpperCase()}</Badge>
        <span className="rr-op__via" data-cut-op-via={op.actor?.via ?? ''}>{viaLabel(op.actor?.via)}</span>
        <span className="rr-op__verb" data-cut-op-verb={op.verb}>{operationLabel(op)}</span>
        <span className="rr-op__age">{timeAgo(op.ts)}</span>
        {rejected && <Badge status="error" data-cut-undone-badge={op.op_id} icon={<Icon name="close" size={14} />}>Undone</Badge>}
        {isKept && <Badge status="success" data-cut-kept-badge={op.op_id}>kept</Badge>}
        {isDependent && <Badge status="error" data-cut-dep-badge={op.op_id}>blocked by later edits</Badge>}
      </span>}
    >
      {(operationNote(op) || !operationNoteIsOptional(op)) && (
        <div className={`rr-op__rationale ${operationNote(op) ? '' : 'rr-op__rationale--none'}`}>
          {operationNote(op) ?? 'No note'}
        </div>
      )}
      {effects && <div className="rr-op__effects">{effects}</div>}
      {plainUndoShown(facts) && (
        <div className="rr-op__actions">
          {confirming ? (
            // Confirm step: one extra click, no modal. The label names the consequence.
            <div className="rr-op__confirm" data-cut-rebase-confirm={op.op_id}>
              <span className="rr-op__confirm-q">Undo this edit?</span>
              <Button
                size="sm"
                variant="secondary"
                className="rr-op__act rr-op__act--rebase-go"
                data-cut-action="rebase-confirm"
                tooltip="Undo this change while keeping later edits"
                onClick={(e) => {
                  e.stopPropagation()
                  setConfirming(false)
                  onRebaseReject(op.op_id)
                }}
              >
                Undo (keep later edits)
              </Button>
              <IconButton
                size="xs"
                variant="quiet"
                className="rr-op__act rr-op__act--cancel"
                data-cut-action="rebase-cancel"
                label="Cancel"
                icon={<Icon name="close" size={14} />}
                onClick={(e) => {
                  e.stopPropagation()
                  setConfirming(false)
                }}
              />
            </div>
          ) : (
            <>
              <IconButton
                size="xs"
                variant="quiet"
                className="rr-op__act rr-op__act--reject"
                data-cut-action="reject-op"
                data-cut-op-target={op.op_id}
                label="Undo this edit"
                tooltip="Undo this edit"
                shortcut="X"
                icon={<Icon name="close" size={14} />}
                availability={plainUndo}
                onClick={(e) => {
                  e.stopPropagation()
                  onReject(op.op_id)
                }}
              />
              {/* Selective undo: older edits only; undo THIS edit and keep the later ones. */}
              {canRebase && (
                <Button
                  size="sm"
                  variant="secondary"
                  className="rr-op__act rr-op__act--rebase"
                  data-cut-action="rebase-reject-op"
                  tooltip="Undo this change while keeping later edits"
                  onClick={(e) => {
                    e.stopPropagation()
                    setConfirming(true)
                  }}
                >
                  Undo (keep later edits)
                </Button>
              )}
            </>
          )}
        </div>
      )}
    </Row>
  )
}
