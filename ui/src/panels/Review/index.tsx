// panels/Review — the review rail: OPS · RECEIPTS · DIFF.
// Role: tab container + the RAIL keyboard scope. Focus model:
// clicking the rail (or pressing R anywhere) focuses it; skim keys j/k/x/
// Enter act on the OPS feed; Esc blurs back to GLOBAL. Focused scope is shown
// by a 2px --cut top edge. Undo (`x`) dispatches edit.restore in this panel.
// The rail shows applied history and offers real recovery; it never asks the
// editor to locally accept a change that is already applied. Every row/element
// carries data-cut-*.
// Callers: App.tsx. Deps: lib/client types./shared./OpsFeed./Receipts,
// ./DiffView.

import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import type { OpRecord, Project, RenderReceipt } from '../../lib/client'
import { isEditableTarget } from '../../lib/dom'
import { runUserVerb } from '../../lib/userActionFeedback'
import { AvailabilityGroup, availabilitySentence } from '../../lib/availability'
import { announceReason } from '../../lib/availability/controlRegistry'
import { Button, IconButton, Tabs } from '../../ds/controls'
import { Disclosure } from '../../ds/containers'
import { Notice } from '../../ds/feedback'
import DiffView from './DiffView'
import OpsFeed from './OpsFeed'
import QC from './QC'
import RestorePointDialog from './RestorePointDialog'
import Receipts from './Receipts'
import Scopes from './Scopes'
import { Icon } from '../../icons'
import { useUndoRedoAvailability } from './useUndoRedoAvailability'
import UndoRedoBar from './UndoRedoBar'
import { EmptyState } from '../../ds/feedback'
import { plainUndoNotLatest, rowFacts } from './reviewConditions'
import { askRestore, cancelRestore, confirmRestore, type PendingRestore } from './restoreConfirmModel'
import './review.css'
import {
  opSeekMs,
  restoreOp,
  restoredOpIds,
  revertTo,
  seekPlayhead,
  tipUndoOp,
  type RestoreGuidance,
} from './shared'

/** Typed props — contract between App.tsx and the Review panel. */
export interface ReviewProps {
  project: Project | null
  /** Current editor playhead; Scopes measures this composed frame by default. */
  playheadMs: number
  /** Op-log, newest last (App seeds via project.ops + appends op_applied events). */
  ops: OpRecord[]
  /** Receipts, newest last (receipt_ready events). */
  receipts: RenderReceipt[]
  /** Deferred tab request from the rail wrapper; survives collapsed/unmounted rails. */
  reviewTabRequest?: ReviewTabRequest | null
  /** Seek request (optional — integration wires; fallback = ui.playhead verb). */
  onSeek?: (atMs: number) => void
  /** Fold Review independently, keeping Tools and linear Undo / Redo visible. */
  onCollapse?: () => void
  collapsed?: boolean
  /** Linear undo/redo — step the engine's history cursor (project.undo/redo).
   * The top Undo bar uses these; per-op reject still uses edit.restore. */
  onUndo?: () => void
  onRedo?: () => void
}

export type ReviewTab = 'ops' | 'receipts' | 'qc' | 'scopes' | 'diff'
export interface ReviewTabRequest {
  tab: ReviewTab
  nonce: number
  diff?: { from: string; to: string }
}

export default function Review({ project, playheadMs, ops, receipts, reviewTabRequest, onSeek, onCollapse, collapsed = false, onUndo, onRedo }: ReviewProps) {
  const [tab, setTab] = useState<ReviewTab>('ops')
  const [cursor, setCursor] = useState(-1) // index into ops; -1 = none
  const [railFocused, setRailFocused] = useState(false)
  // Undo surface: the engine's verbatim guidance after a refused non-tip
  // tip-undo OR a rebase blocked by dependents) — shown until the next
  // successful undo or dismissal. NEVER faked.
  const [undoGuidance, setUndoGuidance] = useState<RestoreGuidance | null>(null)
  // Op-rebase success: the ids the engine re-based OVER (rebased_over) flash a
  // transient "kept" indicator. Cleared on a timer (presentational only).
  const [keptFlash, setKeptFlash] = useState<Set<string>>(new Set())
  const keptTimer = useRef<number | null>(null)
  const rootRef = useRef<HTMLElement>(null)

  const restored = useMemo(() => restoredOpIds(ops), [ops])
  // The tip op edit.restore can undo (newest applied, not-restored, mutating).
  const tipOp = useMemo(() => tipUndoOp(ops), [ops])

  // Linear undo/redo availability — the engine's in-memory cursor state, not
  // derivable from the op list alone (the log doesn't encode cursor position).
  // Re-fetched whenever the op log changes (every undo/redo/edit publishes
  // op_applied → App refreshes `ops` → this re-runs). The owning hook disables
  // the buttons when availability cannot be confirmed.
  const { availability: avail, scheduleRefresh } = useUndoRedoAvailability(project, ops, tab)
  const undoTipOp = avail.undo ? tipOp : null

  // Dependents named by a refused rebase (parsed from the verbatim cause) →
  // highlighted + scrolled to in the feed. Only while the guidance is showing.
  const highlightedDeps = useMemo(
    () => new Set(undoGuidance?.mode === 'rebase' ? undoGuidance.dependents ?? [] : []),
    [undoGuidance],
  )

  const seek = useCallback(
    (atMs: number) => {
      if (onSeek) onSeek(atMs)
      else void seekPlayhead(atMs)
    },
    [onSeek],
  )

  // Flash the "kept" indicator on the rebased_over ops for ~2.4s. Presentational
  // only — the rejected/kept truth lives in the op log; this is a glance cue.
  const flashKept = useCallback((ids: string[]) => {
    if (ids.length === 0) return
    if (keptTimer.current) window.clearTimeout(keptTimer.current)
    setKeptFlash(new Set(ids))
    keptTimer.current = window.setTimeout(() => setKeptFlash(new Set()), 2400)
  }, [])
  useEffect(() => () => { if (keptTimer.current) window.clearTimeout(keptTimer.current) }, [])

  // Per-operation undo path — owns the edit.restore dispatch so it can read the
  // envelope and surface the engine's guidance VERBATIM. The spawned
  // restore op arrives as a new row via op_applied. `reason` flavors the
  // rationale; `mode` selects tip (default) vs rebase (selective non-tip undo).
  const restore = useCallback(
    async (opId: string, reason: string, mode: 'tip' | 'rebase' = 'tip') => {
      const res = await restoreOp(opId, reason, mode)
      if (res.ok) {
        setUndoGuidance(null) // a successful undo clears any stale guidance
        flashKept(res.rebasedOver) // rebase: glow the ops it kept
      } else {
        // Refusal (tip-only OR rebase-with-dependents): show the engine's words
        // verbatim + (for rebase) highlight the named dependents. Change nothing.
        setUndoGuidance(res.guidance)
      }
    },
    [flashKept],
  )

  const undoOperation = useCallback((opId: string) => void restore(opId, 'rail undo'), [restore])

  // Selective undo: undo a NON-TIP op while keeping later ops.
  // Rationale names the op + its verb so the op log reads honestly (the lowered
  // verb is looked up from the live ops list). The confirm-step lives in the row.
  const rebaseReject = useCallback(
    (opId: string) => {
      const target = ops.find((o) => o.op_id === opId)
      const verb = target?.verb ?? '?'
      void restore(opId, `user selective undo: ${opId} (${verb}) from history`, 'rebase')
    },
    [ops, restore],
  )

  // project.revert{to} — the engine's escape hatch named by a guardrail's
  // suggested_action. Rolls back to a point (appends restore ops, never rewrites).
  const revert = useCallback(
    async (toOpId: string) => {
      const r = await revertTo(toOpId, `revert to ${toOpId} (from rebase guidance)`)
      if (r.ok) setUndoGuidance(null)
    },
    [],
  )

  // "Restore this point" asks first: the button only remembers the point; Restore runs the revert once.
  const [pendingRestore, setPendingRestore] = useState<PendingRestore>(null)
  const answerRestore = useCallback((yes: boolean) => {
    setPendingRestore(yes ? confirmRestore(pendingRestore, (opId) => void revert(opId)) : cancelRestore())
    // Cancel returns focus to the button (the dialog does it). After Restore the notice is gone, so the rail takes it.
    if (yes) setTimeout(() => rootRef.current?.focus(), 0)
  }, [pendingRestore, revert])

  // Top Undo/Redo bar — the linear history cursor (project.undo / redo), the
  // same primitive as Ctrl+Z / Ctrl+Shift+Z. Undoing twice steps strictly
  // further back (no oscillation). Falls back to the App-provided callbacks; the
  // per-op reject/rebase below still uses edit.restore (a different operation).
  const doUndo = useCallback(() => {
    if (onUndo) onUndo()
    else if (undoTipOp) void restore(undoTipOp.op_id, 'undo (tip)') // compatibility fallback
    scheduleRefresh()
  }, [onUndo, undoTipOp, restore, scheduleRefresh])
  const doRedo = useCallback(() => {
    if (onRedo) onRedo()
    else void runUserVerb('project.redo', {}, 'Could not redo the edit.')
    scheduleRefresh()
  }, [onRedo, scheduleRefresh])

  // --- RAIL keyboard scope: j/k cursor, x undo, Enter seek -----------------
  const onKeyDown = useCallback(
    (e: React.KeyboardEvent) => {
      // Let the DIFF selects / any form control keep their native keys.
      if (isEditableTarget(e.target)) return
      if (e.key === 'Escape') {
        ;(e.target as HTMLElement).blur()
        rootRef.current?.blur()
        return
      }
      if (collapsed) return // folded history cannot skim, seek or undo hidden rows
      if (tab !== 'ops') return // skim keys act on the OPS feed
      const move = (d: number) => {
        e.preventDefault()
        setCursor((c) => Math.min(ops.length - 1, Math.max(0, (c === -1 ? (d > 0 ? -1 : ops.length) : c) + d)))
      }
      switch (e.key) {
        case 'j':
          move(1)
          break
        case 'k':
          move(-1)
          break
        case 'x':
          if (cursor >= 0 && ops[cursor]) {
            e.preventDefault()
            // D26: an older edit says the same sentence as its greyed x (one
            // condition, one sentence), not the engine's refusal.
            if (plainUndoNotLatest(rowFacts(ops[cursor], restored, tipOp?.op_id ?? null))) {
              announceReason({ state: 'not-now', reason: availabilitySentence('review.not-latest-edit'), rule: 'review.not-latest-edit' })
              break
            }
            undoOperation(ops[cursor].op_id)
            setCursor((c) => Math.min(ops.length - 1, c + 1))
          }
          break
        case 'Enter':
          if (e.target instanceof Element && e.target.closest('button')) return
          if (cursor >= 0 && ops[cursor]) {
            const ms = opSeekMs(ops[cursor])
            if (ms !== null) seek(ms)
          }
          break
      }
    },
    [collapsed, tab, ops, cursor, undoOperation, seek, restored, tipOp],
  )

  // GLOBAL↔RAIL scope flag (focus model): Preview and Timeline skip their
  // global transport keys while `document.documentElement.dataset.cutKbscope
  // === 'rail'` — THE cross-panel contract both check (Preview:140,
  // Timeline:549). Nobody set it, so rail skimming (j/k) also started the
  // J/K/L shuttle, whose 100ms clock then overwrote any seek — including
  // agent-driven ui.playhead (found by the installed walkthrough).
  useEffect(() => {
    if (railFocused) document.documentElement.dataset.cutKbscope = 'rail'
    else delete document.documentElement.dataset.cutKbscope
    return () => {
      delete document.documentElement.dataset.cutKbscope
    }
  }, [railFocused])

  // The status-bar last-receipt chip dispatches `cut:open-receipts`.
  // (loose-coupled join — the chip lives in another panel). Switch this rail
  // to the RECEIPTS tab and focus it so the receipt is immediately visible.
  // App separately re-expands a collapsed rail on the same event (display:none
  // can't take focus until React unhides it), so the focus call is deferred a
  // tick to land after that re-render — harmless when the rail is already open.
  useEffect(() => {
    const switchTab = (next: ReviewTab) => {
      setTab(next)
      setTimeout(() => rootRef.current?.focus(), 0)
    }
    const onOpenReceipts = () => {
      switchTab('receipts')
    }
    const onOpenReviewTab = (event: Event) => {
      const detail = (event as CustomEvent<ReviewTab | { tab: ReviewTab }>).detail
      const next = typeof detail === 'string' ? detail : detail?.tab
      if (next === 'ops' || next === 'receipts' || next === 'qc' || next === 'scopes' || next === 'diff') switchTab(next)
    }
    document.addEventListener('cut:open-receipts', onOpenReceipts)
    document.addEventListener('cut:open-review-tab', onOpenReviewTab)
    return () => {
      document.removeEventListener('cut:open-receipts', onOpenReceipts)
      document.removeEventListener('cut:open-review-tab', onOpenReviewTab)
    }
  }, [])

  useEffect(() => {
    if (!reviewTabRequest) return
    setTab(reviewTabRequest.tab)
    setTimeout(() => rootRef.current?.focus(), 0)
  }, [reviewTabRequest?.nonce, reviewTabRequest?.tab])

  // Global `R` focuses the rail. Guarded so a future shell-owned keymap
  // can preempt via preventDefault, and typing in inputs is never hijacked.
  useEffect(() => {
    const onR = (e: KeyboardEvent) => {
      if (e.key !== 'r' && e.key !== 'R') return
      if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey) return
      if (isEditableTarget(document.activeElement)) return
      rootRef.current?.focus()
    }
    window.addEventListener('keydown', onR)
    return () => window.removeEventListener('keydown', onR)
  }, [])

  return (
    <section
      ref={rootRef}
      className={`panel rr ${railFocused ? 'rr--focused' : ''} ${collapsed ? 'rr--collapsed' : ''}`}
      data-cut-review-no-project={project === null ? 'true' : undefined}
      data-panel="review"
      data-cut-panel="review"
      tabIndex={0}
      onKeyDown={onKeyDown}
      onFocus={() => setRailFocused(true)}
      onBlur={(e) => {
        // Only unfocus the SCOPE when focus leaves the rail subtree entirely.
        if (!rootRef.current?.contains(e.relatedTarget as Node)) setRailFocused(false)
      }}
    >
      <div className="panel__header rr__header">
        <span>Review</span>
        {onCollapse && (
          // chevrons-right: points toward the edge the rail folds to
          <IconButton
            className="rr__collapse"
            size="xs"
            variant="quiet"
            data-cut-action="collapse-rail"
            onClick={onCollapse}
            label={collapsed ? 'Expand review panel' : 'Collapse review panel'}
            aria-expanded={!collapsed}
            tooltip={collapsed ? 'Expand Review' : 'Collapse Review; keep Tools open'}
            icon={<Icon name={collapsed ? 'chevronUp' : 'chevronDown'} size={14} />}
          />
        )}
      </div>
      <Tabs
        className="rr__tabs"
        label="Review"
        variant="underline"
        size="lg"
        value={tab}
        onChange={(next) => setTab(next as ReviewTab)}
        tabs={(['ops', 'receipts', 'qc', 'scopes', 'diff'] as const).map((t) => ({
          value: t,
          label: { ops: 'Edit history', receipts: 'Render history & checks', qc: 'Quality checks', scopes: 'Scopes', diff: 'Compare edits' }[t],
          count: t === 'receipts' && receipts.length > 0 ? receipts.length : undefined,
          props: { 'data-cut-tab': t, 'data-cut-review-tab': t },
        }))}
      />
      {/* D03: with no project every tab is one sentence and its starting step (the shared
          group draws both, with [Open Projects]); the tabs above stay in place. */}
      <AvailabilityGroup
        id="review-project"
        conditions={{ 'project.none': project === null }}
        blocked="replace"
        renderEmpty={(answer, line) => (
          // The rail is a column: the tools panel above already says it with its button. Review below keeps its place (header and tabs) and a
          // quiet one-line copy of the sentence that the stylesheet drops while the panel above shows the same one.
          <EmptyState form="lane" variant="no-content" icon={false} answer={answer} group={line.group} id={line.id} data-cut-review-empty-line="" />
        )}
      >
      {/* The OPS feed IS the history list; this bar adds the tip-undo button.
          Only on the OPS tab: history is the op log. */}
      {(tab === 'ops' || collapsed) && (
        <UndoRedoBar availability={avail} tipVerb={undoTipOp?.verb ?? null} tipOp={undoTipOp} onUndo={doUndo} onRedo={doRedo} />
      )}
      {/* Engine guidance (F6): one plain lead sentence; the engine's own
          message, cause and step stay under Details, never paraphrased. */}
      {tab === 'ops' && undoGuidance && (
        <Notice
          tone="warning"
          className="rr__undo-guidance"
          data-cut-undo-guidance=""
          title="Could not undo this edit"
          onDismiss={() => setUndoGuidance(null)}
          dismissLabel="Dismiss"
          dismissProps={{ 'data-cut-action': 'dismiss-guidance' }}
          actions={undoGuidance.mode === 'rebase' && undoGuidance.targetOpId ? (() => {
            const i = ops.findIndex((o) => o.op_id === undoGuidance.targetOpId)
            const prev = i > 0 ? ops[i - 1] : null
            return prev ? (
              <Button
                size="sm"
                data-cut-action="guidance-revert"
                tooltip="Go back to this point. Undo returns to what you have now."
                onClick={() => setPendingRestore(askRestore(prev.op_id))}
              >
                Restore this point
              </Button>
            ) : null
          })() : undefined}
        >
          <div className="rr__undo-guidance-lead">
            {undoGuidance.mode === 'rebase' ? 'Later edits use this change, so undo those first.' : 'Only the latest edit can be undone this way.'}
          </div>
          <Disclosure variant="details" title="Details" data-cut-action="undo-guidance-details" data-cut-undo-guidance-details="">
            <div className="rr__undo-guidance-msg">{undoGuidance.message}</div>
            {undoGuidance.cause && <div className="rr__undo-guidance-cause">{undoGuidance.cause}</div>}
            {undoGuidance.suggested_action && <div className="rr__undo-guidance-action">{undoGuidance.suggested_action}</div>}
          </Disclosure>
        </Notice>
      )}
      <div className="panel__body rr__body">
        {tab === 'ops' && (
          <OpsFeed
            ops={ops}
            cursor={cursor}
            restored={restored}
            highlightedDeps={highlightedDeps}
            keptOps={keptFlash}
            tipOpId={tipOp?.op_id ?? null}
            onCursor={setCursor}
            onReject={undoOperation}
            onRebaseReject={rebaseReject}
            onSeek={seek}
          />
        )}
        {tab === 'receipts' && <Receipts receipts={receipts} onSeek={seek} />}
        {tab === 'qc' && <QC key={project?.project_identity?.origin_path_sha256 ?? 'no-project'} project={project} hasRender={receipts.length > 0} />}
        {tab === 'scopes' && <Scopes playheadMs={playheadMs} />}
        {tab === 'diff' && <DiffView project={project} ops={ops} onSeek={seek} request={reviewTabRequest?.diff ? { ...reviewTabRequest.diff, nonce: reviewTabRequest.nonce } : null} />}
      </div>
      {/* F2: the skim keys act only on the Edit history list. */}
      {tab === 'ops' && (
        <div className="rr__keyhint">
          <kbd>j</kbd>/<kbd>k</kbd> skim · <kbd>x</kbd> undo · <kbd>Enter</kbd> seek ·{' '}
          <kbd>Esc</kbd> leave
        </div>
      )}
      </AvailabilityGroup>
      <RestorePointDialog open={pendingRestore !== null} onCancel={() => answerRestore(false)} onConfirm={() => answerRestore(true)} />
    </section>
  )
}
