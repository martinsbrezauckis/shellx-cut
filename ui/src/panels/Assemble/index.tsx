// panels/Assemble — the "Assemble (AI)" drawer: the HUMAN UI for the agent-only
// assemble.* family. Four modes behind one drawer (mirrors Generate's
// provider/kind toggle):
//
//   • Auto-shorts (assemble.shorts)      — a transcribed source → ranked short
//     ranges with a planned source crop and transcript captions. Review first,
//     then explicitly add the eligible plan as one editable Undo action.
//   • Repurpose  (assemble.repurpose)   — a transcribed source → the N best
//     moments, ranked by the same engagement signal score.clip exposes. Review
//     first, then explicitly add the reviewed ranges as one editable Undo action.
//   • From script (assemble.from_script) — paste a script (one line per point) →
//     each line matched to the best transcript span (token-overlap F1). Unmatched
//     lines stay visible; apply adds only the reviewed matches in one Undo action.
//   • B-roll     (assemble.broll)        — fill a timeline slot (query + position
//     + length) with a retrieved clip. This DOES place a clip (the orchestrator
//     runs assets.search/fetch + edit.insert); the new clip arrives via the
//     normal op_applied refresh and is a normal, undoable op.
//
// HONEST degradation mirrors the verbs: repurpose/from_script need the source
// TRANSCRIBED (an un-transcribed asset → the verb's error, shown verbatim); broll
// surfaces the first failing slot's step/error. No fabricated results. Every
// element carries data-cut-* for the debug API + interaction tests.
//
// Callers: App.tsx (activeDrawer === 'assemble'). Deps: lib/client (callVerb +
// Project/Asset types), the shared Drawer (ds/overlays).

import { useEffect, useMemo, useState } from 'react'
import { callVerb, type Project } from '../../lib/client'
import { Button } from '../../ds/controls'
import { Drawer } from '../../ds/overlays'
import { EmptyState, Notice } from '../../ds/feedback'
import { AvailabilityGroup } from '../../lib/availability'
import { humanFailureMessage } from '../../lib/userActionFeedback'
import { stepFor } from '../drawers/StartState'
import { BrollForm, ModeTabs, SourceSelect } from './AssembleParts'
import { AssemblePlanControls } from './AssemblePlanControls'
import { AssembleResults } from './AssembleResults'
import { acceptAppliedPlan, acceptPlanBinding } from './assemblePlanAcceptance'
import {
  assembleProjectIdentityScope, assembleProjectRevision, assembleRequestId,
  type ApplyState, type AssembleMode, type BrollPlaced, type RepurposeClip,
  type RepurposeRequest, type ReviewedPlan, type ScriptRequest, type ScriptSegment,
  type ShortsItem, type ShortsMaterialization, type ShortsRequest,
} from './assemblePlanModel'
import { type AssembleApplyCompletion, useAssembleRequestEpoch } from './useAssembleRequestEpoch'
import '../drawers/drawers.css'
import './assemble.css'

type Mode = AssembleMode

export interface AssembleDrawerProps {
  project: Project | null
  /** Live playhead (ms) — the default position for a placed b-roll slot. */
  playheadMs?: number
  /** Jump the playhead to a result's start (App publishes it through ui.state). */
  onSeek?: (atMs: number) => void
  onClose: () => void
}

export default function AssembleDrawer({ project, playheadMs = 0, onSeek, onClose }: AssembleDrawerProps) {
  const [mode, setMode] = useState<Mode>('shorts')
  const [busy, setBusy] = useState(false)
  const [err, setErr] = useState<string | null>(null)
  const [note, setNote] = useState<string | null>(null)

  // Picked source asset (repurpose / from_script). Default to the first
  // transcribed asset so the common case is one click.
  const assetOptions = useMemo(() => {
    const a = project?.assets ?? {}
    return Object.entries(a).map(([id, asset]) => ({
      id,
      name: asset.path.split(/[\\/]/).pop() || id,
      transcribed: !!asset.transcript,
    }))
  }, [project])
  const [asset, setAsset] = useState<string>('')
  const effectiveAsset = asset || assetOptions.find((o) => o.transcribed)?.id || assetOptions[0]?.id || ''

  // Repurpose params.
  const [count, setCount] = useState(5)
  const [targetS, setTargetS] = useState(30)
  const [prompt, setPrompt] = useState('')
  const [repurposeClips, setRepurposeClips] = useState<RepurposeClip[] | null>(null)
  const [repurposePlan, setRepurposePlan] = useState<ReviewedPlan<RepurposeRequest> | null>(null)

  // From-script params.
  const [script, setScript] = useState('')
  const [minScore, setMinScore] = useState(0.35)
  const [segments, setSegments] = useState<ScriptSegment[] | null>(null)
  const [scriptPlan, setScriptPlan] = useState<ReviewedPlan<ScriptRequest> | null>(null)

  // B-roll params.
  const [query, setQuery] = useState('')
  const [brollDir, setBrollDir] = useState('')
  const [brollAtS, setBrollAtS] = useState(Math.round(playheadMs / 1000))
  const [brollAtTouched, setBrollAtTouched] = useState(false)
  const [brollDurS, setBrollDurS] = useState(5)
  const [placed, setPlaced] = useState<BrollPlaced[] | null>(null)

  // Auto-shorts params.
  const [aspect, setAspect] = useState<'9:16' | '1:1' | '4:5' | '16:9'>('9:16')
  const [shorts, setShorts] = useState<ShortsItem[] | null>(null)
  const [shortsPlan, setShortsPlan] = useState<(ReviewedPlan<ShortsRequest> & { materialization: ShortsMaterialization }) | null>(null)
  const [applyState, setApplyState] = useState<ApplyState>('idle')

  const projectIdentityScope = assembleProjectIdentityScope(project)
  const projectRevision = assembleProjectRevision(project)
  const requestEpoch = useAssembleRequestEpoch(projectIdentityScope, projectRevision)

  const reset = () => {
    setErr(null)
    setNote(null)
    setRepurposeClips(null)
    setRepurposePlan(null)
    setSegments(null)
    setScriptPlan(null)
    setPlaced(null)
    setShorts(null)
    setShortsPlan(null)
    setApplyState('idle')
  }

  const invalidateReviewedPlan = () => {
    requestEpoch.invalidate()
    reset()
    setBusy(false)
  }

  const showApplyFailure = (completion: AssembleApplyCompletion, message: string) => {
    if (completion === 'cancelled') return
    if (completion === 'stale') {
      reset()
      setBusy(false)
      setErr('The plan is out of date. Find it again before adding it.')
      return
    }
    setApplyState('idle')
    setErr(message)
  }

  const switchMode = (next: Mode) => {
    if (busy || next === mode) return
    setMode(next)
    invalidateReviewedPlan()
  }

  // A project switch discards its prior selected asset as well as every plan.
  useEffect(() => {
    requestEpoch.acknowledgeProjectChange('foreign-project')
    setAsset('')
    invalidateReviewedPlan()
  }, [projectIdentityScope])
  // A normal project edit invalidates a review. An Apply's own exact op can
  // publish before its HTTP receipt, so the guard keeps that one completion.
  useEffect(() => {
    if (requestEpoch.projectChange === 'stale-plan') {
      requestEpoch.acknowledgeProjectChange('stale-plan')
      invalidateReviewedPlan()
    }
  }, [projectRevision, requestEpoch.projectChange])
  useEffect(() => {
    if (!brollAtTouched) setBrollAtS(Math.max(0, Math.round(playheadMs / 1000)))
  }, [brollAtTouched, playheadMs])

  const runShorts = async () => {
    if (!effectiveAsset) { setErr('Import and transcribe a clip first.'); return }
    const token = requestEpoch.start()
    setBusy(true); reset()
    try {
      const request: ShortsRequest = { asset: effectiveAsset, count, target_ms: Math.max(3000, targetS * 1000), aspect }
      const r = await callVerb('assemble.shorts', request)
      if (!requestEpoch.current(token)) return
      const planned = r.result as { shorts?: ShortsItem[]; plan_binding?: unknown; materialization?: ShortsMaterialization } | undefined
      const binding = r.ok ? acceptPlanBinding(planned?.plan_binding, 'assemble.shorts') : null
      if (r.ok && planned && binding && planned.materialization) {
        const shorts = planned.shorts ?? []
        setShorts(shorts)
        setShortsPlan({ request, binding, materialization: planned.materialization })
        if (shorts.length === 0) setNote('No strong moments found in this source.')
      } else setErr(r.ok ? 'The plan could not be checked. Find it again.' : humanFailureMessage(r.error, 'Short ranges could not be found. Try again.'))
    } catch {
      if (requestEpoch.current(token)) setErr('Cut did not answer. Try again.')
    } finally {
      if (requestEpoch.current(token)) setBusy(false)
    }
  }

  const runRepurpose = async () => {
    if (!effectiveAsset) { setErr('Import and transcribe a clip first.'); return }
    const token = requestEpoch.start()
    setBusy(true); reset()
    try {
      const request: RepurposeRequest = { asset: effectiveAsset, count, target_ms: Math.max(3000, targetS * 1000), ...(prompt.trim() ? { prompt: prompt.trim() } : {}) }
      const r = await callVerb('assemble.repurpose', request)
      if (!requestEpoch.current(token)) return
      const planned = r.result as { clips?: RepurposeClip[]; plan_binding?: unknown } | undefined
      const binding = r.ok ? acceptPlanBinding(planned?.plan_binding, 'assemble.repurpose') : null
      if (r.ok && planned && binding) {
        const clips = planned.clips ?? []
        setRepurposeClips(clips)
        setRepurposePlan({ request, binding })
        if (clips.length === 0) setNote('No strong moments found in this source.')
      } else setErr(r.ok ? 'The plan could not be checked. Find it again.' : humanFailureMessage(r.error, 'Moments could not be found. Try again.'))
    } catch {
      if (requestEpoch.current(token)) setErr('Cut did not answer. Try again.')
    } finally {
      if (requestEpoch.current(token)) setBusy(false)
    }
  }

  const runFromScript = async () => {
    if (!effectiveAsset) { setErr('Import and transcribe a clip first.'); return }
    if (!script.trim()) { setErr('Paste a script first.'); return }
    const token = requestEpoch.start()
    setBusy(true); reset()
    try {
      const request: ScriptRequest = { asset: effectiveAsset, script: script.trim(), min_score: minScore }
      const r = await callVerb('assemble.from_script', request)
      if (!requestEpoch.current(token)) return
      const planned = r.result as { segments?: ScriptSegment[]; matched?: number; total_lines?: number; plan_binding?: unknown } | undefined
      const binding = r.ok ? acceptPlanBinding(planned?.plan_binding, 'assemble.from_script') : null
      if (r.ok && planned && binding) {
        setSegments(planned.segments ?? [])
        setScriptPlan({ request, binding })
        setNote(`Matched ${planned.matched ?? 0} / ${planned.total_lines ?? 0} lines.`)
      } else setErr(r.ok ? 'The plan could not be checked. Find it again.' : humanFailureMessage(r.error, 'The script could not be matched. Try again.'))
    } catch {
      if (requestEpoch.current(token)) setErr('Cut did not answer. Try again.')
    } finally {
      if (requestEpoch.current(token)) setBusy(false)
    }
  }

  const applyRepurpose = async () => {
    if (!repurposePlan) return
    const token = requestEpoch.startApply(repurposePlan.binding.project_revision)
    if (token === null) {
      invalidateReviewedPlan()
      setErr('The plan is out of date. Find it again before adding it.')
      return
    }
    setBusy(true); setErr(null); setNote(null); setApplyState('applying')
    try {
      const r = await callVerb('assemble.repurpose', { ...repurposePlan.request, apply: repurposePlan.binding, request_id: assembleRequestId('repurpose'), expected_revision: repurposePlan.binding.project_revision })
      if (!requestEpoch.current(token)) return
      const receipt = acceptAppliedPlan(r, 'assemble.repurpose', repurposePlan.binding.asset)
      const completion = receipt && r.project_revision
        ? requestEpoch.acceptApply(token, r.project_revision)
        : requestEpoch.failApply(token)
      if (completion === 'accepted' && receipt) {
        setApplyState('applied')
        setNote(`Added ${receipt.spans_placed} reviewed range(s) as one editable timeline action.`)
      } else showApplyFailure(completion, r.ok ? 'The timeline was not changed as planned. Find the plan again.' : humanFailureMessage(r.error, 'The plan could not be added. Try again.'))
    } catch { showApplyFailure(requestEpoch.failApply(token), 'server unreachable') }
    finally { if (requestEpoch.current(token)) setBusy(false) }
  }

  const applyShorts = async () => {
    if (!shortsPlan) return
    const token = requestEpoch.startApply(shortsPlan.binding.project_revision)
    if (token === null) {
      invalidateReviewedPlan()
      setErr('The plan is out of date. Find it again before adding it.')
      return
    }
    setBusy(true); setErr(null); setNote(null); setApplyState('applying')
    try {
      const r = await callVerb('assemble.shorts', { ...shortsPlan.request, apply: shortsPlan.binding, request_id: assembleRequestId('shorts'), expected_revision: shortsPlan.binding.project_revision })
      if (!requestEpoch.current(token)) return
      const receipt = acceptAppliedPlan(r, 'assemble.shorts', shortsPlan.binding.asset)
      const completion = receipt && r.project_revision
        ? requestEpoch.acceptApply(token, r.project_revision)
        : requestEpoch.failApply(token)
      if (completion === 'accepted' && receipt) {
        setApplyState('applied')
        setNote(`Added ${receipt.video_clip_ids.length} editable short(s) and ${receipt.caption_clip_ids.length} transcript caption cue(s) as one timeline action.`)
      } else showApplyFailure(completion, r.ok ? 'The timeline was not changed as planned. Find the plan again.' : humanFailureMessage(r.error, 'The plan could not be added. Try again.'))
    } catch { showApplyFailure(requestEpoch.failApply(token), 'server unreachable') }
    finally { if (requestEpoch.current(token)) setBusy(false) }
  }

  const applyFromScript = async () => {
    if (!scriptPlan) return
    const token = requestEpoch.startApply(scriptPlan.binding.project_revision)
    if (token === null) {
      invalidateReviewedPlan()
      setErr('The plan is out of date. Find it again before adding it.')
      return
    }
    setBusy(true); setErr(null); setNote(null); setApplyState('applying')
    try {
      const r = await callVerb('assemble.from_script', { ...scriptPlan.request, apply: scriptPlan.binding, request_id: assembleRequestId('from-script'), expected_revision: scriptPlan.binding.project_revision })
      if (!requestEpoch.current(token)) return
      const receipt = acceptAppliedPlan(r, 'assemble.from_script', scriptPlan.binding.asset)
      const completion = receipt && r.project_revision
        ? requestEpoch.acceptApply(token, r.project_revision)
        : requestEpoch.failApply(token)
      if (completion === 'accepted' && receipt) {
        setApplyState('applied')
        setNote(`Added ${receipt.spans_placed} matched script range(s) as one editable timeline action.`)
      } else showApplyFailure(completion, r.ok ? 'The timeline was not changed as planned. Find the plan again.' : humanFailureMessage(r.error, 'The plan could not be added. Try again.'))
    } catch { showApplyFailure(requestEpoch.failApply(token), 'server unreachable') }
    finally { if (requestEpoch.current(token)) setBusy(false) }
  }

  const runBroll = async () => {
    if (!query.trim()) { setErr('Describe the b-roll to find first.'); return }
    if (!brollDir.trim()) { setErr('Choose a folder to search first.'); return }
    if (!project) { setErr('Open or create a project first.'); return }
    const token = requestEpoch.startIdentityRequest()
    if (token === null) return
    setBusy(true); reset()
    try {
      const r = await callVerb('assemble.broll', {
        slots: [{ query: query.trim(), at_ms: Math.max(0, brollAtS * 1000), duration_ms: Math.max(1000, brollDurS * 1000) }],
        provider: 'local_folder',
        dir: brollDir.trim(),
        rationale: `human: fill b-roll slot "${query.trim()}"`,
      })
      if (!requestEpoch.completeIdentityRequest(token)) return
      if (r.ok && r.result) {
        const res = r.result as {
          status?: string
          placed?: BrollPlaced[]
          failed_step?: string
          error?: string | { message?: string; code?: string }
        }
        if (res.status === 'failed') {
          const error = typeof res.error === 'string'
            ? res.error
            : res.error?.message ?? res.error?.code ?? 'unknown error'
          setErr(humanFailureMessage({ message: error }, 'B-roll could not be placed. Try another folder or description.'))
          setPlaced(res.placed ?? null)
        } else {
          setPlaced(res.placed ?? [])
          setNote(`Placed ${res.placed?.length ?? 0} b-roll clip(s). It's on the timeline (undoable).`)
        }
      } else {
        setErr(humanFailureMessage(r.error, 'B-roll could not be placed. Try another folder or description.'))
      }
    } catch {
      if (requestEpoch.completeIdentityRequest(token)) setErr('Cut did not answer. Try again.')
    } finally {
      if (requestEpoch.current(token)) setBusy(false)
    }
  }

  const needsAsset = mode === 'shorts' || mode === 'repurpose' || mode === 'from_script'
  const sourceTranscribed = assetOptions.find((o) => o.id === effectiveAsset)?.transcribed ?? true
  const sourceConditions = {
    'project.none': project === null && needsAsset,
    'project.no-media': project !== null && assetOptions.length === 0 && needsAsset,
  }
  const brollConditions = { 'project.none': project === null && mode === 'broll' }

  return (
    <Drawer
      title="Assemble (AI)"
      description="Find short clips, the best moments, match a script to your footage, or fill a slot with b-roll."
      onClose={onClose}
      closeProps={{ 'data-cut-assemble-close': '' }}
      scrimProps={{ 'data-cut-assemble-scrim': '' }}
      data-cut-assemble
      data-cut-assemble-open="true"
      data-cut-assemble-mode={mode}
    >
      <div className="dr-body" data-cut-assemble-body>
        <div className="dr-group">
          <AvailabilityGroup id="assemble-work" conditions={{ 'operation.running': busy }} blocked="grey" linePlace="end">
            <ModeTabs mode={mode} onMode={switchMode} />

            <AvailabilityGroup
              id="assemble-source-start" conditions={sourceConditions} blocked="replace"
              renderEmpty={(answer, line) => {
                const step = stepFor(answer)
                return (
                  <EmptyState
                    form="rail" variant="no-content" answer={answer} group={line.group} id={line.id}
                    action={step ? <Button variant="cut" data-cut-action="assemble-source-start-step" onClick={step.run}>{step.label}</Button> : undefined}
                  />
                )
              }}
            >
            <AvailabilityGroup
              id="assemble-broll-start" conditions={brollConditions} blocked="replace"
              renderEmpty={(answer, line) => {
                const step = stepFor(answer)
                return (
                  <EmptyState
                    form="rail" variant="no-content" answer={answer} group={line.group} id={line.id}
                    action={step ? <Button variant="cut" data-cut-action="assemble-broll-start-step" onClick={step.run}>{step.label}</Button> : undefined}
                  />
                )
              }}
            >
            {needsAsset ? (
              <>
                <SourceSelect options={assetOptions} value={effectiveAsset} onChange={(id) => { setAsset(id); invalidateReviewedPlan() }} />
                <AssemblePlanControls
                  mode={mode}
                  busy={busy}
                  effectiveAsset={effectiveAsset}
                  sourceTranscribed={sourceTranscribed}
                  count={count}
                  targetS={targetS}
                  prompt={prompt}
                  script={script}
                  minScore={minScore}
                  aspect={aspect}
                  shortsPlan={shortsPlan}
                  repurposePlan={repurposePlan}
                  scriptPlan={scriptPlan}
                  applyState={applyState}
                  onCount={(value) => { setCount(value); invalidateReviewedPlan() }}
                  onTargetS={(value) => { setTargetS(value); invalidateReviewedPlan() }}
                  onPrompt={(value) => { setPrompt(value); invalidateReviewedPlan() }}
                  onScript={(value) => { setScript(value); invalidateReviewedPlan() }}
                  onMinScore={(value) => { setMinScore(value); invalidateReviewedPlan() }}
                  onAspect={(value) => { setAspect(value); invalidateReviewedPlan() }}
                  onRunShorts={() => void runShorts()}
                  onRunRepurpose={() => void runRepurpose()}
                  onRunFromScript={() => void runFromScript()}
                  onApplyShorts={() => void applyShorts()}
                  onApplyRepurpose={() => void applyRepurpose()}
                  onApplyFromScript={() => void applyFromScript()}
                />
              </>
            ) : (
              <BrollForm
                query={query} dir={brollDir} atS={brollAtS} durS={brollDurS} busy={busy}
                onQuery={(value) => { setQuery(value); invalidateReviewedPlan() }}
                onFolderStart={() => setErr(null)}
                onFolder={(selected) => { invalidateReviewedPlan(); setBrollDir(selected); setNote('B-roll folder selected.') }}
                onAt={(value) => { setBrollAtTouched(true); setBrollAtS(Math.max(0, value)); invalidateReviewedPlan() }}
                onDur={(value) => { setBrollDurS(Math.max(1, Math.min(120, value))); invalidateReviewedPlan() }}
                onRun={() => void runBroll()}
              />
            )}
            </AvailabilityGroup>
            </AvailabilityGroup>
          </AvailabilityGroup>
        </div>

        {err && <Notice tone="error" live="assertive" data-cut-assemble-error onDismiss={() => setErr(null)} dismissLabel="Dismiss" dismissProps={{ 'data-cut-assemble-error-dismiss': '' }}>{err}</Notice>}
        {note && <p className="dr-note" data-cut-assemble-note>{note}</p>}

        <AssembleResults
          shorts={shorts}
          repurposeClips={repurposeClips}
          segments={segments}
          placed={placed}
          aspect={aspect}
          onSeek={onSeek}
        />
      </div>
    </Drawer>
  )
}
