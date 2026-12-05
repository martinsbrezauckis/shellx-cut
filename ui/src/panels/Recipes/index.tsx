// panels/Recipes — the human UI for recipes (recipe.list /
// recipe.describe / recipe.run). A right-side drawer (the Autopilot/Assemble
// family) that makes Cut's deterministic, op-level, receipt-gated workflows
// human-visible. Every stage is a real, replay-safe operation behind a measured
// gate, and the panel shows that operation list.
//
// FLOW (a small state machine, one drawer):
//   • view='list'   — on open, recipe.list → the named recipes (title + summary
//                     + stage count). Pure read; works with no project open.
//   • view='detail' — pick one → recipe.describe → its description, param inputs
//                     (rendered FROM the manifest's param summaries: enum→select,
//                     integer→number, the `asset` param→an asset picker, else
//                     text), and the ordered stages it will run (verb + why + gate).
//       ↳ Preview plan  — recipe.run{policy:'dry_run'} → the resolved PLAN, returned
//                         DIRECTLY (no checkpoint, nothing dispatched): the exact
//                         op list + per-stage gate the recipe WOULD apply. THE
//                         receipt-legibility preview.
//       ↳ Run recipe    — recipe.run{policy:'run'} → a job; we poll jobs.status for
//                         the clean receipt (summary line + per-stage ok/gate +
//                         what changed + a one-step Restore checkpoint).
//
// HONEST surfacing: recipe.run requires an OPEN PROJECT (the engine fails fast,
// even for dry_run), so both actions are disabled with an inline hint when none
// is open; a missing required param is named by the server and shown verbatim.
// Errors are never swallowed (a Notice). Every element carries data-cut-* for the
// Debug API + the full-coverage gate (secRecipe).
//
// Callers: App.tsx (activeDrawer === 'recipes'). Deps: lib/client (callVerb +
// the recipe result types), the shared Drawer (ds/overlays), ./recipes.css.

import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import {
  callVerb,
  type Project,
  type RecipeSummary,
  type RecipeManifest,
  type RecipeDryRun,
  type RecipeRunHandle,
  type RecipeReport,
} from '../../lib/client'
import { humanFailureMessage, humanFailureReason } from '../../lib/userActionFeedback'
import { projectChangeRefusal, type ProjectChangeRefusal } from '../../lib/projectChangeRefusal'
import ProjectChangeRefusalNotice from '../../components/ProjectChangeRefusalNotice'
import { Icon } from '../../icons'
import { Badge, Button } from '../../ds/controls'
import { Card } from '../../ds/containers'
import { Drawer } from '../../ds/overlays'
import { Loading, Notice, EmptyState } from '../../ds/feedback'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { RecipeRestoreQuestion, returnFocus } from '../Review/restoreQuestions'
import { askRestore, cancelRestore, confirmRestore, type PendingRestore } from '../Review/restoreConfirmModel'
import { openSurface } from '../drawers/StartState'
import { recipeNeedsPreview, timelineClipOptions } from './model'
import { BackButton, RecipePlan, RecipeParamField, RecipeReportView, RecipeStages, recipePlanErrorMessage } from './RecipeParts'
import '../drawers/drawers.css'
import './recipes.css'

export interface RecipesDrawerProps {
  project: Project | null
  onProjectSwitched: () => void | Promise<void>
  onClose: () => void
}

type View = 'list' | 'detail'

export default function RecipesDrawer({ project, onProjectSwitched, onClose }: RecipesDrawerProps) {
  const [view, setView] = useState<View>('list')
  const [recipes, setRecipes] = useState<RecipeSummary[] | null>(null)
  const [manifest, setManifest] = useState<RecipeManifest | null>(null)
  // Param field values are kept as strings (the input model); coerced to the
  // declared type when the args object is built for recipe.run.
  const [paramValues, setParamValues] = useState<Record<string, string>>({})
  const [busy, setBusy] = useState(false)
  const [err, setErr] = useState<string | null>(null)
  // The two result surfaces — a dry-run PLAN, or a finished run REPORT (+ the
  // live phase string while the run job is polling).
  const [plan, setPlan] = useState<RecipeDryRun | null>(null)
  const [report, setReport] = useState<RecipeReport | null>(null)
  const [phase, setPhase] = useState<string>('')
  const [restored, setRestored] = useState(false)
  const pollTimer = useRef<number | null>(null)
  const activeRunJobRef = useRef<string | null>(null)

  const clearRecipePoll = useCallback(() => {
    if (pollTimer.current) {
      window.clearTimeout(pollTimer.current)
      pollTimer.current = null
    }
    activeRunJobRef.current = null
  }, [])

  const hasProject = !!project
  // Assets and timeline clips in the open project — the picker sources for `asset` and `clip` params.
  const assetOptions = useMemo(() => {
    const a = project?.assets ?? {}
    return Object.entries(a).map(([id, asset]) => ({
      id,
      name: asset.path.split(/[\\/]/).pop() || id,
      transcribed: !!asset.transcript,
    }))
  }, [project])
  const clipOptions = useMemo(() => timelineClipOptions(project), [project])

  // Esc closes; clear the run-poll ONLY on unmount (App passes a fresh onClose
  // every render — folding the poll cleanup into the keydown effect would kill
  // it on every re-render, the Autopilot bug).
  useEffect(() => () => clearRecipePoll(), [clearRecipePoll])

  // On open: load the recipe catalog (pure read — no project needed).
  const loadList = useCallback(async () => {
    setBusy(true); setErr(null)
    try {
      const r = await callVerb('recipe.list', {})
      if (r.ok && r.result) setRecipes(r.result.recipes ?? [])
      else setErr(humanFailureMessage(r.error, 'Could not list recipes'))
    } catch {
      setErr('Cut did not answer. Try again.')
    } finally {
      setBusy(false)
    }
  }, [])
  useEffect(() => { void loadList() }, [loadList])

  // Reset the per-recipe result/error surfaces (on select + before each action).
  const resetResults = () => { setErr(null); setPlan(null); setReport(null); setPhase(''); setRestored(false) }

  // Pick a recipe → describe it → seed the param fields from defaults (the
  // `asset` param defaults to the first transcribed asset so the common case is
  // one click). Switches to the detail view.
  const selectRecipe = useCallback(async (name: string) => {
    clearRecipePoll()
    setBusy(true); resetResults(); setManifest(null)
    try {
      const r = await callVerb('recipe.describe', { name })
      if (r.ok && r.result) {
        const m = r.result
        setManifest(m)
        const seed: Record<string, string> = {}
        for (const p of m.params) {
          if (p.name === 'asset') {
            const pick = assetOptions.find((o) => o.transcribed)?.id || assetOptions[0]?.id || ''
            seed[p.name] = pick
          } else if (p.default != null) {
            seed[p.name] = String(p.default)
          } else {
            seed[p.name] = ''
          }
        }
        setParamValues(seed)
        setView('detail')
      } else {
        setErr(humanFailureMessage(r.error, 'Could not open this recipe'))
      }
    } catch {
      setErr('Cut did not answer. Try again.')
    } finally {
      setBusy(false)
    }
  }, [assetOptions, clearRecipePoll])

  const backToList = () => {
    clearRecipePoll()
    setView('list'); setManifest(null); resetResults()
  }

  const setParam = (name: string, value: string) => {
    setParamValues((cur) => ({ ...cur, [name]: value }))
    setErr(null)
    setPlan(null)
    setReport(null)
    setPhase('')
    setRestored(false)
  }

  // Required params with an empty value block the action buttons (the server
  // would reject them; we name the gap up front instead).
  const missingRequired = useMemo(() => {
    if (!manifest) return [] as string[]
    return manifest.params.filter((p) => p.required && !String(paramValues[p.name] ?? '').trim()).map((p) => p.name)
  }, [manifest, paramValues])

  // Build the recipe.run `args` override object: every non-empty field, numeric
  // params coerced to Number (the engine validates the rest).
  const buildArgs = useCallback((): Record<string, unknown> => {
    if (!manifest) return {}
    const out: Record<string, unknown> = {}
    for (const p of manifest.params) {
      const raw = String(paramValues[p.name] ?? '').trim()
      if (!raw) continue
      out[p.name] = (p.type === 'integer' || p.type === 'number') ? Number(raw) : raw
    }
    return out
  }, [manifest, paramValues])

  // The refusal stays in the drawer (the drawer is modal: an app banner behind it could not be pressed); Try again repeats this same sample.
  const [sampleRefusal, setSampleRefusal] = useState<ProjectChangeRefusal | null>(null)
  const openFirstEditSampleRef = useRef<() => Promise<ProjectChangeRefusal | null>>(async () => null)
  const openFirstEditSample = useCallback(async (): Promise<ProjectChangeRefusal | null> => {
    if (busy || manifest?.name !== 'first-project') return null
    setBusy(true); resetResults(); setPhase('Preparing sample…')
    try {
      const listed = await callVerb('project.list', { sort: 'recent' })
      const names = new Set(listed.ok ? (listed.result?.projects ?? []).map((p) => p.name) : [])
      let name = 'First edit sample'
      for (let n = 2; names.has(name); n++) name = `First edit sample ${n}`

      const created = await callVerb('project.create', {
        name,
        settings: { width: 640, height: 360, fps: 24 },
        starter: 'first-edit',
      })
      if (!created.ok || !created.result?.starter_asset_path) {
        // The old project's work is still stopping: the cause, the next step and a Try again that makes the same sample again.
        const refusal = projectChangeRefusal(created.error)
        if (refusal) {
          setPhase('')
          setSampleRefusal(refusal)
          return refusal
        }
        throw new Error(humanFailureMessage(created.error, 'Could not create the sample project'))
      }
      await onProjectSwitched()

      const imported = await callVerb('media.import', {
        path: created.result.starter_asset_path,
        proxy: false,
        rationale: 'guided First edit sample',
        expected_project_origin_sha256: created.result.project.project_identity?.origin_path_sha256,
      })
      const importResult = imported.result as { asset_id?: string; job_id?: string } | undefined
      if (!imported.ok || !importResult?.asset_id || !importResult.job_id) {
        throw new Error(humanFailureMessage(imported.error, 'Could not import the sample clip'))
      }

      const deadline = Date.now() + 45_000
      for (;;) {
        const status = await callVerb('jobs.status', { job_id: importResult.job_id })
        if (!status.ok || !status.result) throw new Error(humanFailureMessage(status.error, 'Could not read sample import progress'))
        if (status.result.state === 'done') break
        if (status.result.state === 'failed') throw new Error(humanFailureMessage(status.result.error, 'Sample import failed'))
        if (Date.now() >= deadline) throw new Error('sample import timed out before it was ready to edit')
        await new Promise((resolve) => window.setTimeout(resolve, 350))
      }

      setParamValues((cur) => ({ ...cur, asset: importResult.asset_id! }))
      await onProjectSwitched()
      setPhase('')
      setSampleRefusal(null)
      return null
    } catch (error) {
      setErr(humanFailureReason(error instanceof Error ? error.message : null, 'Could not prepare the sample project. Check your settings and try again.'))
      setPhase('')
      setSampleRefusal(null)
      return null
    } finally {
      setBusy(false)
    }
  }, [busy, manifest, onProjectSwitched])
  openFirstEditSampleRef.current = openFirstEditSample

  // Preview plan — recipe.run{dry_run}. Returns the PLAN directly (no job).
  const previewPlan = useCallback(async () => {
    if (!manifest || busy) return
    setBusy(true); resetResults()
    try {
      const r = await callVerb('recipe.run', { name: manifest.name, args: buildArgs(), policy: 'dry_run' })
      if (r.ok && r.result && 'status' in r.result && (r.result as RecipeDryRun).status === 'planned') {
        setPlan(r.result as RecipeDryRun)
      } else {
        setErr(recipePlanErrorMessage(r.result, r.error))
      }
    } catch {
      setErr('Cut did not answer. Try again.')
    } finally {
      setBusy(false)
    }
  }, [manifest, busy, buildArgs])

  // Run recipe — recipe.run{run}. Returns {job_id, checkpoint}; poll jobs.status
  // for the clean receipt (RecipeReport) that lands in the job result.
  const runRecipe = useCallback(async () => {
    if (!manifest || busy) return
    setBusy(true); resetResults(); setPhase('Starting…')
    try {
      const r = await callVerb('recipe.run', { name: manifest.name, args: buildArgs(), policy: 'run', rationale: `human: run recipe ${manifest.name}` })
      if (!r.ok || !r.result || !('job_id' in r.result)) {
        setErr(humanFailureMessage(r.error, 'Could not start the recipe'))
        setBusy(false); setPhase('')
        return
      }
      const handle = r.result as RecipeRunHandle
      const n = handle.stages?.length ?? 0
      activeRunJobRef.current = handle.job_id
      setPhase(`Running ${n} step${n === 1 ? '' : 's'}…`)
      const poll = async () => {
        if (activeRunJobRef.current !== handle.job_id) return
        const j = await callVerb('jobs.status', { job_id: handle.job_id })
        if (activeRunJobRef.current !== handle.job_id) return
        if (j.ok && j.result) {
          const st = j.result.state
          if (st === 'done') {
            activeRunJobRef.current = null
            setReport((j.result.result as RecipeReport) ?? null)
            setBusy(false); setPhase('')
            return
          }
          if (st === 'failed') {
            activeRunJobRef.current = null
            // A stopped recipe keeps its report (stages, checkpoint to restore).
            const stopped = j.result.result as RecipeReport | undefined
            if (stopped && typeof stopped === 'object' && 'status' in stopped) setReport(stopped)
            setErr(`${humanFailureMessage(j.result.error, 'The recipe stopped')} Review the recipe details; if changes were made, use Restore to undo them.`)
            setBusy(false); setPhase('')
            return
          }
          if (typeof j.result.progress === 'number') setPhase(`Running… ${Math.round(j.result.progress * 100)}%`)
        }
        pollTimer.current = window.setTimeout(() => void poll(), 1200)
      }
      pollTimer.current = window.setTimeout(() => void poll(), 1000)
    } catch {
      setErr('Cut did not answer. Try again.')
      setBusy(false); setPhase('')
    }
  }, [manifest, busy, buildArgs])

  // One-step revert of the whole run (project.revert to the run's checkpoint).
  const restore = useCallback(async () => {
    if (!report?.checkpoint) return
    const r = await callVerb('project.revert', { to: report.checkpoint, rationale: 'undo recipe run' })
    if (r.ok) setRestored(true)
    else setErr(humanFailureMessage(r.error, 'Could not restore the recipe'))
  }, [report])

  // Taking back the run asks first: the button only remembers the checkpoint; "Undo run" runs the revert once.
  const [pendingRestore, setPendingRestore] = useState<PendingRestore>(null)
  const answerRestore = (yes: boolean) => {
    setPendingRestore(yes ? confirmRestore(pendingRestore, () => void restore()) : cancelRestore())
    returnFocus(yes ? '[data-cut-recipe-inspect]' : '[data-cut-recipe-restore]')
  }

  const openInspect = () => document.dispatchEvent(new CustomEvent('cut:open-receipts'))

  const requiresPreview = useMemo(() => manifest ? recipeNeedsPreview(manifest) : false, [manifest])
  const planMatchesCurrentRecipe = !!manifest && !!plan && plan.recipe === manifest.name && plan.status === 'planned'
  const previewRequired = requiresPreview && !planMatchesCurrentRecipe
  // A run (a job, or the sample project being prepared) is working; a plan being computed is the Preview's own busy.
  const running = busy && Boolean(phase)
  const planning = busy && !phase
  const missing = missingRequired.length > 0
  const projectMissing = !hasProject

  return (
    <Drawer
      title={view === 'detail' ? manifest?.title ?? 'Recipe' : 'Recipes'}
      description={view === 'list'
        ? 'Guided workflows for common edits. Preview the steps first, then run them when the plan looks right.'
        : manifest?.description ?? 'Loading…'}
      headerActions={view === 'detail' ? <BackButton onBack={backToList} /> : undefined}
      onClose={onClose}
      closeProps={{ 'data-cut-recipes-close': '' }}
      scrimProps={{ 'data-cut-recipes-scrim': '' }}
      data-cut-panel="recipes"
      data-cut-recipes
      data-cut-recipes-open="true"
      data-cut-recipes-view={view}
    >
      <div className="dr-body" data-cut-recipes-body>
        {err && <Notice tone="error" live="assertive" data-cut-recipes-error onDismiss={() => setErr(null)} dismissLabel="Dismiss" dismissProps={{ 'data-cut-recipes-error-dismiss': '' }}>{err}</Notice>}

        {view === 'list' && (
          <div className="rc-list" data-cut-recipes-list>
            {busy && !recipes && <Loading label="Loading recipes" data-cut-recipes-loading />}
            {recipes && recipes.length === 0 && (
              <div data-cut-recipes-empty><EmptyState form="rail" variant="no-content" text="No recipes are installed." /></div>
            )}
            {recipes?.map((r) => (
              <Card
                key={r.name}
                variant="action"
                className={`rc-card${r.name === 'first-project' ? ' rc-card--starter' : ''}`}
                data-cut-recipe={r.name}
                title={r.title}
                badge={(
                  <span className="rc-card-badges">
                    {r.name === 'first-project' && <Badge status="info" data-cut-recipe-starter>Start here</Badge>}
                    <span className="rc-card-stages" data-cut-recipe-stages={r.stage_count}>{r.stage_count} steps</span>
                  </span>
                )}
                onPress={() => void selectRecipe(r.name)}
              >
                <span className="rc-card-desc">{r.description}</span>
              </Card>
            ))}
          </div>
        )}

        {view === 'detail' && manifest && (
          <div className="rc-detail" data-cut-recipe-detail={manifest.name}>
            {manifest.name === 'first-project' && projectMissing && (
              <div className="rc-no-project" data-cut-recipes-noproject>
                <Button variant="cut" className="rc-sample" data-cut-recipe-sample icon={<Icon name="play" size={14} />} busy={running} onClick={() => void openFirstEditSample()}>
                  {phase || 'Open sample project'}
                </Button>
                {sampleRefusal && (
                  <ProjectChangeRefusalNotice
                    refusal={sampleRefusal}
                    retry={() => openFirstEditSampleRef.current()}
                    onRefused={setSampleRefusal}
                    onDone={() => setSampleRefusal(null)}
                  />
                )}
              </div>
            )}

            {manifest.params.length > 0 && (
              <div className="rc-params" data-cut-recipe-params>
                {manifest.params.map((p) => (
                  <RecipeParamField key={p.name} param={p} value={paramValues[p.name] ?? ''} running={running} onChange={(v) => setParam(p.name, v)} assetOptions={assetOptions} clipOptions={clipOptions} hasProject={hasProject} />
                ))}
              </div>
            )}

            <RecipeStages manifest={manifest} />

            <div className="dr-group">
              <AvailabilityGroup id="recipe-actions" conditions={{ 'project.none': projectMissing }} blocked="grey" linePlace="end" onNext={() => openSurface('projects')}>
                <RecipeActions
                  planning={planning} running={running} missing={missing} previewRequired={previewRequired}
                  phase={phase} onPreview={() => void previewPlan()} onRun={() => void runRecipe()}
                />
              </AvailabilityGroup>
            </div>

            {plan && <RecipePlan plan={plan} />}
            {report && <RecipeReportView report={report} restored={restored} onRestore={() => setPendingRestore(askRestore(report.checkpoint ?? ''))} onInspect={openInspect} />}
          </div>
        )}
      </div>
      <RecipeRestoreQuestion open={pendingRestore !== null} onCancel={() => answerRestore(false)} onConfirm={() => answerRestore(true)} />
    </Drawer>
  )
}

/** Preview plan and Run recipe: the two buttons that edit the timeline. Children of the "recipe-actions" group. */
function RecipeActions({ planning, running, missing, previewRequired, phase, onPreview, onRun }: {
  planning: boolean
  running: boolean
  missing: boolean
  previewRequired: boolean
  phase: string
  onPreview: () => void
  onRun: () => void
}) {
  const preview = useControl('recipe-preview', { 'field.required-missing': missing, 'operation.running': running })
  const run = useControl('recipe-run', { 'field.required-missing': missing, 'operation.running': running, 'drawers.preview-first': previewRequired })
  return (
    <div className="rc-actions">
      <Button variant="quiet" data-cut-recipe-preview data-cut-action="recipe-preview" availability={preview} busy={planning} icon={<Icon name="eye" size={14} />} onClick={onPreview}>
        {planning ? 'Planning…' : 'Preview plan'}
      </Button>
      <Button
        variant="primary" data-cut-recipe-run data-cut-action="recipe-run" availability={run} busy={running}
        icon={running ? undefined : <Icon name="bolt" size={14} tone="brand" />}
        reasonPlace="inline" onNext={previewRequired && !missing && !running ? onPreview : undefined}
        onClick={onRun}
      >
        {running && phase ? phase : 'Run recipe'}
      </Button>
    </div>
  )
}
