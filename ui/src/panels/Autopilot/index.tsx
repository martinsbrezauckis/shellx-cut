// panels/Autopilot — the Receipted Autopilot drawer for autopilot.run.
//
// Role: a right-side drawer (the MusicBed/Grade/Clips family) that runs the
// autopilot — render → verify → MECHANICALLY self-fix from the receipt's
// fix_actions → re-verify, under one auto-checkpoint. The user picks a policy
// (Preview = plan only, approve first; Auto-fix = apply the mechanical fixes),
// optionally types a goal, and hits Run; the drawer polls the job and shows a
// CLEAN report.
//
// RECEIPT PHILOSOPHY: the result is ONE summary line + a compact
// pass badge + the short fix list — NEVER an ocean of receipts. The full
// receipts/op-log live in the Inspect rail ("Open Inspect" link). A Restore
// button reverts the whole run in one step (project.revert to the checkpoint).
//
// Callers: App.tsx (mounted when activeDrawer === 'autopilot'). Deps: lib/client,
// the shared Drawer (ds/overlays), ./autopilot.css.

import { useCallback, useEffect, useRef, useState } from 'react'
import { callVerb, type AutopilotReport, type Project } from '../../lib/client'
import { Icon } from '../../icons'
import { Button } from '../../ds/controls'
import { Drawer } from '../../ds/overlays'
import { EmptyState, Notice } from '../../ds/feedback'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { humanFailureMessage } from '../../lib/userActionFeedback'
import { AutopilotRestoreQuestion, returnFocus } from '../Review/restoreQuestions'
import { askRestore, cancelRestore, confirmRestore, type PendingRestore } from '../Review/restoreConfirmModel'
import { stepFor } from '../drawers/StartState'
import { AutopilotForm } from './AutopilotForm'
import { AutopilotSummaryBanner } from './AutopilotSummaryBanner'
import '../drawers/drawers.css'
import './autopilot.css'

export interface AutopilotDrawerProps {
  /** The open project. Unknown (not passed) keeps the drawer usable; null means none is open. */
  project?: Project | null
  onClose: () => void
}

type Policy = 'preview' | 'auto_low_risk'

function actionLabel(verb: string): string {
  const labels: Record<string, string> = {
    'render.final': 'Render again',
    'edit.trim': 'Trim clip',
    'edit.trim_edges': 'Trim clip edges',
    'captions.reflow': 'Improve caption timing',
    'captions.generate': 'Create captions',
    '(manual)': 'Needs your review',
  }
  return labels[verb] ?? verb.replaceAll('.', ' ').replaceAll('_', ' ')
}

export default function AutopilotDrawer({ project, onClose }: AutopilotDrawerProps) {
  const [goal, setGoal] = useState('')
  const [policy, setPolicy] = useState<Policy>('preview')
  const [running, setRunning] = useState(false)
  const [phase, setPhase] = useState<string>('')
  const [report, setReport] = useState<AutopilotReport | null>(null)
  const [err, setErr] = useState<string | null>(null)
  const [restored, setRestored] = useState(false)
  const pollTimer = useRef<number | null>(null)

  // Clear the poll ONLY on unmount — NOT tied to onClose. App passes a fresh
  // closeDrawer ref every render, so folding this into the keydown effect above
  // re-ran its cleanup on every App re-render (and the autopilot's renders emit
  // many WS events → many re-renders), clearing pollTimer and silently killing
  // the job poll so the report never arrived.
  useEffect(() => () => { if (pollTimer.current) window.clearTimeout(pollTimer.current) }, [])

  // `policyArg` lets a caller (the Apply button) run with a policy NOW, without
  // waiting for a setPolicy re-render to rebind this callback. setPolicy only
  // schedules a re-render with a NEW `run`; the click that fired this invocation
  // still holds the OLD closure, so reading `policy` from the closure would send
  // the stale value. Defaulting to the state `policy` keeps the normal Run button
  // (no arg) behaving as before. effPolicy is used for BOTH the verb arg and the
  // phase label so they never diverge from what was actually sent.
  const run = useCallback(async (policyArg?: Policy) => {
    if (running) return
    const effPolicy: Policy = policyArg ?? policy
    setRunning(true)
    setErr(null)
    setReport(null)
    setRestored(false)
    setPhase('Checking…')
    const r = await callVerb('autopilot.run', {
      ...(goal.trim() ? { goal: goal.trim() } : {}),
      policy: effPolicy,
      max_fix_iters: 3,
    })
    if (!r.ok || !r.result) {
      setErr(humanFailureMessage(r.error, 'The quality pass did not finish. Try again.'))
      setRunning(false)
      return
    }
    const jobId = (r.result as { job_id: string }).job_id
    setPhase(effPolicy === 'preview' ? 'Checking…' : 'Checking and fixing…')
    const poll = async () => {
      const j = await callVerb('jobs.status', { job_id: jobId })
      if (j.ok && j.result) {
        const st = j.result.state
        if (st === 'done') {
          setReport((j.result.result as AutopilotReport) ?? null)
          setRunning(false)
          return
        }
        if (st === 'failed') {
          setErr(humanFailureMessage(j.result.error, 'The quality pass did not finish. Try again.'))
          setRunning(false)
          return
        }
        // progress message rides on the job (best-effort)
        if (typeof j.result.progress === 'number') {
          setPhase(`Working… ${Math.round(j.result.progress * 100)}%`)
        }
      }
      pollTimer.current = window.setTimeout(() => void poll(), 1200)
    }
    pollTimer.current = window.setTimeout(() => void poll(), 1000)
  }, [running, goal, policy])

  // One-step revert of the whole run (project.revert to the auto-checkpoint).
  const restore = useCallback(async () => {
    if (!report?.checkpoint) return
    const r = await callVerb('project.revert', {
      to: report.checkpoint,
      rationale: 'undo autopilot run',
    })
    if (r.ok) setRestored(true)
    else setErr(humanFailureMessage(r.error, 'The run could not be restored. Try again.'))
  }, [report])

  // Taking back the run asks first: the button only remembers the checkpoint; "Undo run" runs the revert once.
  const [pendingRestore, setPendingRestore] = useState<PendingRestore>(null)
  const answerRestore = (yes: boolean) => {
    setPendingRestore(yes ? confirmRestore(pendingRestore, () => void restore()) : cancelRestore())
    returnFocus(yes ? '[data-cut-autopilot-inspect]' : '[data-cut-autopilot-restore]')
  }

  const openInspect = () => document.dispatchEvent(new CustomEvent('cut:open-receipts'))

  const restoreAnswer = useControl('autopilot-restore', { 'drawers.no-restore-point': Boolean(report) && !report?.checkpoint })

  return (
    <Drawer
      title="Autopilot"
      description="Preview a quality pass, then approve low-risk fixes. Every run keeps one restore point and reports only what it actually checked."
      onClose={onClose}
      closeProps={{ 'data-cut-autopilot-close': '' }}
      scrimProps={{ 'data-cut-autopilot-scrim': '' }}
      data-cut-autopilot
      data-cut-autopilot-open="true"
    >
      <div className="dr-body">
        <AvailabilityGroup
          id="autopilot-start" conditions={{ 'project.none': project === null }} blocked="replace"
          renderEmpty={(answer, line) => {
            const step = stepFor(answer)
            return (
              <EmptyState
                form="rail" variant="no-content" answer={answer} group={line.group} id={line.id}
                action={step ? <Button variant="cut" data-cut-action="autopilot-start-step" onClick={step.run}>{step.label}</Button> : undefined}
              />
            )
          }}
        >
          <>
            <div className="dr-group">
              <AvailabilityGroup id="autopilot-work" conditions={{ 'operation.running': running }} blocked="grey" linePlace="end">
                <AutopilotForm goal={goal} policy={policy} onGoal={setGoal} onPolicy={setPolicy} />
              <Button
                variant="primary" block data-cut-autopilot-run busy={running}
                onClick={() => void run()}
              >
                {running ? (phase || 'Working…') : policy === 'preview' ? 'Preview fixes' : 'Run autopilot'}
              </Button>
              </AvailabilityGroup>
            </div>

            {err && <Notice tone="error" live="assertive" data-cut-autopilot-error onDismiss={() => setErr(null)} dismissLabel="Dismiss" dismissProps={{ 'data-cut-autopilot-error-dismiss': '' }}>{err}</Notice>}

            {report && (
              <div className="ap-report" data-cut-autopilot-report role="status" aria-live="polite">
                <AutopilotSummaryBanner report={report} />

                {report.changed && (report.changed.ops ?? 0) > 0 && (
                  <div className="ap-changed" data-cut-autopilot-changed>
                    {report.changed.ops} timeline change{report.changed.ops === 1 ? '' : 's'}
                    {report.changed.duration_delta_ms != null && report.changed.duration_delta_ms !== 0 && (
                      <> · {report.changed.duration_delta_ms > 0 ? '+' : ''}{(report.changed.duration_delta_ms / 1000).toFixed(1)}s</>
                    )}
                  </div>
                )}

                {report.policy === 'preview' && report.plan.length > 0 && (
                  <div className="ap-list" data-cut-autopilot-plan>
                    <div className="ap-list-head">Would fix</div>
                    {report.plan.map((p, i) => (
                      <div className="ap-list-row" key={i}>
                        <span className={`ap-tag ${p.auto_fixable ? 'ap-tag--auto' : 'ap-tag--manual'}`}>{p.auto_fixable ? 'auto' : 'needs you'}</span>
                        <span className="ap-check">{p.check}</span>
                        <span className="ap-via">→ {actionLabel(p.fix_verb)}</span>
                      </div>
                    ))}
                    {report.plan.some((p) => p.auto_fixable) && (
                      <Button className="ap-apply" data-cut-autopilot-apply busy={running} onClick={() => { setPolicy('auto_low_risk'); void run('auto_low_risk') }}>
                        Apply fixes
                      </Button>
                    )}
                  </div>
                )}

                {report.policy === 'auto_low_risk' && report.fixes_applied.length > 0 && (
                  <div className="ap-list" data-cut-autopilot-fixes>
                    <div className="ap-list-head">Fixed</div>
                    {report.fixes_applied.map((f, i) => (
                      <div className="ap-list-row" key={i}>
                        <span className={`ap-tag ${f.failed ? 'ap-tag--failed' : 'ap-tag--auto'}`}>{f.failed ? 'failed' : 'fixed'}</span>
                        <span className="ap-check">{f.check}</span>
                        <span className="ap-via">→ {actionLabel(f.via)}</span>
                      </div>
                    ))}
                  </div>
                )}

                <div className="ap-actions">
                  {report.fixes_applied.length > 0 && !restored && (
                    <Button variant="quiet" availability={restoreAnswer} data-cut-autopilot-restore data-cut-action="autopilot-restore" onClick={() => setPendingRestore(askRestore(report.checkpoint ?? ''))}>
                      Restore (undo run)
                    </Button>
                  )}
                  {restored && <span className="ap-restored" data-cut-autopilot-restored><Icon name="undo" size={14} /> Restored to before this run.</span>}
                  <Button variant="quiet" className="ap-inspect" data-cut-autopilot-inspect onClick={openInspect}>Open Inspect →</Button>
                </div>
              </div>
            )}
          </>
        </AvailabilityGroup>
      </div>
      <AutopilotRestoreQuestion open={pendingRestore !== null} onCancel={() => answerRestore(false)} onConfirm={() => answerRestore(true)} />
    </Drawer>
  )
}
